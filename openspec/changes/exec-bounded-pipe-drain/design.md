# Design: exec-bounded-pipe-drain

## Probe facts (verified at `4cfe8420d`)

- `ExecProducer::run` (`producer.rs:94-235`) acquires the profile permit at
  line 140 (`Semaphore::acquire`) as a local `_permit`; RAII releases it when
  `run` returns, so the leak is a hung `run` task, not a missing drop.
  Pre-spawn denials (arg policy, shell reject, workdir, stdin cap) return
  before the acquire; spawn failure returns after acquire.
- `spawn_and_collect` (`producer.rs:237-291`):
  - `process::spawn` (`process.rs:53-77`) sets `kill_on_drop(true)` and, on
    Unix, `process_group(0)` at line 74: pgid == child pid.
  - Spawns `out_task` (stdout), `err_task` (stderr) at 252-253 and
    `stdin_task` at 254-260.
  - `tokio::select!` (266-277) races `child.wait()` against `sleep(timeout)`.
    Timeout branch calls `process::kill_tree(&mut child)` then `child.wait()`.
  - After either branch: stdin awaited with a 2 s cap (280), then
    `out_task.await` and `err_task.await` with **no deadline** (281-282).
- `process::kill_tree` (`process.rs:82-97`): Unix kills `-pid`; non-Unix calls
  `child.start_kill()`. Both are only valid while the child is unreaped; after
  `child.wait()` reaps, `Child::id()` is `None` and the number may be reused.
- Failure: `sh -c 'sleep 30 &'` exits 0; the grandchild inherits the pipe
  write ends; drain tasks never see EOF; `run` never returns; permit held.
- Canonical spec `component-exec` has only the resultBody requirement.

## Approach

1. `process.rs`:
   - `pub fn kill_process_group(pgid: u32)`: Unix `kill(-(pgid as i32),
     SIGKILL)` guarded for `pgid != 0`; non-Unix no-op. `kill_tree` delegates
     on Unix and keeps `child.start_kill()` on non-Unix.
   - Shared drain capture: `DrainPair` owning ONE `Mutex` over both streams
     (`frozen`, per-stream `buf`, `cap_truncated`, `done`). Each drain task
     appends under that lock and is a no-op once `frozen`; on EOF or read
     error it sets `done = true`. `freeze()` takes the same lock, sets
     `frozen = true`, and returns both snapshots at one coherent instant:
     per stream `truncated = cap_truncated || !done`. EOF and read errors only
     set `done`: they never clear `cap_truncated` and add no truncation of
     their own (same rule as today's `drain_with_cap`). `take_bytes()` is the
     same freeze operation used after a normal join (tasks done).
   - Linux non-reaping exit wait: `open_pidfd(child_pid) -> Option<OwnedFd>`
     via `pidfd_open`, awaited asynchronously with
     `tokio::io::unix::AsyncFd` (needs the `net` tokio feature). The pidfd
     becomes readable when the direct child terminates; no blocking-pool
     admission, no reaping. No `waitid WNOWAIT` / `spawn_blocking` anywhere.
     Setup can fail: `pidfd_open` errors (`ENOSYS` before Linux 5.3, `EPERM`
     under seccomp, `EMFILE`) or `AsyncFd::new` errors (runtime without the
     IO driver). On any setup failure the helper returns `None` and the
     producer takes the reaping fallback of step 2 for this exchange, with
     one `debug!` line. A readiness error after setup also falls back: the
     producer continues with `child.wait()` under the same deadline select.
     The mode is an internal enum `ExitWatchMode { Auto, ReapOnly }`:
     production passes `Auto`, non-Linux builds resolve `Auto` to
     `ReapOnly`, and crate-internal tests pass `ReapOnly` to exercise the
     fallback on Linux.
2. `producer.rs::spawn_and_collect`:
   - Record `let wait_start = Instant::now();` before the wait. Capture
     `let mut unreaped_pid: Option<u32> = child.id();` right after spawn —
     this is the ownership state. Every `child.wait()` call clears it
     (`unreaped_pid = None`).
   - Unix timeout branch keeps `process::kill_tree(&mut child)` BEFORE
     `child.wait()` (child unreaped, ownership valid, as today; non-Unix
     keeps `start_kill`), then reaps and clears ownership.
   - Linux exit detection: `select!` on pidfd readability vs `sleep(timeout)`.
     On exit the child stays unreaped (`unreaped_pid` stays `Some`). On other
     platforms, and on Linux when the exit watch is unavailable (`ReapOnly`,
     setup failure, or readiness error), the select waits on `child.wait()`
     directly, reaps, and clears ownership, so those paths never post-exit
     group-signal.
   - No `Instant + Duration`: remaining deadline is
     `timeout.saturating_sub(wait_start.elapsed())`; `drain_budget =
     remaining.max(DRAIN_GRACE)` with `DRAIN_GRACE = Duration::from_millis(500)`
     — a floor on remaining time, never additive.
   - One shared post-wait budget: a single `tokio::time::timeout(
     drain_budget, ..)` concurrently joins stdin-task completion with both
     drain tasks, so stdin cannot consume the budget before the output drain
     starts.
   - On expiry: `let frozen = pair.freeze();` FIRST (one lock, coherent
     freeze point for both streams; later EOF or task writes cannot mutate
     it). Then classify EXCLUSIVELY from the frozen per-stream `done` flags.
     `JoinHandle::is_finished()` is never consulted: a task can set `done`
     and still be running, or finish after the freeze. If both frozen output
     flags are `done`, the outcome is the stdin-only case, even when stdin
     also completed between expiry and the freeze:
     - Any frozen output stream not done: if `unreaped_pid` is `Some` (only
       reachable on the Linux pidfd path) call `kill_process_group(pid)`;
       otherwise skip the signal (already reaped or no process groups). Abort
       stdin/out/err tasks; `timed_out = true`; `exit_code = None`.
     - Both frozen output flags done (stdin-only expiry): abort stdin; no group
       signal; `timed_out` unchanged; `exit_code` preserved.
     - Finally reap (`child.wait()`, only on the exit branch; the timeout
       branch already reaped) and clear ownership.
   - Non-expiry: outputs finished; `pair.freeze()` snapshot gives bytes and
     `cap_truncated` only (done true). Child timeout followed by group kill
     closes pipes → tasks finish before expiry → the EOF adds no truncation;
     each flag equals `cap_truncated` (true when output overflowed the cap).
3. Permit release stays RAII; tests prove each path.
4. No change to `RawResult`, headers, audit, metrics, or normal-path bytes.

## Affected crates

- `camel-component-exec`: `src/process.rs`, `src/producer.rs`, `Cargo.toml`
  (add tokio `net` feature for `AsyncFd`), tests, `CONTEXT.md` (one line).

## Architecture boundaries

Component-local (ADR-0037 fail-closed exec posture; ADR-0032 trust boundary:
operator allowlist is trusted). No core, API, or DSL change. Reuses the
existing process group (Unix) instead of adding a new sandbox.

## Alternatives considered

- Reuse `kill_tree` after `child.wait()`: rejected, `Child::id()` is `None`
  after reaping and the pgid may be reused.
- `spawn_blocking` + `waitid WNOWAIT`: rejected, blocking-pool admission can
  delay exit detection past the deadline and turn a success into a timeout.
- Abort drain tasks without a shared capture: rejected, loses partial output.
- Fold stdin write timeout into drain classification: rejected, a child that
  exits without reading stdin is a normal exit, not a drain timeout.
