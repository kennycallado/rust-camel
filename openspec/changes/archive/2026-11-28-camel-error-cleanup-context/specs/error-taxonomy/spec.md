## ADDED Requirements

### Requirement: cleanup-context carry on the error taxonomy

The error taxonomy SHALL provide a typed cleanup-context carry,
`CamelError::WithCleanup { primary, cleanup, outcome }`, where `primary` is the
boxed primary failure kept as the error's `#[source]`, `cleanup` is the typed
finalization uncertainty (`TransactionError::RollbackUncertain` or
`CommitUncertain`; no new `TransactionError` variant is introduced), and
`outcome` is the resulting `TransactionOutcome`. The variant SHALL render as
`"{primary} (cleanup: {cleanup})"` and SHALL NOT change `PipelineOutcome` or the
ADR-0024 §3.5 reply-channel adapter.

The taxonomy SHALL provide `with_cleanup(self, cleanup, outcome)` to build the
carry, `primary(&self) -> &CamelError` returning the innermost
non-`WithCleanup` error (`self` for every bare variant), and
`cleanup(&self) -> Option<(&TransactionError, TransactionOutcome)>` returning
`Some` for the carry's own cleanup pair. A nested carry SHALL NOT hide the
outer classification: `primary()` skips every wrapper, and the inner carry
remains reachable through the source chain.

`classify()` and `variant_name()` SHALL delegate to `primary()`, and every
primary-sensitive consumer — structural `on_exceptions`/error-handler matching,
HTTP, gRPC and WebSocket status projections, HTTP status-header projection,
`${exception.*}` business reads, circuit-breaker business classification, and
metric/trace labels — SHALL observe the same primary, so a wrapped `Timeout` is
still handled and projected as a `Timeout`. The `on_exceptions` kind vocabulary
is unchanged: `WithCleanup` is a transparent wrapper, not a matchable handler
kind.

The manual `Clone` SHALL clone `WithCleanup` field by field (`primary`,
`cleanup`, `outcome`); it SHALL NOT delegate to the primary, because dropping
the cleanup context on a clone path (redelivery, dead-letter) would silently
lose the uncertainty.

#### Scenario: a carry exposes the primary and the cleanup context

- **GIVEN** a `CamelError::Transaction(TransactionError::Timeout { .. })`
  primary and a `TransactionError::RollbackUncertain` cleanup uncertainty
- **WHEN** the primary is wrapped with `with_cleanup(cleanup,
  TransactionOutcome::Detached)`
- **THEN** `primary()` resolves to the Timeout error, `cleanup()` reports
  `Some((&RollbackUncertain, Detached))`, and Display shows both the primary and
  the cleanup message

#### Scenario: classification delegates to the primary

- **GIVEN** a cleanup carry whose primary is a `Timeout` transaction error
- **WHEN** `classify()` and `variant_name()` are evaluated on the carry
- **THEN** they equal the bare primary's results (`transaction` and
  `Transaction`), so the carry is still routed as a transaction timeout

#### Scenario: matching and projections observe the primary

- **GIVEN** a cleanup carry whose primary is `Unauthenticated` (a distinctive
  projection: 401 / `UNAUTHENTICATED`, not the 500 fallback)
- **WHEN** the structural `on_exceptions` matcher, an error-handler policy
  predicate, or a transport status projection evaluates the carry
- **THEN** each observes the primary and behaves exactly as for the bare
  primary error; no 500 fallback is selected

#### Scenario: nested carries classify through to the innermost primary

- **GIVEN** a carry whose primary is itself a carry over a
  `ProcessorError`
- **WHEN** `primary()`, `classify()` and `variant_name()` are evaluated
- **THEN** `primary()` yields the bare `ProcessorError`, the classification
  equals the bare error's, and `cleanup()` reports the outer carry's pair while
  the inner carry remains reachable through the source chain

#### Scenario: cloning preserves the cleanup context

- **GIVEN** a cleanup carry built with `with_cleanup`
- **WHEN** the carry is cloned
- **THEN** the clone's `primary()` and `cleanup()` are equal to the original's;
  the cleanup context is not dropped

#### Scenario: the cleanup error is never lost

- **GIVEN** a cleanup error attached to a primary failure with `with_cleanup`
- **WHEN** the carry is displayed, inspected, cloned, or matched by any
  consumer
- **THEN** the cleanup error remains observable through `cleanup()` and the
  Display rendering, and a nested carry's inner context remains reachable
  through the source chain; no clone path and no classification/matching path
  may silently discard a cleanup error
