# Design: jms-durable-gate-flake

## Approach

Test-only determinism fix: raise the stub-readiness budgets of the affected
camel-jms tests to the production default value (`30_000` ms — the serde
default of `bridge_start_timeout_ms`), so the Permanent-vs-Other
classification the tests observe is decided by the capability gates, not by
scheduling speed. Audit first; no production bug found, so no production
code changes and `skip_specs: true`.

## Audit

### Observed failure (rc-tlcah)

`durable_gate_evidence_not_inherited` (consumer.rs:3455, `#[cfg(unix)]
#[tokio::test]`): cycle 1 launches a stub via the real launch path with a
`2_000` ms budget and expects success; the replacement launch (capabilities
flipped to `[]`) must fail `StartBridgeError::Permanent` with the durable
park text. Under parallel suite load it failed with
`StartBridgeError::Other("...health check timeout after 2000ms")`
(process.rs:739) and panicked at consumer.rs:3504 ("the replacement durable
gate must classify permanently").

### Launch-path anatomy

`JmsBridgePool::start_bridge_process_with_config` (component.rs:1711):

1. **Phase 1** — `BridgeProcess::start(process_config)`: spawn the stub,
   then ONE post-spawn ready-read deadline: `read_ready_within`
   (process.rs:721, called at process.rs:991-997) wraps the whole read loop
   in a single `tokio::time::timeout` bounded by
   `config.start_timeout_ms` — never reset per line or per chunk. On
   timeout: `BridgeError::Timeout` → `classify_start_error`
   (component.rs:121) maps `PermanentFailure → Permanent`, **everything
   else → `Other`**.
2. **Phase 2** — bounded by the second `start_timeout_ms` argument via one
   `tokio::time::timeout` (component.rs:1734). The gate fixtures pass a
   preconnected scripted channel (`startup_channel_override`), so phase 2
   in these tests exercises the Health RPC only — no connect step.
3. **Gates** — TLS / SELECTOR / DURABLE evaluate only AFTER phase 2 produced
   health evidence; gate failures map to `StartBridgeError::Permanent`.

Production passes ONE operator-tunable value to both budgets:
`bridge_start_timeout_ms` (config.rs serde default `30_000`, validated
`> 0`), flowing through component.rs:1660/1673.

### The exact race

Phase 1's single ready-read deadline is the one the observed error names
(process.rs:739 fires from `read_ready_within`). Under parallel suite load,
the `/bin/sh` fork/exec plus scheduler delay before the stub's `printf`
ready line can exceed the fixed 2 s wall clock → `BridgeError::Timeout` →
`Other`, and the gate never evaluates. The same fixed budget bounds phase
2's Health RPC window. Either cycle of the test can hit this; the audit
makes no claim about which cycle is more exposed. Successful launches do
not wait out the budget — the ready line arrives in milliseconds — so
raising the budget costs wall-clock time only in already-broken scenarios
(broken fixtures take longer to fail, they never wait in passing runs).

### Budget classification

- **Production contract**: `bridge_start_timeout_ms` — operator-tunable,
  serde default `30_000`. The 2 s in tests is purely the test's choice; it
  mirrors production's single-value pattern but at an aggressive magnitude.
  The fix value `30_000` is justified by that production default, not by
  sibling literals.
- **Test budget**: the stub announces readiness as soon as the OS schedules
  it; the budget's only role is load tolerance.
- **No production bug**: `read_ready_within` has a single enclosing deadline
  (no per-chunk reset); transient-vs-permanent classification is correct
  production behaviour (a late ready line must classify `Other` — degrade
  and retry; only a permanent rejection parks).

### Sibling inventory (all stub-launch budget sites in camel-jms)

Raise to `30_000` (12 edits — readiness-requiring launches):

| Site | Test/helper | Budget now |
|---|---|---|
| consumer.rs:3465/3479/3494 | `durable_gate_evidence_not_inherited` (config + 2 launch args) | 2_000 |
| consumer.rs:2884/2893 | `startup_parks_when_selector_configured_and_capability_missing` (config + launch arg) | 2_000 |
| component.rs:6248/6262/6289 | `replacement_bridge_startup_parks_without_inherited_evidence` (config + 2 launch args) | 2_000 |
| component.rs:4734 | `bridge_pid_accessor_returns_live_child_pid` (config) | 2_000 |
| component.rs:4980 | `stub_bridge_process_on_port` helper (covers `stub_bridge_process` + ~10 caller tests) | 2_000 |
| component.rs:4223 | `successful_restart_losing_shutdown_race_disposes_process` (config; asserts `.expect("stub must reach the ready line")` — readiness required) | 300 |
| bridge_client_test.rs:1424 | `ready_stub_process` slot-fixture helper (config) | 2_000 |

Explicit exclusions (intentional short budgets — must stay untouched):

- component.rs:4343/4353 — `start_bridge_error_maps_permanent`: 300 ms by
  design ("A short budget: a delayed cleanup would blow it and erase the
  signal"); the stub emits a permanent-failure line immediately and the
  short budget is the erasure guard.
- component.rs:4500 — `start_bridge_process_exports_health_probe_mode`:
  200 ms; stub ready with an unreachable port. `is_err()` is the only
  assertion on the launch result; the test separately verifies the exported
  probe mode and child cleanup (component.rs:4514-4526).
- component.rs:4577 — `pool_knobs_reach_initial_and_replacement_spawn_env`:
  `bridge_start_timeout_ms: 300`; same negative-connect shape.
- Deliberately short `bridge_start_timeout_ms: 100` settings
  (component.rs:2682, 2728, 2997, 3421, 3635; consumer.rs:1779) — kept
  untouched; these are timeout-path or fast-fail tests whose short budget
  is part of the scenario.
- component.rs:1660/1673 — production launch path (operator value).

`crates/components/camel-jms/tests/` has no `BridgeProcessConfig` usage.
No camel-jms test asserts the "health check timeout" text or depends on a
2 s timeout firing, so no passing test gets slower.

### rc-tlhv3 precedent

`jms-deadline-assertions` (2026-12-07) supports changing timing tolerance
without dropping outcome checks: it relaxed load-sensitive wall-clock lower
bounds while keeping upper bounds and outcome assertions. Same philosophy
here: we widen a test-chosen readiness budget; the outcome invariants —
Permanent-vs-Other classification and the durable park text — stay fully
asserted. A wider budget cannot turn a gate rejection into a pass (gates
run after health, are timing-independent) and cannot mask a gate regression
(the test still panics on `Ok` or on a missing `Permanent` arm). A late
ready line still classifies `Other`; a healthy replacement without the
capability still classifies `Permanent` and must still match the park text.

## Affected crates

- `camel-component-jms`: 12 numeric literals in `#[cfg(test)]` code,
  3 files. No signatures, no assertions, no sleeps, no retries.

## Architecture boundaries

Test code inside one component crate. Data/control plane, Services
(`camel-bridge`), and DSL are untouched.

## Alternatives considered

- **Explicit readiness barrier** (gate the ready line on a barrier so the
  budget starts when the stub is ready): rejected — the real launch path is
  the code under test; the budget is the natural tolerance knob, and a
  barrier would add fixture machinery for no invariant gain.
- **Retries around the launch**: rejected — masks real flakes instead of
  removing the load sensitivity.
- **Raise only the flaky test**: rejected — mission and audit require the
  consistent pattern fix across all exposed siblings.

## Evidence plan (reproducible stress check)

Machine: `nproc` workers available; the check pins its own load:

```bash
cd /home/shared/rust-camel-worktrees/jms-durable-gate-flake
export CARGO_TARGET_DIR=/home/shared/tmp/jms-durable-gate-flake/target TMPDIR=/home/shared/tmp
CPUSET="0-5"   # bounded set: tests AND spinners share it; cores 6-11 stay idle
# Selection preflight (BEFORE spinners): --list --exact with the same five
# fully qualified names must list exactly those 5 tests; abort otherwise.
SELECTED=$(taskset -c $CPUSET cargo test -p camel-component-jms --lib -- --list --exact \
    consumer::tests::durable_gate_evidence_not_inherited \
    consumer::tests::startup_parks_when_selector_configured_and_capability_missing \
    component::tests::replacement_bridge_startup_parks_without_inherited_evidence \
    component::tests::successful_restart_losing_shutdown_race_disposes_process \
    component::tests::bridge_pid_accessor_returns_live_child_pid) \
  || { echo "test listing failed"; exit 1; }
COUNT=$(printf '%s\n' "$SELECTED" | grep -c ': test$')
[ "$COUNT" -eq 5 ] || { echo "selection mismatch: expected 5, listed $COUNT"; exit 1; }
# 8 CPU spinners as artificial parallel load, pinned to the same set
for i in $(seq 1 8); do taskset -c $CPUSET bash -c 'while :; do :; done' & done
SPINNERS=$(jobs -p)
# Fail-fast repetition: 12 iterations under load; stop on the first failure.
for i in $(seq 1 12); do
  taskset -c $CPUSET cargo test -p camel-component-jms --lib -- --exact \
      consumer::tests::durable_gate_evidence_not_inherited \
      consumer::tests::startup_parks_when_selector_configured_and_capability_missing \
      component::tests::replacement_bridge_startup_parks_without_inherited_evidence \
      component::tests::successful_restart_losing_shutdown_race_disposes_process \
      component::tests::bridge_pid_accessor_returns_live_child_pid \
  || { kill $SPINNERS 2>/dev/null; echo "FAILED at iteration $i"; exit 1; }
done
kill $SPINNERS 2>/dev/null
```

Every iteration green = pass. Then the full
`cargo test -p camel-component-jms` lane once (note any test needing a
native JMS bridge binary — report, do not skip silently). Commands and
results recorded in the park report.

Bd: rc-tlcah
