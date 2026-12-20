# Proposal: jms-test-bridge-orphans

## Why

bd rc-57lfh was filed (2026-10-08) against jms-bridge processes surviving `camel-test`
`jms_test` runs. Sixteen days later, `8aee52fb8` (mission 390) gave every `BridgeProcess::start`
a deterministic supervision mechanism: on Unix a `GroupGuard` shell watchdog leads the bridge's
process group, holds a `pipe2(O_CLOEXEC)` liveness pipe whose write end only the parent owns,
and — because the kernel closes that pipe on EVERY parent exit, including SIGKILL —
`SIGKILL`s the whole group at EOF (`crates/services/camel-bridge/src/group.rs`). The mission-779
probe proved the mechanism empirically: a `mem::forget`-ed stand-in bridge (the exact
static-pool shape of `tests/support/jms.rs`) was killed 50 ms after its parent binary exited,
and a real shared-pool `jms_test` run on unfixed main left zero jms-bridge processes. Criterion
2 of bd ("terminated deterministically") is therefore already met by GroupGuard, and criterion
1 (zero orphans) already holds on Linux — but nothing EXECUTES that contract, so a watchdog
regression would silently reintroduce orphans. The canon `test-determinism` "Runner pollution
hygiene in test execution" requirement makes a zero-orphan count the pass condition.

## What Changes

- Add ONE camel-test integration test binary,
  `tests/jms_bridge_orphan_census_test.rs`, that pins the zero-orphan contract: a re-exec
  child spawns the REAL `BridgeProcess::start` shared-pool shape (`mem::forget`, stand-in
  script) and exits; the parent runs a zombie-aware process-group census — `kill(-pgrp, 0)`
  plus `/proc/*/stat` member enumeration that IGNORES ONLY `Z`/`X` states and FAILS when
  evidence cannot be read (unreadable `/proc` is never absence).
- Mandatory NEGATIVE CONTROL: the same child shape spawned WITHOUT the guard (plain
  `Command`, own process group) MUST be caught by the census as a live survivor — proving the
  proof can fail — after which the control's group is cleanup-killed so the suite leaves no
  orphans.
- NO other changes: the `atexit`-registry teardown from earlier design rounds is dropped per
  the e_opus ruling (risky tokio-in-atexit; GroupGuard is the deterministic mechanism and
  strictly stronger). Explicit pre-exit stop+reap stays out of scope (future p4 bd, park
  note). No `camel-bridge` change, no `src/` change, no harness rewiring.
- `design.md` names GroupGuard as the mechanism and cites the component-side populated-slot
  evidence (`bridge_pid_accessor_returns_live_child_pid`).

## Acceptance criteria

- The proof suite passes: guarded child leaves zero non-Z/X group members within a bounded
  10 s window (criterion 1, pinned as an executable regression guard).
- The negative control FAILS the suite if the census cannot see an unguarded survivor, and
  the suite cleans up what it spawns.
- All waits bounded; `lint-unbounded-wait` / `lint-test-sleep` clean; no free-port probing.
- Existing `jms_test` paths untouched (zero harness edits).

## Risk budget

- The suite spawns real (stand-in) processes; every one is either killed by the watchdog
  (positive case) or cleanup-killed by the test (negative case) — the suite must never leave
  orphans itself. Poll windows (10 s) tolerate slow machines; unreadable-evidence failures
  are surfaced as census failures, not silent passes.
- Out of bounds: `camel-bridge`/`src/` edits, harness code changes, CI files, spec canon.
