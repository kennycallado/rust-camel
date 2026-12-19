# Proposal: jms-durable-gate-flake

## Why

`consumer::tests::durable_gate_evidence_not_inherited`
(`crates/components/camel-jms/src/consumer.rs:3455`, bd **rc-tlcah**, p2 bug)
flaked once under parallel suite load (mission 695 gate run): the replacement
launch returned `StartBridgeError::Other("... health check timeout after
2000ms")` where the test requires `StartBridgeError::Permanent` with the
durable park text. The test passes in isolation and on retry.

The test's fixed `2_000` ms start budget is a test-side choice. In production
the same value is the operator-tunable `bridge_start_timeout_ms` (serde
default `30_000`). Under load, the stub bridge's fork/exec plus scheduler
delay can push the ready line past 2 s, the readiness wait times out, and the
error classifier — correctly — maps that transient timeout to `Other`,
masking the gate classification the test wants to observe. The 2 s budget
conflates "stub must be scheduled" with "gate must classify".

## What Changes

- Raise **12 test-side budget sites** in `camel-component-jms` to the
  production default `30_000` ms: eleven `2_000` ms budgets (stub readiness
  budget and the phase-2 health window of the same tests) plus the `300` ms
  readiness budget at `component.rs:4223`
  (`successful_restart_losing_shutdown_race_disposes_process`, which asserts
  the stub reaches the ready line). The value is justified by the production
  serde default of `bridge_start_timeout_ms` (`30_000`), not by sibling
  literals.
- Affected files: `src/consumer.rs` (2 gate-window tests), `src/component.rs`
  (gate-window test, pid-accessor test, shared stub helper, restart-race
  test), `src/bridge_client_test.rs` (shared `ready_stub_process` helper).
- No production code changes. No assertion changes: the
  Permanent-vs-Other classification and the park text stay fully asserted.
- `skip_specs: true` — test-only determinism fix, no behaviour change.

## Acceptance criteria

- The reproducible stress check from `design.md` passes: 12 fail-fast
  iterations of both consumer gate tests and all three component startup
  siblings (fully qualified `--exact` selection, verified by `--list`)
  under 8 CPU spinners pinned to the same bounded CPU set
  (`taskset -c 0-5`), stopping at the first failure.
- Full `cargo test -p camel-component-jms` lane stays green.
- `cargo clippy -p camel-component-jms --all-targets -- -D warnings` clean;
  `cargo fmt --check --all` clean; `cargo xtask lint-unwrap` clean;
  `lint-test-sleep` / `lint-unbounded-wait` unaffected (no sleeps, all waits
  stay bounded).
- Zero production (non-test) lines changed.

## Risk budget

- In bounds: budget literals in `#[cfg(test)]` code and `#[cfg(test)]`
  modules only.
- Out of bounds: any production edit, any assertion edit, weakening the
  Permanent classification, or slowing deliberate timeout-path tests (the
  `bridge_start_timeout_ms: 100` tests remain untouched).

Bd: rc-tlcah
