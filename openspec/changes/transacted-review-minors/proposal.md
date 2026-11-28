# Proposal: transacted-review-minors

## Why

The holistic review of the sql-transacted-executor slice (mission 626, bd
`rc-ggo3d`) approved the feature with three non-blocking findings, tracked as
bd `rc-ncnix` (p3, discovered-from `rc-ggo3d`). All three are internal tidying
in the transacted area:

1. Two near-identical session/manager test-double pairs sit in different
   camel-core suites: `BlockSessionDouble`/`BlockManagerDouble`
   (`lifecycle/adapters/route_controller_tests.rs`) and
   `PinSession`/`PinManager` (`lifecycle/application/commands_tests.rs`). Both
   managers do the same thing (name "pg", 5 s deadline, hand out one fixed
   session Arc); the sessions differ only in whether the rollback-only flag is
   a live `AtomicBool` or a fixed `false`.
2. `SqlTxSession::begin_locked` (`camel-sql/src/session.rs`) passes
   `&mut ***slot` to `run_statement`. The third deref is one reference layer
   plus guard plus box, but the expression reads as an accidental extra star.
3. The joined-batch branch of `run_joined_statement`
   (`camel-sql/src/producer.rs`) lends the session before the batch body is
   validated, so a caught malformed batch body marks the session
   `rollback_only` and — if the route catches the error — dooms the whole
   block (`AbortedByHandledError`); a caught malformed single body fails
   before the lend and leaves the block free to commit. Mission 626 accepted
   this as fail-closed under the blessed blanket `LendGuard`.

## What Changes

- **Doubles.** Add `FakeTransactionSession` and `FixedSessionManager` to
  `crate::test_support` beside the existing `FakeTransactionManager`, and
  replace both pairs with them. Every call site keeps its exact behaviour:
  same datasource, same Active state, same commit/rollback outcomes, same
  session identity, same 5 s acquire deadline.
- **Legibility.** Bind the borrowed `dyn TxIo` to a typed local in
  `begin_locked` and pass the local. No change to `run_statement`, the phase
  machine, or any timing.
- **Asymmetry.** Document finding 3 at the joined-batch site in one sentence,
  stating the real difference (a caught malformed batch body dooms the block;
  a caught malformed single body does not). No reorder: the validation lives
  inside `execute_batch_borrowed`, and moving it ahead of the lend would flip
  which typed error the exchange surfaces and turn a rollback-doomed block
  into one that can commit — a behaviour change this mission forbids.

Explicitly excluded: no production behaviour change, no public API change, no
new dependency, no spec delta (`skip_specs: true`), no new tests (the existing
tests already assert each double's observable contract: session identity,
datasource, and stable block scope). Out of scope by instruction: the redis
component, `scripts/xtask/**`, and `crates/camel-test/tests/dev_watch*`.

## Acceptance criteria

- The four named doubles are gone; no other test double is moved or changed
  (`StubTxSession`, `FakeSession`, `LeaseSession` keep their distinct
  scripts).
- `cargo test -p camel-core --lib` green; the two tests that used the old
  doubles still assert pointer identity, datasource "pg", and a stable baked
  scope across runs.
- `cargo test -p camel-component-sql` green; `session.rs` contains no
  `&mut ***slot`.
- `producer.rs` diff touches comments only (finding 3 documented, not
  changed).
- The full mission gate table exits 0, except gates explicitly deferred to
  CI.

## Risk budget

The only source surface is test code in camel-core plus one local binding and
one comment in camel-sql. Acceptable: the shared doubles are now reachable
from every camel-core test module (`pub(crate)`, `#[cfg(test)]`). Out of
bounds: changing `FakeTransactionManager`'s deliberate panic-on-open, changing
any production admission order, or adding a spec requirement for tidying.
