# Proposal: shared-fenced-double

## Why

ADR-0105 M1/M2 added a fenced reservation contract, and three test doubles now
implement it separately and near-verbatim:

- `crates/camel-api/src/idempotent.rs:260` — `StubRepo` (token rules, expiry ignored)
- `crates/camel-processor/src/idempotent_consumer_tests.rs:28` — `MockRepo` (token + expiry rules, plus failure injections)
- `crates/components/camel-mail/src/consumer/tests.rs:147` — `TestRepo`, package `camel-component-mail` (token rules, expiry ignored)

Each re-implements claim/take_over/commit/release/contains over its own map.
Three copies of race-sensitive logic is how a double drifts from the contract
it is supposed to model — the doubles are the last line of defense for the
fenced semantics normative in `openspec/specs/idempotent/spec.md`.

## What Changes

- Home: **`camel-api` under a new dev-only `test-support` feature** (the
  ticket's `camel-component-api` suggestion fails ADR-0055 — see design.md).
  One shared double, `FencedMapRepository`: the full fenced state machine
  (claim on Absent/expired, `HeldBy` for a live foreign claim, `Committed`
  visible only through `contains`, fenced take_over/commit/release, injected
  clock, forced per-key expiry, no sleeps).
- The M1 conformance runner (`run_idempotent_reservation_conformance`,
  `ExpireClaim`, the 15 cases) moves verbatim from
  `camel-core::idempotent::conformance` into `camel-api::test_support`, so
  the drift guard is an in-crate import, not a copy. camel-core's memory/redb
  lane tests and camel-test's Redis conformance keep running the same suite
  through the new import path.
- The three sites migrate to it. Each keeps only its own extra assertions or
  failure injections (`MockRepo`'s gates/op-logs, `TestRepo`'s fail arms and
  add log); the shared state machine moves into the double, not into a copy.
- No behaviour change: every test that passes today passes after, with the
  same assertions.

Excluded: the production `IdempotentRepository` trait, its impls
(memory/redb/Redis files), the processor lifecycle, any ADR or CI file.

## Acceptance criteria

- `FencedMapRepository` passes all 15 M1 conformance cases (drift-guard test
  in camel-api, in-crate import of the suite).
- All three sites compile against the shared double; no assertion deleted or
  weakened (plan review + per-task review enforce).
- `test-support` stays off by default; enabled only via dev-dependency
  feature activation on existing production edges (ADR-0055 non-cyclic
  pattern); no production dependency grows; `lint-publish-cycles` green.
- Gates green: `cargo test -p camel-api`, `-p camel-processor`,
  `-p camel-component-mail`, `camel-core --lib --features test-support`,
  `cargo test --workspace --lib`, clippy on touched crates,
  `bash scripts/gates-local.sh`.

## Risk budget

Acceptable: mechanical migration churn in the 3239-line processor test file;
a two-line import swap in camel-test's redis conformance test.
Not acceptable: an assertion moved or deleted, a production dependency added,
a home that creates a cycle, a "shared" double re-subclassed into three
variants.

Bd: rc-wb4ua
