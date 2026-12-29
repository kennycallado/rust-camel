## ADDED Requirements

### Requirement: Exec post-exit pipe drain bound and permit release

The `exec` producer SHALL bound the stdout/stderr pipe drain after the direct
child exits under the remaining profile deadline with a short grace floor
(replacing remaining time only when smaller; never additive beyond a larger
remaining deadline). Stdin cleanup and both output drains SHALL share one
post-exit budget and run concurrently, so a blocked stdin write cannot consume
the output drain's budget. On Linux the producer SHALL detect child exit
without reaping (async pidfd readiness, no blocking-pool dependence), keep the
child unreaped while the drain runs, and clear the ownership state on every
reap; it SHALL signal the child process group on post-exit drain expiry only
while the child is unreaped (ownership guaranteed). Exclusive child reaping is
a prerequisite of this guarantee: the embedding host SHALL NOT auto-reap
children (`SIGCHLD` set to `SIG_IGN`, or `SA_NOCLDWAIT`) and SHALL NOT reap the
spawned child through any other waiter (for example `waitpid(-1)` or a wait on
the child's pid); while the producer alone owns reaping, the unreaped zombie
keeps the pid and process-group id allocated, so no ownership probe is
required. A host that violates this prerequisite is unsupported and SHALL NOT
use the `exec` component. The child-timeout branch
keeps the existing in-`kill_tree` group kill (and `start_kill` on non-Unix)
before reaping. Platforms without this non-reaping wait, and Linux hosts where
pidfd setup or readiness fails, SHALL reap on exit and skip only the post-exit
group signal; they still abort drains and return in bounded time. On drain
expiry the producer SHALL freeze both streams at one coherent
point under one lock before any signal or abort, abort the drain tasks, and
classify the outcome exclusively from the frozen per-stream completion flags,
never from drain-task completion: an unfinished output stream
yields a non-error outcome with `timed_out` true, `exit_code` absent, and
per-stream truncation true when `cap_truncated` or the stream was unfinished
at the freeze point; a stdin-only expiry SHALL NOT set `timed_out`, clear the
exit code, or signal the group. On a normal child exit that closes the pipes,
the producer SHALL drain stdout and stderr fully with the same bytes and
truncation flags as before. Pipe EOF, including EOF after a child timeout,
SHALL add no truncation of its own and SHALL NOT clear truncation caused by
output that exceeded the stream cap. The profile concurrency permit SHALL be
released on every path:
normal exit, profile timeout, drain expiry, spawn error, and pre-spawn denial.

#### Scenario: background grandchild holding the pipe returns within the deadline

- **GIVEN** an allowlisted profile (concurrency 1, `timeout_secs = 1`,
  `allow_shell = true`) that runs `sh -c 'sleep 30 2>/dev/null & echo $!;
  printf partial'`
- **WHEN** the producer runs an exchange and the caller holds a clone of the
  producer's semaphore
- **THEN** the call returns `Ok` within the 1 s deadline plus the 500 ms
  grace floor, `CamelExecTimedOut` is `true`, and `exit_code` is absent
- **AND** retained stdout contains `partial` and the grandchild pid,
  `CamelExecStdoutTruncated` is `true` and `CamelExecStderrTruncated` is
  `false` (the grandchild inherited only stdout)
- **AND** a bounded check confirms the grandchild pid is no longer executing
  (absent or zombie, never requiring reaping by the test), and a second run
  (or `try_acquire`) acquires the same single permit

#### Scenario: pidfd fallback returns in bounded time without a group signal

- **GIVEN** the background grandchild profile of the previous scenario, with
  the exit watch forced to the reaping fallback (the path taken on non-Linux
  platforms and when Linux pidfd setup fails)
- **WHEN** the producer runs an exchange
- **THEN** the call returns `Ok` in bounded time with `CamelExecTimedOut`
  `true`, `exit_code` absent, `CamelExecStdoutTruncated` `true`, and
  `CamelExecStderrTruncated` `false`
- **AND** the grandchild is still executing, because a reaped child no
  longer guarantees process-group ownership (the test kills it as cleanup)
- **AND** the single profile permit is available after the call returns

#### Scenario: normal child exit drains output fully

- **GIVEN** a profile whose child writes `out-a` to stdout and `err-b` to
  stderr and exits 0
- **WHEN** the producer runs an exchange
- **THEN** the captured stdout bytes equal `out-a`, stderr bytes equal
  `err-b`, `CamelExecTimedOut` is `false`, and both truncation flags are false

#### Scenario: timeout reports timed_out and releases the permit

- **GIVEN** a profile (concurrency 1, `timeout_secs = 1`) running `sleep 30`
- **WHEN** the producer runs an exchange
- **THEN** the outcome is `Ok` with `CamelExecTimedOut` true and no exit code
- **AND** both streams reached EOF after the group kill, so the truncation
  flags are false for small output
- **AND** the single profile permit is available after the call returns

#### Scenario: child timeout preserves cap truncation

- **GIVEN** a profile (concurrency 1, `timeout_secs = 1`,
  `stdout_max_bytes = 1024`) whose child writes 4096 bytes to stdout and then
  runs `sleep 30` in the foreground
- **WHEN** the producer runs an exchange
- **THEN** the outcome is `Ok` with `CamelExecTimedOut` true and no exit code
- **AND** exactly 1024 stdout bytes are retained, `CamelExecStdoutTruncated`
  is `true`, and `CamelExecStderrTruncated` is `false`

#### Scenario: stdin-only expiry preserves exit code and sends no group signal

- **GIVEN** a profile (concurrency 1, `timeout_secs = 1`, default 1 MiB stdin
  cap) running `sh -c 'exec 3<&0; sleep 30 <&3 3<&- >/dev/null 2>/dev/null &
  exec 3<&-; echo $!'` with a 256 KiB input body (larger than the pipe
  buffer); the explicit `<&3` makes the grandchild hold the stdin pipe,
  because a non-interactive shell otherwise gives an asynchronous list
  `/dev/null` as stdin
- **WHEN** the producer runs the exchange
- **THEN** the outputs reach EOF while stdin stays blocked, so on expiry
  `CamelExecTimedOut` is `false`, `exit_code` is `Some(0)`, both stream
  truncation flags are `false`, and the grandchild is still executing
  (the test kills it as cleanup)
- **AND** the single profile permit is available after the call returns

#### Scenario: shell denied returns before permit acquisition

- **GIVEN** a profile rejected by the shell policy (`allow_shell = false`
  with a shell executable) sharing a single-permit semaphore whose sole permit
  is held by the test
- **WHEN** the producer runs an exchange
- **THEN** the call returns `Err` naming `ShellRejected` without blocking for
  the permit, and the held permit is unchanged

#### Scenario: spawn failure after permit acquisition releases the permit

- **GIVEN** a profile whose pinned executable path does not exist, sharing a
  single-permit semaphore whose sole permit is held by the test
- **WHEN** the producer runs an exchange in a task, then the test releases the
  held permit
- **THEN** the task blocks while the permit is held, then returns `Err`
  carrying `Spawn(NotFound)`, and the permit is available again
