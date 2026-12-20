# Tasks: jms-test-bridge-orphans

Single phase (design.md `## Phases`: one coherent slice — the proof suite). The suite
`crates/camel-test/tests/jms_bridge_orphan_census_test.rs` already exists on the branch
(commits fe5997c29 → 0039d656d, spec gate CLOSED-BY-RULING at 6005aa6cd); these tasks
CONFORM it to the ruling's required-test contract and produce the gate evidence.

ATTRIBUTION PRINCIPLE (applies to every process check in this plan): attribution uses the
EXACT unique tag value inherited via the process environment — never a path regex, never
a cmdline guess, never a bare snapshot diff. `exec` PRESERVES the environment, so the
single-process fixture (`exec sleep 300` inside the tagged script) keeps
`JMS_ORPHAN_CENSUS_TAG=<unique-tag>` in `/proc/<pid>/environ` for its whole lifetime.
Group-ID ownership is NEVER inferred from census membership alone (IDs are reusable).

## camel-test proof suite

### Task 1.1: Conform the orphan-census proof suite to the ruling contract

**Files:**
- `crates/camel-test/tests/jms_bridge_orphan_census_test.rs` (modified — steps 2-6 define
  the required changes; the rest is an audit)

**Steps:**
1. Audit the committed suite against the ruling's required-test contract, item by item,
   recording PASS/GAP for each in the task report:
   a. Re-exec child runs a REAL `BridgeProcess::start` in the shared-pool shape —
      `BridgeProcessConfig::jms` over a stand-in ready-line script with an unreachable
      broker URL, then `std::mem::forget(process)` (function `orphan_census_child_mode`,
      `MODE_GUARD` arm).
   b. Group isolation cannot reach the runner's group — audit the kill paths SEPARATELY
      (group membership alone does not establish ownership after ID reuse):
      i. pinned unreaped-leader path: `run_child`'s failure path signals
         `kill(-child_pgid)` DIRECTLY (not via `kill_group_verified`) while the re-exec
         leader is still unreaped — the liveness of the leader pins the group ID to the
         fixture, and the ID is disjoint from the runner's group by
         `process_group(0)`; verify the comment/SAFETY text says exactly this;
      ii. reaped-leader path: REMOVED. Membership-only or tag-scan-gated signaling of a
         possibly-reaped leader's group is a GAP by definition (a tag identifies a
         process but does not pin a group ID: the tagged member can exit between census
         and signal, and `ECHILD` from a probe does not prove pinning). The safe
         correction this task MUST implement: `run_child` observes the child's exit
         WITHOUT reaping it — a non-reaping `waitid(P_PID, WNOWAIT | WEXITED | WNOHANG)`
         probe whose STATUS distinguishes success from failure without reaping (a probe
         error such as `ECHILD` is evidence-unavailable: it never proves the group is
         pinned and never authorizes a signal) — and on failure signals the still-pinned
         group FIRST; only after the signal does it reap via a BOUNDED `try_wait` loop
         and run the census-based waits. One ordering covers both failure shapes (stall
         and non-success exit); there is no branch that signals an already-reaped
         leader's group;
      iii. recorded-bridge path: `kill_group_verified(pgrp, member_pid)` refuses
         `pgid == runner_pgrp()` (read from `/proc/self/stat`), refuses groups whose
         ownership is not confirmed via the recorded member's `/proc` pgrp, and skips
         when the recorded member is gone.
   c. Parent census: `kill(-pgid, 0)` probe where ONLY `libc::ESRCH` establishes absence
      and any other error falls through to per-member enumeration; `/proc/<pid>/stat`
      parsing that EXCLUDES ONLY `Z`/`X` states; ENOENT = member gone (race); any other
      read error = `Err` = census failure (function `group_survivors` + `pid_state_pgrp`).
   d. Negative control catches the unguarded survivor by its EXACT recorded pid and then
      cleans it up (test `census_detects_unguarded_survivor_negative_control`:
      recorded-pid poll loop, `kill_group_verified`, bounded census-based verify-empty
      loop).
   e. Handoff published BEFORE `mem::forget` in guard mode; plain mode writes the handoff
      immediately after spawn and kills the child's group on write failure (child-modes
      arm of `orphan_census_child_mode`).
   f. Every wait bounded: no unbounded `child.wait()` (`wait_child_bounded`,
      `wait_survivors_bounded`, deadline arithmetic on `Instant::now()`); no free-port
      probing anywhere (the stand-in announces the fixed literal port 12345 that nothing
      binds).
2. Required fix A — failure-path signal ordering (audit item 1b.ii): restructure
   `run_child`'s poll loop to DETECT child exit via a non-reaping probe
   (`libc::waitid(P_PID, pid, WNOWAIT | WEXITED | WNOHANG)` whose STATUS distinguishes
   success from failure WITHOUT reaping; a probe error such as `ECHILD` is
   evidence-unavailable and never authorizes a signal) and deliver the child-group
   SIGKILL while the leader is still unreaped; only after the signal, reap the leader
   with a BOUNDED `try_wait` loop and run the census-based waits. The previous
   reaped-leader kill branch (signal gated on a tag/census scan) is DELETED — there is
   no code path that signals a group whose leader has already been reaped.
3. Required fix B — tag-identity helper: add `fixture_tagged_processes(marker) -> Vec<u32>`
   scanning `/proc` for processes whose `/proc/<pid>/environ` contains the EXACT line
   `JMS_ORPHAN_CENSUS_RUN_MARKER=<marker>` and whose state is non-Z/X (unreadable environ
   for an own-uid process = evidence unavailable → the caller fails; ENOENT = gone).
   `exec` preserves the environment, so the single-process fixture (stand-in script ends
   in `exec sleep 300` — KEEP the exec; do NOT replace it with a shell loop or bare
   sleep) carries the inherited marker through its whole lifetime. The suite reads the
   optional `JMS_ORPHAN_CENSUS_RUN_MARKER` env (the parent forwards it to every re-exec
   child via the spawn env); the helper backs the failure-path regression test (step 4),
   and the post-run stray check (step 8) applies the same environ-exact semantics via
   the manual scan. The per-test tag statics
   remain for the pid-identity assertions; the marker is the invocation-scoped identity.
4. Required fix C — failure-capable regression test: add a 4th test
   `run_child_failure_cleans_up_fixture` that injects failure AFTER a live tagged
   stand-in exists (an invalid-mode panic spawns nothing and would make the check
   vacuous): new child mode `MODE_FAIL_AFTER_SPAWN` — spawn the real unguarded stand-in
   (tagged via the inherited marker), publish the handoff, then exit non-zero
   (`std::process::exit(1)`). The parent's `run_child` failure path then (per fix A)
   observes the exit without reaping, signals the still-pinned child group, reaps the
   leader (bounded), and waits. Assert, via a thin helper run under
   `std::panic::catch_unwind`: the panic message names the failure, the leader was
   reaped, and `fixture_tagged_processes(marker)` is EMPTY — proving group cleanup
   actually ran for a live fixture (if the signaling/reaping order regressed, tagged
   survivors remain and the test fails).
5. Run `cargo fmt --all` in the worktree.
6. Run the suite: `CARGO_TARGET_DIR=/home/shared/tmp/jms-test-bridge-orphans/target cargo
   test -p camel-test --features integration-tests --test jms_bridge_orphan_census_test`
   (now 4 tests).
7. Run `cargo clippy -p camel-test --all-targets --features integration-tests --
   -D warnings` (the `--features integration-tests` is MANDATORY: the proof file is
   `#![cfg(all(feature = "integration-tests", target_os = "linux"))]`, so without the
   feature the clippy gate silently lints nothing of this change), plus `cargo xtask
   lint-unbounded-wait` and `cargo xtask lint-test-sleep` (with the same target dir).
8. Post-run run-scoped stray check: scan `/proc` for any process whose environ contains
   the invocation's EXACT `JMS_ORPHAN_CENSUS_RUN_MARKER=<marker>` line (set by the
   invoking task/window; forwarded to every fixture process by the suite) with state
   non-Z/X — ZERO matches required (invocation-scoped attribution BY CONSTRUCTION: the
   marker value is unique to this suite invocation; another worktree running this suite
   carries a different marker and cannot match). The fixture is single-process
   (`exec sleep 300`), so no untagged sleep child can outlive it. Report the scan.
9. Post-cap kill-ordering invariants (regression tripwire): kills are delivered before
   all bounded waits, the leader is never reaped before its group is signaled, and no
   code path signals a group whose leader is already reaped (reused-ID guard; the
   reaped-leader branch is deleted) — verified in `run_child`'s failure path and
   `kill_group_verified` (design.md "Isolation contract" bullet).

**Tests:** (executable spec — the suite IS the test artifact)
- `guarded_bridge_leaves_zero_orphans`: setup — parent test binary on Linux with
  `target_os = "linux"` cfg active; action — re-exec this binary in `MODE_GUARD` (child
  spawns the real stand-in bridge via `BridgeProcess::start`, publishes the handoff,
  `mem::forget`s it, exits), then poll `group_survivors(pgrp)`; assert — census returns an
  empty survivor list within the bounded 10 s window (no non-Z/X member of the bridge's
  watchdog group survives the child's normal exit).
- `census_detects_unguarded_survivor_negative_control`: setup — same re-exec harness in
  `MODE_PLAIN` (unguarded stand-in inherits the isolated child's group); action — poll
  `group_survivors(pgrp)` for the RECORDED stand-in pid, then `kill_group_verified` and
  bounded verify-empty; assert — the recorded pid is seen live (non-Z/X) before cleanup
  (a blind census fails the test) and the group has no live members after cleanup.
- `run_child_failure_cleans_up_fixture` (NEW, step 4): setup — `MODE_FAIL_AFTER_SPAWN`
  child: spawns the real unguarded stand-in (live, tagged via the inherited
  `JMS_ORPHAN_CENSUS_RUN_MARKER`), publishes the handoff, then exits non-zero; action —
  the parent failure path observes the exit WITHOUT reaping, signals the still-pinned
  group, reaps the leader (bounded), and waits; assert — the panic names the failure,
  the leader was reaped, and `fixture_tagged_processes(marker)` returns an EMPTY list
  (a deleted group-cleanup path leaves tagged survivors and fails the test).
- `orphan_census_child_mode`: setup — normal `cargo test` run without `MODE_ENV`; action —
  the fn returns immediately; assert — no side effects (this is the no-op guard making the
  suite safe under default runs).

**Acceptance:**
- The audit table (items 1a-1f, the three kill paths 1b.i-iii — with 1b.ii's
  reaped-leader branch DELETED — and the step-9 kill-order invariants) shows PASS for
  every item, or the GAP was fixed in the one file and the audit re-run shows PASS.
  Membership-only kill evidence and any signal of an already-reaped leader's group are
  GAPs by definition and must not survive to the report.
- The three required fixes (A: non-reaping exit observation via waitid status +
  signal-before-reap + deleted reaped-leader branch; B:
  `fixture_tagged_processes` environ-exact-RUN_MARKER helper; C: the failure-capable
  `MODE_FAIL_AFTER_SPAWN` regression test) are present in the one file.
- `cargo test -p camel-test --features integration-tests --test
  jms_bridge_orphan_census_test` exits 0 with 4 tests passed.
- `cargo clippy -p camel-test --all-targets --features integration-tests -- -D warnings`
  exits 0 (the proof file is feature-gated; without the feature the gate is vacuous).
- `cargo xtask lint-unbounded-wait` exits 0; `cargo xtask lint-test-sleep` exits 0.
- `git status --short` shows no file outside
  `crates/camel-test/tests/jms_bridge_orphan_census_test.rs` modified.
- The post-run environ-tag scan (step 8) returns zero matches.

- [x] 1.1

### Task 1.2: Full gate sweep + orphan-census evidence

**Files:**
- `crates/camel-test/tests/jms_bridge_orphan_census_test.rs` (read-only this task)

**Steps:**
1. Confirm scope purity: `git diff 0f768fabf...HEAD --name-only` must list ONLY
   `openspec/changes/jms-test-bridge-orphans/**` and
   `crates/camel-test/tests/jms_bridge_orphan_census_test.rs` (the temp probe file was
   added and deleted inside this range and must NOT appear). Any other path = STOP and
   report.
2. `openspec validate jms-test-bridge-orphans --type change --json` must report
   `valid: true` (delta-structure; skip_specs INFO acceptable).
3. Compile gate: `CARGO_TARGET_DIR=/home/shared/tmp/jms-test-bridge-orphans/target cargo
   test -p camel-test --features integration-tests --no-run`.
4. Lib gate: `CARGO_TARGET_DIR=/home/shared/tmp/jms-test-bridge-orphans/target cargo test
   -p camel-test --lib`.
5. Suite gate: generate an invocation marker
   (`JMS_ORPHAN_CENSUS_RUN_MARKER=jms-orphan-suite-<millis>-<runner-pid>`) and run
   `CARGO_TARGET_DIR=/home/shared/tmp/jms-test-bridge-orphans/target
   JMS_ORPHAN_CENSUS_RUN_MARKER=<marker> cargo test -p camel-test --features
   integration-tests --test jms_bridge_orphan_census_test` (the marker scopes the
   step-8 stray check to THIS invocation; another worktree's concurrent suite run
   cannot match it).
6. Clippy + fmt: `cargo clippy -p camel-test --all-targets --features
   integration-tests -- -D warnings` (feature MANDATORY — the proof file is
   `#![cfg(all(feature = "integration-tests", target_os = "linux"))]`) and
   `cargo fmt --check --all`.
7. Registry sweep: check `df -h /home/shared` (abort/park if < 15 G free), then run
   `systemd-run --user --wait --same-dir --unit=gates-jms-test-bridge-orphans --collect
   bash -c 'export CARGO_TARGET_DIR=/home/shared/tmp/jms-test-bridge-orphans/target;
   nix develop -c bash scripts/gates-local.sh'` and POLL it in this turn (`systemctl
   --user is-active gates-jms-test-bridge-orphans` + `journalctl --user -u
   gates-jms-test-bridge-orphans`) until it exits; record the exit code. The
   `--same-dir` + `nix develop -c` flags are mandatory (a bare `--user` unit starts in
   $HOME without the dev-shell toolchain).
8. Post-sweep run-scoped stray check (scoped to the step-5 invocation): scan `/proc` for
   processes whose environ contains the EXACT
   `JMS_ORPHAN_CENSUS_RUN_MARKER=<step-5 marker>` line with state non-Z/X — ZERO
   matches required. Another worktree running this suite concurrently carries a
   DIFFERENT marker and cannot match; no cross-invocation false failures are possible.
9. Docker lane: if `docker info` succeeds, generate a unique lane marker
   (`JMS_ORPHAN_LANE_MARKER=jms-orphan-lane-<millis>-<runner-pid>`), export it for the
   lane run, and run `CARGO_TARGET_DIR=/home/shared/tmp/jms-test-bridge-orphans/target
   JMS_ORPHAN_LANE_MARKER=<marker> cargo test -p camel-test --features
   integration-tests --test jms_test` (the AGENTS.md lane declares this row under docker
   mode). The marker propagates to every spawned bridge (tokio Command inherits the
   parent environment; the pool only adds/removes its own TLS keys), so the bridge is
   attributable to THIS lane by environ. Record the required-infra outcome (the lane
   runs REAL broker containers + the cached jms-bridge binary). If Docker is
   unavailable, record "skipped: no Docker".
10. Post-lane orphan census with marker attribution: scan `/proc` for processes whose
    environ contains the EXACT `JMS_ORPHAN_LANE_MARKER=<marker>` value with state
    non-Z/X — the pass condition is ZERO matches (run-owned attribution BY
    CONSTRUCTION; bridges from concurrent runs do not carry this marker). If the lane
    was skipped (step 9), record the census as `not applicable (lane skipped)` — no
    baseline diff is used anywhere. Any unexpected match is recorded with
    pid/exe/state/ppid and fails the gate.

**Tests:** (executable spec — the gates ARE the tests)
- `gates-local.sh exit code`: setup — worktree at HEAD with the task-1.1-clean tree;
  action — run the transient unit to completion in-turn; assert — exit code 0 (registry
  sweep green; network gates skipped by the script's own default are CI-owned, not
  failures).
- `jms_test docker lane`: setup — Docker available, `apache/activemq-classic:5.18.3` and
  `apache/activemq-artemis:2.36.0-alpine` images pre-pulled, jms-bridge 0.9.1 in
  `~/.cache/rust-camel/jms-bridge`, unique `JMS_ORPHAN_LANE_MARKER` exported; action —
  run the lane command; assert — suite exit 0 AND the post-lane environ-marker census
  finds ZERO live processes carrying the marker (the zero-orphan pass condition of
  test-determinism "Runner pollution hygiene in test execution", attributed to this run
  by construction).

**Acceptance:**
- Step 1 scope purity holds (only the change dir + the one test file differ from base).
- Step 2 openspec validate: `valid: true`.
- Step 3 compile gate exits 0; step 4 lib gate exits 0; step 5 suite gate exits 0 with 4
  tests passed; step 6 clippy (WITH `--features integration-tests`) and fmt exit 0.
- Step 7 gates-local.sh transient unit exits 0 (REQUIRED — a non-zero exit is a STOP,
  not an accepted outcome; network gates skipped by the script's own default are
  CI-owned, not failures). Exit code recorded.
- Step 8 environ-tag scan returns ZERO matches.
- Step 9 docker lane: REQUIRED exit 0 when Docker is available — a red run is NOT an
  accepted outcome (it is a STOP with the failure recorded); when Docker is unavailable
  record exactly `skipped: no Docker`. The required-infra outcome (run+green / STOP+red /
  skipped) is stated verbatim in the task report.
  - EXEMPTION RECORDED (window 4, conductor pre-existing-failure protocol): the lane ran
    RED (61 passed / 12 failed, every failure `jms-bridge binary not found` at
    `tests/support/jms_bridge_procs.rs:51` — `require_jms_bridge_binary` resolves ONLY
    `CAMEL_JMS_BRIDGE_BINARY_PATH` or the workspace dev build, skipping the cache tier by
    design). The helper and all 12 failing tests are BYTE-IDENTICAL on main
    (`git diff 0f768fabf HEAD` over `tests/support/` + `jms_test.rs` is empty) — an
    environmental precondition, causally independent of this change. bd follow-up
    **rc-7i86x** filed; the lane is CI-owned (docker mode, prebuilt binary). All
    pool-backed tests (the surface this change pins) passed; the post-lane marker census
    found zero orphans.
- Step 10 census: ZERO environ-marker matches (run-owned attribution BY CONSTRUCTION);
  recorded as `not applicable (lane skipped)` when step 9 skipped. Any match recorded
  with pid/exe/state/ppid and fails the gate.
- `df -h /home/shared` recorded before and after the sweep (>= 15 G free throughout).
- NIX: every project command above runs with the dev shell available — this session has
  `$IN_NIX_SHELL` set (impure), so bare commands are executed directly per AGENTS.md rule
  1; a worker finding `$IN_NIX_SHELL` unset MUST wrap each command in `nix develop -c`.

- [x] 1.2
