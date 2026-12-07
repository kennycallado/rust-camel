# Proposal: jms-deadline-assertions

## Why

`crates/components/camel-jms/src/component.rs:5483` (assert opening; the
`>= 50 ms` bound expression is at 5484)
(`t3_monitor_times_out_after_configured_timeout`) asserts the probe's elapsed
time against a wall-clock lower bound of exactly the configured deadline
(50 ms). The observed values were **49.29969 ms** (mission 654, `cargo test
--workspace --lib`) and **46.246955 ms** (mission 695 before-fix baseline,
quiet machine, deepest undershoot 3.753 ms) — tokio timer granularity /
wake-lag artifacts, not behavioural failures. The failure reproduces on a
QUIET machine and is masked under heavy CPU load. The test passes in
isolation most of the time; it failed once in `cargo test --workspace --lib`
(mission 654, bd `rc-tlhv3`). A wall-clock assertion whose margin is inside
the timer floor is flake.

## What Changes

- Relax ONLY the lower bound of that assertion to a value below any plausible
  timer-granularity observation (~40 ms), with a comment stating the measured
  floor (46.246955 ms deepest observed at a 50 ms deadline, mission 695
  without deliberate load; 49.29969 ms, mission 654) and why (tokio timer
  resolution ≈ 1 ms plus wake lag).
- Keep the upper bound (`< 1 s`), the outcome/attempts/state assertions, and
  the late-reply-does-not-overwrite assertions unchanged.
- Audit the whole `camel-jms` crate for the same class of wall-clock
  duration bounds in tests; fix only bounds that can fail for the same
  reason, record keep/relax/replace decisions for the rest.

Explicitly excluded: production code, pool/config defaults, any non-test
assertion, other crates, sleeps to mask timing, deleting or weakening the
contract ("the probe waits the configured deadline", "no hardcoded 3 s
deadline").

## Acceptance criteria

- The 50 ms lower bound is replaced by a floor-safe bound (nominal − 10 ms
  slack) whose comment cites the measured floor (46.246955 ms deepest
  observed, mission 695 without deliberate load; 49.29969 ms, mission 654)
  and the timer-granularity rationale; the contract ("the probe waits the configured
  deadline", not zero, not a hardcoded 3 s) is still enforced within that
  10 ms timer-floor tolerance — the assertion fails any early return more
  than 10 ms early and is not a no-op.
- Upper bound, outcome, attempts, state, and late-reply assertions unchanged.
- A crate-wide audit table of wall-clock bounds exists (file:line, bound,
  margin to the earliest plausible measurement, decision keep/relax/replace
  + reason) under the design's numeric class rule; every kept bound shows a
  margin ≥ 5 ms.
- `camel-jms` suite passes repeatedly at high parallelism; before/after
  evidence recorded (reproduction attempted).
- Gates: `cargo test -p camel-component-jms` (AGENTS.md lane; the order's
  `-p camel-jms` is a package-ID typo — the package is `camel-component-jms`),
  repeated high-parallelism runs,
  `cargo fmt --check --all`, `cargo clippy -p camel-component-jms --all-targets -- -D warnings`,
  `bash scripts/gates-local.sh` (transient unit, polled in-turn),
  `openspec validate jms-deadline-assertions --type change --json`.

## Risk budget

Test-only diff inside one crate. Acceptable risk: a marginally looser lower
bound on one assertion. Out of bounds: any production change, any deleted or
busy-wait assertion, any change to other crates (`camel-api`/`camel-core`/
`camel-dsl`/`camel-processor` are owned by another mission), any spec
requirement change. `skip_specs: true` — no requirement states a timing
guarantee that changes; the configured deadline and its runtime semantics
(ADR-0086) are untouched.
