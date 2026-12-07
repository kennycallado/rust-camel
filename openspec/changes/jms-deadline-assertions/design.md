# Design: jms-deadline-assertions

## Approach

Test-only change in `crates/components/camel-jms` (bd `rc-tlhv3`).

1. **The bound.** At `component.rs:5484` (assert opening at 5483) replace the
   lower bound
   `elapsed >= Duration::from_millis(50)` with `>= Duration::from_millis(40)`,
   keeping the assertion message. Add a comment citing the measured floor:
   observed 46.246955 ms against a 50 ms configured deadline (mission 695
   before-fix baseline reproduction, quiet machine — `evidence/before-fix.md`),
   and 49.29969 ms in mission 654 (`cargo test --workspace --lib`): up to
   ~3.75 ms of shortfall from tokio timer resolution (≈ 1 ms granularity)
   plus wake lag and the post-gate observation point. The 10 ms slack
   (50 → 40 ms) is 2.7× the deepest observed undershoot. The comment does
   NOT attribute the failure to CPU load — the reproduction showed load
   masks it. Residual discriminating power, stated honestly: the assertion
   fails any early return more than 10 ms early (zero-wait probe, shaved
   20/30 ms deadline); a regression that shaves the deadline to 40–50 ms is
   indistinguishable from on-time under jitter and is out of reach of a
   wall-clock oracle. The contract enforced is "waits the configured
   deadline within a 10 ms timer-floor tolerance", not "≥ 50.000000 ms".
2. **Class rule (numeric, so the audit is verifiable).** A wall-clock lower
   bound is IN CLASS when the bound sits within 5 ms of the earliest
   plausible measurement (nominal wait minus the timer-floor undershoot —
   ~0.7–1 ms typical, 3.753 ms deepest observed, so every real in-class case
   here has margin 0) — it can then fail for the reason 5483 failed. In-class bounds
   are relaxed to `nominal − 10 ms` with a comment citing the measured floor
   (46.246955 ms deepest observed, mission 695; 49.29969 ms, mission 654). A bound whose margin to the earliest plausible measurement is
   ≥ 5 ms is KEPT, and the audit shows that margin. Upper bounds against
   multi-second windows are kept unless their margin is also < 5 ms.
   The audit table must cover, explicitly and by exact file:line
   (bound-expression line), at least:
   `component.rs:5484` (t3 lower, in class, relax),
   `component.rs:5545` and `component.rs:5611` (the two `t6_real_monitor_*`
   tests'
   `elapsed >= Duration::from_millis(20) * 3` = 60 ms nominal over three
   20 ms periods, zero margin, in class, relax),
   `consumer.rs:6147` (`elapsed >= Duration::from_secs(2)` at the 2 s
   production deadline, zero margin at a tokio deadline boundary, in class,
   relax), plus every upper bound and poll-with-deadline loop (keep, with
   margin shown). Non-assertion durations (configured timeouts, `timeout()`
   wrappers, `lint-test-sleep`-marked pacing sleeps, production `Instant`
   bookkeeping) are listed as
   out-of-class with a one-line reason.
3. **Audit.** Enumerate every wall-clock duration bound in `camel-jms` test
   code (`component.rs` tests, `consumer.rs` tests, `health.rs` tests,
   `bridge_client_test.rs`, and `tests/*.rs`) asserting `elapsed` /
   `Instant` margins, and apply the class rule to each. Fix only the
   in-class bounds; record the rest in the park report with the margin.
4. **Load proof.** Run the `camel-jms` suite repeatedly at high parallelism
   (the workspace `--lib` shape) and record runs, in two batches: without
   deliberate load (the discriminating proof — the flake reproduces there
   and is masked under CPU load) and with a load generator (regression
   guard); state the bounds' slack against the deepest observed undershoot
   (3.753 ms).

## Affected crates

- `camel-jms` (crates/components/camel-jms): test code only (`src/component.rs`
  test module, other test files if the audit flags them). No production code,
  no manifest, no defaults.

## Architecture boundaries

Components layer only (JMS bridge liveness monitor, ADR-0086). Data/control
plane untouched: this is a test oracle change, not a pipeline change. The
runtime semantics being asserted (probe timeout fires at the configured
deadline, replacement installs, late reply cannot overwrite) are exactly the
ADR-0086 contract and the `openspec/specs/jms/spec.md` scenario "T3
configured deadline" (delay > timeout ⇒ failure; within ⇒ reset) — asserted
unchanged. That scenario asserts failure classification only and encodes no
wall-clock lower bound, which is the direct evidence that `skip_specs: true`
is legitimate: no requirement text or meaning changes, and the test oracle
was (and remains) stricter than the spec.

## Behavioural probe (recorded here once)

- Observation (mission 654, `cargo test --workspace --lib`):
  `the probe must wait the configured deadline: 49.29969ms` at a 50 ms
  configured deadline → wall-clock lower bound sits inside the timer floor.
- Observation (mission 695, before-fix baseline, `evidence/before-fix.md`):
  REPRODUCED at **46.246955 ms** without deliberate load (1 failure in 6 idle
  runs; deepest undershoot 3.753 ms; loadavg 5.81 on 12 cores — peer
  activity present), while 50/50 targeted runs and 2/2
  suite runs under 12 CPU hogs stayed green — CPU load MASKS the flake
  (late timer wake plus replacement install push `elapsed` back over the
  bound). The run without deliberate load, not the loaded one, is the
  discriminating condition.
- Mechanism: `elapsed` is sampled after `gate.entered.notified()` and spans
  the deadline remainder minus timer wake lag plus the replacement install
  (and the post-gate observation point). Tokio timer granularity is ≈ 1 ms;
  the measured undershoot class is ~0.7–1 ms typical, **3.753 ms deepest
  observed**. A 10 ms slack is 2.7× the deepest observed undershoot.

## Alternatives considered

- **`tokio::time::pause` (virtual time):** rejected — the test drives real
  subprocesses (`stub_bridge_process`), a real scripted TCP server
  (`spawn_scripted_health`) and real gate notifications; paused time does not
  advance for external I/O completions, so the flow cannot run.
- **Event-driven lower assertion (replace wall clock entirely):** partially
  in place already (`gate.entered.notified()` proves the request entered);
  no observable event marks "deadline elapsed" other than the ack itself, and
  the ack arriving IS the timeout. Keeping a coarse lower bound is the
  cheapest guard against "probe returns immediately".
- **Delete the lower bound:** rejected — turns the test into a weaker oracle
  (order forbids).
- **Raise the configured deadline (e.g. 50 → 200 ms):** rejected — changes
  the configuration the test exercises and slows the suite; the defect is the
  assertion's margin, not the deadline.
- **Add a sleep/retry to "make it pass":** rejected — `lint-test-sleep` bans
  it and it masks rather than fixes.

## Phases

Single-phase change: one coherent test-only slice. No `## Phase N` headings.
