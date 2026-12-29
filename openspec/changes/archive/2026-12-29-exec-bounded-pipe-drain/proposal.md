# Proposal: exec-bounded-pipe-drain

## Why

On a normal child exit, `ExecProducer::spawn_and_collect` awaits the stdout and
stderr drain tasks with no deadline. A background grandchild that inherits the
pipes keeps them open and the producer task never returns: the exchange hangs
and the profile concurrency permit stays held. `kill_tree` runs only on the
profile timeout branch, and the profile deadline no longer governs the
post-exit drain. This is GitHub AI Scan alert #15 (medium, CWE-400), tracked as
bd `rc-bqq9f` (ruling 2026-12-28, item 6). Exploitation requires an allowlisted
binary that can daemonize (ADR-0032: operator configuration is trusted).

## What Changes

- `crates/components/camel-component-exec`: after the direct child exits,
  bound the pipe drain under the remaining profile deadline with a short grace
  floor (floor, not additive). On Linux detect exit without reaping (async
  pidfd readiness, no blocking pool) so the process-group id cannot be reused
  while the drain runs; clear the ownership state on every reap and signal the
  group on post-exit drain expiry only while the child is unreaped. On drain
  expiry: freeze both streams at one coherent point under one lock, signal the
  group (when ownership holds), abort the drain tasks, clear the exit code,
  and report `timed_out` with per-stream truncation (cap overflow or
  unfinished at freeze). Stdin cleanup shares one budget and a stdin-only
  expiry preserves the exit code and sends no signal. Platforms without the
  non-reaping wait, and Linux hosts where pidfd setup or readiness fails,
  reap on exit and skip only the post-exit group signal.
- `process.rs`: `kill_process_group(pgid)`, shared drain capture, Linux
  pidfd exit watch (non-reaping, async). When the pidfd cannot be opened or
  registered, the producer falls back to the reaping wait.
- Ensure the profile semaphore permit is released on success, timeout, drain
  expiry, spawn error, and pre-spawn denial paths (RAII; proven by tests).
- Named tests: asymmetric background grandchild fixture proving one stream
  expires while the other completes untruncated, retained bytes, descendant
  stopped (bounded check), same permit reacquired; normal exit drains
  stdout+stderr fully; timeout path flags and permit; child timeout keeps cap
  truncation; stdin-only expiry with an explicit stdin holder; pidfd fallback
  bounded return without group signal; shell denial and spawn failure permit
  checks.
- Delta spec for `component-exec`; minimal `CONTEXT.md` wording if needed.

Excluded: no other crates, no canonical spec or ADR edits, no new profile
options, no change to the child-wait timeout semantics.

## Acceptance criteria

- `background_grandchild_holding_pipe_returns_within_deadline`: an allowlisted
  profile (concurrency 1, `timeout_secs = 1`) runs `sh -c 'sleep 30
  2>/dev/null & echo $!; printf partial'`; the call returns `Ok` within the
  deadline plus grace with `timed_out=true`, no exit code, stdout containing
  `partial` and the grandchild pid, `stdout_truncated=true`,
  `stderr_truncated=false`; a bounded check confirms the grandchild is no
  longer executing (absent or zombie); the same single permit is reacquired.
- `normal_exit_drains_stdout_and_stderr_fully`: a child writing stdout and
  stderr then exiting 0 yields complete bytes and false truncation flags.
- `timeout_reports_timed_out_and_releases_permit`: a `sleep 30` profile with a
  1 s timeout returns `timed_out=true`, no exit code, truncation flags false
  for small output (pipes reached EOF after the group kill), permit freed.
- `timeout_preserves_cap_truncation`: a profile (`timeout_secs = 1`,
  `stdout_max_bytes = 1024`) runs `sh -c 'i=0; while [ $i -lt 64 ]; do
  printf "%064d" 0; i=$((i+1)); done; exec sleep 30'`; the call returns
  `timed_out=true`, no exit code, exactly 1024 retained stdout bytes,
  `stdout_truncated=true`, `stderr_truncated=false`.
- `stdin_only_expiry_preserves_exit_code_and_sends_no_group_signal`: a
  profile (`timeout_secs = 1`, default 1 MiB stdin cap) runs `sh -c 'exec
  3<&0; sleep 30 <&3 3<&- >/dev/null 2>/dev/null & exec 3<&-; echo $!'`
  with a 256 KiB input body. The explicit `<&3` is required: a
  non-interactive shell gives an asynchronous list `/dev/null` as stdin, so
  without it no process holds the stdin pipe and the write ends in EPIPE.
  The call returns `timed_out=false`, `exit_code=Some(0)`, both truncation
  flags false, the grandchild still executing (the test kills it), and the
  permit free.
- `pidfd_unavailable_fallback_returns_bounded_without_group_signal`: the
  background grandchild fixture with the exit watch forced to the reaping
  fallback returns `Ok` with `timed_out=true`, no exit code,
  `stdout_truncated=true`, `stderr_truncated=false`, the grandchild still
  executing (no post-reap group signal; the test kills it), and the permit
  free.
- `shell_denied_returns_before_acquire`: with the sole permit held by the
  test, a shell-rejected profile returns `Err(ShellRejected)` without blocking.
- `spawn_failure_after_permit_releases_permit`: with the sole permit held,
  a profile with a missing pinned executable blocks, then after release
  returns `Err(Spawn(NotFound))` and the permit is available again.
- Existing `camel-component-exec` suite stays green; gates exit 0.

## Risk budget

Acceptable: bounded latency after child exit on the pathological grandchild
case; Unix-only group signalling with ownership held by an unreaped child.
Out of bounds: changing normal-path output bytes, permit lifetime, or
child-timeout semantics; changes outside the exec crate and this change dir.
