# error-taxonomy Specification

## Purpose
The error type taxonomy. It provides a source-preserving endpoint-creation
failure variant, `EndpointCreationFailedWithSource`, that pairs the
user-facing diagnostic with an opaque handle to the typed cause.
## Requirements
### Requirement: source-preserving endpoint-creation failure variant

The error taxonomy SHALL provide a source-preserving form of the
endpoint-creation failure: `EndpointCreationFailedWithSource(detail,
source)`, where `detail` is the user-facing diagnostic text and `source`
is an opaque owned handle (`OpaqueErrorSource`) carrying the typed cause.
The variant SHALL render exactly like the plain `EndpointCreationFailed`
(top-level Display `Endpoint creation failed: {detail}` remains
unchanged; chain-aware diagnostics that walk `source()` additionally gain
the marker's explicitly non-canonical source text — an intended,
documented addition, not drift), `variant_name()` SHALL
alias it to `EndpointCreationFailed` (doTry catch-by-variant
compatibility, same aliasing pattern as `ProcessorErrorWithSource`), and
`classify()` SHALL report `endpoint`. Producers that need downstream typed
classification of an endpoint-creation failure SHALL use this variant and
put their typed marker in the source chain instead of encoding meaning in
message text.

The source handle SHALL be opaque: `Error::source()` SHALL expose only the
pointee (the producer's marker as `&dyn Error`), the inner owned handle
SHALL be inaccessible outside camel-api, and the handle SHALL NOT be
publicly cloneable — so a marker carried by one error cannot be extracted
and replayed into a fabricated error by external code. Cloning the
top-level error SHALL preserve the marker (the clone carries another
handle to the same pointee).

#### Scenario: aliases match the plain variant

- **GIVEN** an `EndpointCreationFailedWithSource` with detail `d` and any
  source
- **WHEN** Display, `variant_name()`, and `classify()` are evaluated
- **THEN** rendering equals `Endpoint creation failed: d`,
  `variant_name()` reports `EndpointCreationFailed`, and `classify()`
  reports `endpoint`

#### Scenario: doTry catch-by-variant still catches

- **GIVEN** a doTry catch handler selecting the `EndpointCreationFailed`
  variant name
- **WHEN** an `EndpointCreationFailedWithSource` flows into the handler
- **THEN** the handler matches, because `variant_name()` aliases to
  `EndpointCreationFailed`

#### Scenario: source chain remains inspectable without extraction

- **GIVEN** an `EndpointCreationFailedWithSource` whose source is a typed
  marker error
- **WHEN** `source()` is walked and the marker probed by downcast
- **THEN** the marker is reachable as the pointee (no `Arc` wrapper hop on
  this variant), so ownership of the typed cause stays with the producing
  component; external code cannot clone the handle or name the marker

#### Scenario: cloning the error preserves provenance

- **GIVEN** a source-preserving endpoint-creation failure carrying a typed
  marker
- **WHEN** the error is cloned
- **THEN** the clone still carries the marker, so classification of the
  clone is identical to the original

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

