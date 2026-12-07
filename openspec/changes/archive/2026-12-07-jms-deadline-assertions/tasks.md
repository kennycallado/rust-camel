# Tasks: jms-deadline-assertions

Test-only slice in `crates/components/camel-jms` (package `camel-component-jms`).
All cargo commands run from the worktree root with
`CARGO_TARGET_DIR=/home/shared/tmp/jms-deadline-assertions/target TMPDIR=/tmp`
exported. Single-phase change (no `## Phase N` grouping).

Mission-level gates run by the conductor at STAGE 4, NOT by any task:
`bash scripts/gates-local.sh` under a transient `systemd-run --user
--unit=gates-jms-deadline-assertions --collect` unit polled in-turn, the
repeated high-parallelism runs summary, `openspec validate
jms-deadline-assertions --type change --json`, `cargo fmt --check --all`,
`cargo clippy -p camel-component-jms --all-targets -- -D warnings`.
Tasks run the commands listed in their own blocks.

Line-number convention: every `file:line` below points at the BOUND
EXPRESSION line (the line carrying the `Duration::…` comparison operand),
not the `assert!(` opener.

## camel-jms test oracles

### Task 1.1: Capture before-fix load evidence (reproduce-or-rule-out the 49.x ms flake)

**Files:**
- `openspec/changes/jms-deadline-assertions/evidence/before-fix.md` (new)

**Steps:**
1. Warm up BEFORE any load: `CARGO_TARGET_DIR=/home/shared/tmp/jms-deadline-assertions/target TMPDIR=/tmp cargo test -p camel-component-jms --lib --no-run` then one idle run of the target test (no load generator) to characterize the baseline — it usually passes, but a baseline failure at the 50 ms bound is the reproduction and is expected evidence.
2. Start a load generator in another process: one CPU hog per core, each
   background PID captured into a list (`for i in $(seq "$(nproc)"); do yes > /dev/null & pids="$pids $!"; done`; `echo "$pids"` recorded in the evidence file). If PID capture is lost, cleanup targets only the PIDs recorded in the evidence file — never a host-global `pkill`.
3. With the code UNMODIFIED, run the flaky test 50 times under that load,
   capturing cargo's exit status IMMEDIATELY after the pipeline (before any
   comparison clobbers `PIPESTATUS`):
   `for i in $(seq 50); do CARGO_TARGET_DIR=/home/shared/tmp/jms-deadline-assertions/target TMPDIR=/tmp cargo test -p camel-component-jms --lib component::tests::t3_monitor_times_out_after_configured_timeout -- --exact 2>&1 | tee /tmp/jms-run-$i.log; rc=${PIPESTATUS[0]}; grep -q "1 passed" /tmp/jms-run-$i.log || echo "RUN $i NO-TEST-MATCH"; [ "$rc" -eq 0 ] || echo "RUN $i EXIT $rc"; done`
   A run that does not print `1 passed` is a FAILED run regardless of exit
   code (guards against a filter matching zero tests), and a non-zero
   `rc` is recorded as `RUN i EXIT rc`.
4. Run the full lib suite twice at high parallelism under the same load:
   `CARGO_TARGET_DIR=/home/shared/tmp/jms-deadline-assertions/target TMPDIR=/tmp cargo test -p camel-component-jms --lib -- --test-threads=16`
5. Write `evidence/before-fix.md`: the exact commands, the run counts, every
   failure with its full assertion message (the `49.x ms`-style elapsed value
   is the reproduction), the machine load at campaign start and end
   (`cat /proc/loadavg`, so the "under load" claim is verifiable), and an
   explicit outcome sentence — one of: "REPRODUCED" with the failure count
   and observed elapsed values; "NOT REPRODUCED" with "0 failures in 50
   targeted + 2 suite runs; the post-fix bound will sit below any plausible
   observation"; or the hybrid "REPRODUCED in baseline / NOT REPRODUCED
   under load" with the same numbers per batch, noting that CPU load masks
   the flake (late timer wake plus replacement install push `elapsed` back
   over the bound) and that the quiet-machine runs are the discriminating
   condition.
6. Kill the load generator (kill every recorded PID; no host-global
   `pkill`) as the
   last step of the task.

**Tests:**
- `t3_monitor_times_out_after_configured_timeout` (existing, UNMODIFIED in
  this task): arrange — `liveness_pool(20, 50, 1)`, gated scripted health
  server, stub replacement bridge (no initial child); act — hold the gate
  past the 50 ms deadline, await probe ack + replacement; assert —
  `ProbeOutcome::Timeout`, `elapsed >= 50 ms` (current bound), `elapsed < 1 s`,
  `attempts == 1`, `installed == true`, `installed_pid == rep_pid`, state
  `Ready`, late reply does not overwrite (assert excerpt — the fn's full
  assert inventory is untouched in this task). Command: the step-3 loop.
  Expected: usually PASS without deliberate load; a failure at the 50 ms
  bound is the reproduction and is recorded as evidence, not a task failure.

**Acceptance:**
- `evidence/before-fix.md` exists with commands, counts, all failure
  messages captured verbatim, and the explicit REPRODUCED / NOT REPRODUCED
  sentence.
- Every recorded load-generator PID is dead before the task reports back
  (`kill -0` fails for each); no host-global `pkill`/`pgrep` is used.

- [x] 1.1

### Task 1.2: Crate-wide audit of wall-clock duration bounds (class rule applied)

**Files:**
- `openspec/changes/jms-deadline-assertions/audit.md` (new)

**Steps:**
1. Enumerate every wall-clock measurement site in the crate — every
   `src/*.rs` (component.rs, consumer.rs, health.rs, bridge_client_test.rs,
   headers.rs, producer.rs, config.rs, bundle.rs, diagnostics.rs,
   metadata.rs, trace_context.rs, lib.rs) and `tests/*.rs`:
   `rg -n "elapsed\\(\\)|Instant::now|SystemTime" crates/components/camel-jms`
   plus the duration-comparison supplement
   `rg -n "assert!|assert_eq!|assert_ne!" -A 3 crates/components/camel-jms | rg "Duration::"`.
   Every hit is classified; none skipped.
2. Apply the class rule from `design.md` "Class rule (numeric)": a lower
   bound is IN CLASS when it sits within 5 ms of the earliest plausible
   measurement (nominal wait minus timer-floor undershoot — ~0.7–1 ms
   typical, 3.753 ms deepest observed (mission 695, 46.246955 ms at a 50 ms
   deadline));
   in-class ⇒ relax to `nominal − 10 ms`; margin ≥ 5 ms ⇒ keep and show the
   margin. Upper bounds and poll-with-deadline loops are kept unless their
   margin is also < 5 ms.
3. Write `audit.md`: one table row per site with exact `file:line` (bound
   expression line), the bound text, the nominal wait, the earliest plausible
   measurement, the margin, the decision (keep / relax / replace), and the
   reason. The table MUST cover these in-class sites explicitly:
   - `src/component.rs:5484` — `elapsed >= Duration::from_millis(50)` in
     `t3_monitor_times_out_after_configured_timeout` (assert opens at 5483),
     nominal 50 ms (the configured `health_timeout_ms`), margin 0 ⇒ relax
     to 40 ms.
   - `src/component.rs:5545` — `elapsed >= Duration::from_millis(20) * 3`
     in `t6_real_monitor_three_stale_periods_zero_restarts_and_stable_child`,
     nominal 60 ms (three 20 ms periods), margin 0 ⇒ relax to 50 ms.
   - `src/component.rs:5611` — `elapsed >= Duration::from_millis(20) * 3`
     in `t6_real_monitor_verified_down_false_false_zero_restarts`, nominal
     60 ms, margin 0 ⇒ relax to 50 ms.
   - `src/consumer.rs:6147` — `elapsed >= Duration::from_secs(2)` in
     `slow_progressing_connector_has_fixed_budget_and_never_restarts_live_bridge`,
     nominal 2 s (the production deadline), margin 0 ⇒ relax to 1990 ms.
   And these keep-decisions with margins shown:
   - `src/component.rs:5431` `< 1 s` (t2-style prompt-success test),
     `src/component.rs:5488` `< 1 s` (t3's "no hardcoded three-second
     deadline" upper bound), `src/component.rs:5549` `< 5 s`,
     `src/consumer.rs:1812` `< 1 s`, `src/consumer.rs:3665` `< 5 s`,
     `src/consumer.rs:6151` `<= 3 s` (upper bounds, margins ≥ 900 ms).
   - `src/bridge_client_test.rs:1380` and `src/component.rs:3861` (bounded
     poll-with-deadline loops, upper bounds; 3861 is the comparison, the
     2 s bound is passed at the `wait_monitor_exit` call site).
   Out-of-class sites get a one-line entry each with the decision
   "out-of-class" and its reason — configured timeouts and
   `tokio::time::timeout` wrappers (bounds on failure, not measured waits),
   `allow-test-sleep`-marked pacing sleeps, subprocess `sleep 30` stub
   scripts, and production or fixture measurement sites (e.g.
   `component.rs:1405`, `1429`, `1555` — production `Instant`
   bookkeeping; `component.rs:4147` — test fixture state construction
   (`BridgeState::Restarting { next_at }`), not a wall-clock measurement;
   none is a test assertion) — so the audit is visibly exhaustive.
4. Confirm in `audit.md` that `src/health.rs` timeout tests assert outcomes
   (Timeout/Success classification) rather than wall-clock bounds — with the
   rg evidence line that proves no `elapsed`/`Instant`/`SystemTime` site
   exists there.

**Tests:**
- `audit_completeness_check` (documentation verification): arrange — the
  finished `audit.md`; act — re-run
  `rg -n "elapsed\\(\\)|Instant::now|SystemTime" crates/components/camel-jms`
  and diff every hit against the table; assert — every hit has a table row
  (keep / relax / replace / out-of-class). Command: the rg command from
  step 1. Expected: zero unmatched hits.

**Acceptance:**
- `audit.md` table has a row for every rg hit; the four in-class sites are
  marked `relax` with the exact new bounds (40 ms, 50 ms, 50 ms, 1990 ms);
  every `keep` row shows a margin ≥ 5 ms.
- `openspec validate jms-deadline-assertions --type change --json` still
  exits 0.

- [x] 1.2

### Task 1.3: Relax the four in-class lower bounds with the measured-floor comment

**Files:**
- `crates/components/camel-jms/src/component.rs` (modified — test module only)
- `crates/components/camel-jms/src/consumer.rs` (modified — test module only)

**Steps:**
1. In `t3_monitor_times_out_after_configured_timeout` (`src/component.rs`),
   replace the lower bound and add the comment above it:
   ```rust
   // Timer-floor slack, not a weakened contract: the configured deadline is
   // 50 ms, and a tokio deadline can complete early relative to `Instant`
   // (millisecond clock granularity, wake lag, and the post-gate
   // observation point). Measured floor: 46.246955 ms without deliberate
   // load (mission 695 before-fix baseline, deepest undershoot 3.753 ms) and
   // 49.29969 ms (mission 654, bd rc-tlhv3) — CPU load masks the flake,
   // and the run without deliberate load reproduces it. The 10 ms slack is
   // 2.7x the deepest
   // observed undershoot. The measured span is the probe wait plus the
   // replacement install, so a zero-wait probe or a deadline shaved below
   // 40 ms (fast install) still fails; the upper bound and the outcome
   // assertions carry the rest.
   assert!(
       elapsed >= Duration::from_millis(40),
       "the probe must wait the configured deadline: {elapsed:?}"
   );
   ```
2. In `t6_real_monitor_three_stale_periods_zero_restarts_and_stable_child`
   and in `t6_real_monitor_verified_down_false_false_zero_restarts`
   (`src/component.rs`), replace `Duration::from_millis(20) * 3` with
   `Duration::from_millis(20) * 3 - Duration::from_millis(10)` in the
   `elapsed >= …` lower bound only, adding the same class of comment
   adapted to "three 20 ms periods, nominal 60 ms; 10 ms timer-floor slack
   (measured undershoot class: 3.753 ms deepest observed, mission 695;
   49.29969 ms at 50 ms in mission 654); still fails any schedule
   that fires the three probes without waiting the periods".
3. In `slow_progressing_connector_has_fixed_budget_and_never_restarts_live_bridge`
   (`src/consumer.rs`), replace `Duration::from_secs(2)` with
   `Duration::from_millis(1990)` in the `elapsed >= …` lower bound only,
   with the comment adapted to "2 s production deadline, 10 ms timer-floor
   slack; still proves the deadline was not shortened by more than 10 ms".
4. Touch nothing else: no production code, no upper bounds, no assertion
   messages other than the bound values, no sleeps, no other crates.

**Tests:**
- `t3_monitor_times_out_after_configured_timeout` (modified): arrange — as
  today (`liveness_pool(20, 50, 1)`, gated server, stub replacement bridge);
  act — hold the gate past the deadline, await ack + replacement; assert —
  `ProbeOutcome::Timeout`, `elapsed >= Duration::from_millis(40)`,
  `elapsed < Duration::from_secs(1)`, `attempts == 1`, `installed`,
  `installed_pid == rep_pid`, state `Ready`, late reply does not overwrite
  the replacement (assert excerpt — all other asserts byte-identical).
  Command:
  `cargo test -p camel-component-jms --lib component::tests::t3_monitor_times_out_after_configured_timeout -- --exact`.
  Expected: PASS (must print `1 passed`).
- `t6_real_monitor_three_stale_periods_zero_restarts_and_stable_child`
  (modified): arrange — `liveness_pool(20, 250, 5)`, scripted healthy
  replies, stub child; act — collect four probe acks; assert —
  `elapsed >= Duration::from_millis(20) * 3 - Duration::from_millis(10)`,
  `elapsed < 5 s`, all acks `Success`/`Ready`, `attempts == 0`,
  `fourth.index >= 3`, `fx.server_calls() >= 4`, `replacement_attempts == 0`,
  child PID unchanged (assert excerpt). Command:
  `cargo test -p camel-component-jms --lib component::tests::t6_real_monitor_three_stale_periods_zero_restarts_and_stable_child -- --exact`.
  Expected: PASS.
- `t6_real_monitor_verified_down_false_false_zero_restarts` (modified):
  arrange — `liveness_pool(20, 250, 5)`, scripted `false/false` replies;
  act — collect four probe acks; assert — `elapsed >= Duration::from_millis(20) * 3
  - Duration::from_millis(10)`, all acks `Success`/`Ready`, `attempts == 0`,
  `BrokerDown` reported, zero restarts, child kept (assert excerpt).
  Command:
  `cargo test -p camel-component-jms --lib component::tests::t6_real_monitor_verified_down_false_false_zero_restarts -- --exact`.
  Expected: PASS.
- `slow_progressing_connector_has_fixed_budget_and_never_restarts_live_bridge`
  (modified): arrange — a connector signalling progress but never
  completing; act — run `refresh_channel_or_request_probe` under its 3 s
  outer timeout; assert — `RecoveryOutcome::Continue`,
  `elapsed >= Duration::from_millis(1990)`, `elapsed <= Duration::from_secs(3)`,
  `progress >= 10`, not completed (assert excerpt — the fn's remaining
  assertions, including its control case, are byte-identical). Command:
  `cargo test -p camel-component-jms --lib slow_progressing_connector_has_fixed_budget_and_never_restarts_live_bridge`.
  Expected: PASS.

**Acceptance:**
- The four commands above each exit 0 and each prints `1 passed` for the
  named test (the consumer test name is matched by substring, so the run
  must report exactly `1 passed; 0 failed`).
- `cargo test -p camel-component-jms` exits 0 (AGENTS.md lane).
- `cargo fmt --check --all` exits 0 and
  `cargo clippy -p camel-component-jms --all-targets -- -D warnings` exits 0.
- `git diff` shows only lower-bound value changes, added comments, and
  whitespace — every upper bound line is byte-identical, and no line
  containing `sleep(` is added (`cargo xtask lint-test-sleep` exits 0).

- [x] 1.3

### Task 1.4: After-fix high-parallelism load proof and gate runs

**Files:**
- `openspec/changes/jms-deadline-assertions/evidence/after-fix.md` (new)

**Steps:**
1. Warm up BEFORE any load (same shape as Task 1.1 step 1: `--no-run` then
   one idle target-test run) so compilation is never measured under the load
   generator. The load generator (Task 1.1 step 2 shape, PID capture) starts
   only for the LOAD batch below.
2. Repeat the Task 1.1 campaign shape with the relaxed bounds in place,
   in two batches recorded SEPARATELY (the quiet batch is the discriminating
   proof — the mission 695 reproduction showed CPU load masks the flake):
   (a) QUIET batch: no load generator, 25 iterations of the exact t3 test
   (full path + `--exact`, `1 passed` grep as the pass oracle, `rc` via
   `rc=${PIPESTATUS[0]}` immediately after the pipeline — the step-3 loop of
   Task 1.1) plus 2 full-suite runs at
   `cargo test -p camel-component-jms --lib -- --test-threads=16`;
   (b) LOAD batch: load generator running, 25 iterations of the same loop
   plus 3 full-suite runs at `--test-threads=16`;
   then 2 runs of the AGENTS.md lane `cargo test -p camel-component-jms`
   (quiet). Total: 50 targeted + 5 suite + 2 lane = 57 runs.
3. Record in `evidence/after-fix.md`: exact commands, per-run results (the
   `1 passed` grep oracle plus cargo's own exit status captured via
   `rc=${PIPESTATUS[0]}` immediately after each pipeline, before any
   comparison clobbers it), pass counts, the machine load at campaign start
   and end (`cat /proc/loadavg`), machine context (`nproc`, what else was
   running), and the
   before/after summary referencing `evidence/before-fix.md` — the observed
   floors (46.246955 ms reproduction without deliberate load with 3.753 ms
   deepest
   undershoot; 49.29969 ms in mission 654) and why the new bounds (40/50 ms
   and 1990 ms) sit below any plausible observation (10 ms slack = 2.7x the
   deepest observed undershoot). The quiet-batch results are the proof the
   bound cannot fire on timer granularity; the load-batch results are the
   regression guard.
4. Kill all load-generator PIDs (kill every recorded PID; no host-global
   `pkill`) before reporting back.
5. Report the target-directory size:
   `du -sh /home/shared/tmp/jms-deadline-assertions/target`.

**Tests:**
- `t3_monitor_times_out_after_configured_timeout` (post-fix, repeated):
  arrange — 25 runs quiet + 25 runs with the load generator; act — the exact
  test via the Task 1.1 step-3 loop; assert —
  all 50 print `1 passed` (the 40 ms floor is 2.7x the deepest observed
  undershoot and cannot be breached by timer granularity; a failure now
  means the probe did not wait the configured
  deadline). Command: the Task 1.1 step-3 loop. Expected: 50/50 PASS, with
  the quiet batch named as the discriminating proof.
- `full_lib_suite_high_parallelism` (post-fix, repeated): arrange — 2 quiet
  runs + 3 runs with the load generator; act — the full lib suite at
  `--test-threads=16`; assert — all 5 exit 0 with the suite's full test
  count executed (compare the `N passed` totals across runs — a zero-test
  run is a failure). Command: the step-2 suite runs. Expected: 5/5 PASS.

**Acceptance:**
- `evidence/after-fix.md` exists with per-run results (grep oracle and exit
  status) and pass counts
  (57 recorded runs: 50 targeted + 5 suite + 2 lane), the before/after
  summary, and the target size line.
- All 57 runs exit 0 and the targeted runs each report `1 passed`. Any
  non-zero exit or zero-test run is investigated: a failure caused by this
  change's relaxed bounds is fixed before the task is marked done; an
  UNRELATED flake (an upper bound, a fixture helper, a peer-agent load
  artifact) is documented verbatim in `after-fix.md` and escalated to bd
  from the repo root (`bd create "<flake summary>" -t bug -p 2
  --deps discovered-from:rc-tlhv3`) — it is NOT fixed in this change, whose
  scope is the four lower bounds and nothing else.

- [x] 1.4
