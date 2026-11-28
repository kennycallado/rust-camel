## MODIFIED Requirements

### Requirement: Load-time validation is fail-closed and typed

The system SHALL reject at load, with a typed error asserting its variant,
the offender (route, step), and the datasource: StreamList production inside a
block (unconditional); parallel split, multicast, wiretap, async handoff, and
seda escape each reaching a joined sql step inside a block (each a distinct
case); a sql step on a datasource other than the block's; a sql step without a
named datasource inside a block; a nested `transacted` block; an unknown
datasource with no registered TransactionManager; an unknown block key; and a
`transactionMode=Managed` sql step outside any `transacted` block
(`ManagedOutsideBlock`, carrying the redacted endpoint URI and pointing at the
enclosing `transacted { datasource }` block as the fix).
StreamList production inside a block is rejected unconditionally, separate
from the reachability-based cases. Every structural rejection SHALL have a
named test with concrete input asserting the exact error variant and, where
applicable, the route, offender, and datasource; parser-level rejections
(unknown block key) assert only the offending key.

This rejection set SHALL hold on EVERY entry point that admits a
`transacted` block — the declarative compile, the canonical lowering, and
the internal registration seam for an already-lowered `RouteDefinition`
alike — through ONE shared structural walk over the lowered step tree, for
every offence representable as a lowered `BuilderStep` at that entry
(unknown block keys remain parser-only; the canonical form cannot author a
dynamic-routing step); no
entry point may carry a second copy of the list over the lowered step tree,
and a structural rejection on the canonical path SHALL be produced whether
or not a TransactionManager is registered for the block datasource — neither
replaced by the `ManagerMissing` backstop nor skipped when the manager gate
would pass. A dynamic-routing step (recipient list, routing slip, or
dynamic router) inside a block SHALL be rejected at load: its target is
chosen by an expression evaluated at exchange time, so membership in the
block cannot be proven statically (fail-closed default); the canonical form
cannot author such a step at all. The `ManagedOutsideBlock` rejection SHALL
hold on the same entries through the same walk — the declarative route
compile entry (beside the first-stage `transacted_validation` check), the
canonical route lowering entry, and the registration seam — and the
"all entries share one structural walk" source assertion covers the
`ManagedOutsideBlock` scan exactly as it covers the block walk. Division of
labor: block enclosure is decided by the one walk's traversal; join
membership is decided by the one shared predicate.

#### Scenario: parallel split reaching a joined sql step is rejected

- **GIVEN** a `transacted` block containing a parallel-mode split whose fragments contain a sql step on the block datasource
- **WHEN** the route is loaded
- **THEN** the load fails with the typed parallel-inside-block error naming the split and the datasource

#### Scenario: multicast reaching a joined sql step is rejected

- **GIVEN** a `transacted` block containing a multicast that reaches a sql step on the block datasource
- **WHEN** the route is loaded
- **THEN** the load fails with the typed error naming the multicast step and the datasource

#### Scenario: wiretap reaching a joined sql step is rejected

- **GIVEN** a `transacted` block containing a wiretap that reaches a sql step on the block datasource
- **WHEN** the route is loaded
- **THEN** the load fails with the typed error naming the wiretap step and the datasource

#### Scenario: async handoff reaching a joined sql step is rejected

- **GIVEN** a `transacted` block containing an async handoff that reaches a joined sql step
- **WHEN** the route is loaded
- **THEN** the load fails with the typed error naming the escape and the datasource

#### Scenario: seda escape reaching a joined sql step is rejected

- **GIVEN** a `transacted` block containing a seda endpoint handoff that reaches a joined sql step
- **WHEN** the route is loaded
- **THEN** the load fails with the typed error naming the seda step and the datasource

#### Scenario: StreamList inside a block is rejected unconditionally

- **GIVEN** a sql step producing StreamList anywhere inside a `transacted` block
- **WHEN** the route is loaded
- **THEN** the load fails with the typed error naming the step, regardless of whether a later step consumes the stream

#### Scenario: foreign datasource inside a block is rejected

- **GIVEN** a `transacted { datasource: pg }` block containing a sql step on datasource `audit`
- **WHEN** the route is loaded
- **THEN** the load fails with the typed foreign-datasource error naming both datasources (no 2PC)

#### Scenario: unnamed datasource inside a block is rejected

- **GIVEN** a `transacted` block containing a sql step configured only by inline `db_url`
- **WHEN** the route is loaded
- **THEN** the load fails with the typed unnamed-datasource error naming the step

#### Scenario: nested transacted block is rejected

- **GIVEN** a `transacted` block containing another `transacted` block
- **WHEN** the route is loaded
- **THEN** the load fails with the typed nested-block error naming the inner block

#### Scenario: transacted block on an unregistered datasource fails at load

- **GIVEN** a `transacted` block naming a datasource with no registered TransactionManager
- **WHEN** the route is loaded
- **THEN** the load fails with the typed manager-missing error naming the datasource

#### Scenario: canonical lowering rejects a parallel split despite a registered manager

- **GIVEN** a canonical `CanonicalStepSpec::Transacted` block containing a parallel split whose fragments reach a joined sql step, with a TransactionManager registered for the block datasource
- **WHEN** the canonical lowering runs
- **THEN** the lowering fails at load with the typed parallel-inside-block error (never `ManagerMissing`)

#### Scenario: all entries share one structural walk

- **GIVEN** the declarative compile entry, the canonical lowering entry, and the internal registration seam
- **WHEN** any entry loads a block containing the same structural offence
- **THEN** all fail with the same typed error variant produced by the one walk module (source-level assertion that all entries call it)

#### Scenario: dynamic-routing step inside a block is rejected at load

- **GIVEN** a `transacted` block containing a recipient list, routing slip, or dynamic router step
- **WHEN** the route is loaded through the declarative lowering entry (the canonical form cannot author such a step — it is rejected at parse as an unknown variant)
- **THEN** the load fails with the typed dynamic-target-unprovable error naming the step kind

#### Scenario: managed sql step outside a block is rejected at load

- **GIVEN** a route whose sql step carries `transactionMode=Managed` and no enclosing `transacted` block
- **WHEN** the route is loaded
- **THEN** the load fails with the typed `ManagedOutsideBlock` error carrying the redacted endpoint URI and pointing at the `transacted { datasource }` block as the fix (or `transactionMode=Auto`)

Slice 2 (`sqltrans-runtime`) owns the runtime join-side rejections of
requirement "Join semantics for sql steps on the block datasource"
(`RuntimeSqlInJoinedStep`, `TransactionControlSql`, `JoinSessionMissing`,
`JoinScopeMismatch`, `DialectUnprovable`, `UnsupportedJoinDialect`); this
slice owns every load-time structural rejection above.

### Requirement: Join semantics for sql steps on the block datasource

The system SHALL join every sql step on the block's datasource inside the
block configured with `transactionMode=Managed` into the same transaction —
join membership is the shared predicate (scheme `sql:`, the block datasource,
the exact case-sensitive token `Managed`, matching `TransactionMode::from_str`)
baked as the lexically scoped id, not task or
exchange membership — so `max_connections=1` does not self-deadlock (joined
steps reuse one connection). Throughout this capability, a "joined sql step"
— and an in-block "sql step on the block datasource" in a join-keyed
scenario — means a step matching that predicate, and the fixtures for
join-keyed scenarios carry `transactionMode=Managed` on their URIs. A
`transactionMode=Auto` step SHALL stay
autonomous everywhere: it runs its own pooled auto-commit connection and
SHALL NOT join, inside a block or outside; because the block session holds
its connection from the first joined step until finalization, an in-block
Auto step competes for the remaining pool connections (fixtures pinning
autonomy use `max_connections≥2`).
Concurrent exchanges SHALL hold separate transactions, and a sequential split
inside the block joins like any other in-block step. A `direct:` callee's sql
steps SHALL NOT inherit the session (scope is the block, not the call chain).
The
rejection variants are named — `RuntimeSqlInJoinedStep` (carrying the step),
`TransactionControlSql` (carrying the step and the offending statement),
`JoinSessionMissing` (datasource), and `JoinScopeMismatch` (datasource,
expected and found scope ids) — and each rejection has a named unit-tier
fixture asserting the exact variant and offender fields. A baked join whose
session is missing, or whose scope id is mismatched, at runtime SHALL fail
with the typed join error naming the datasource; it SHALL never auto-commit
and no write SHALL occur; the missing-session and mismatched-scope cases have
separate named fixtures, each asserting the exact variant, the datasource,
and zero writes. The discard guard is armed on connection checkout; admission
hygiene runs ONCE
before the first `BEGIN`: the session SHALL issue a hygiene ROLLBACK on
the borrowed connection — a no-op warning on a clean connection, a terminator
of any abandoned transaction — and if the hygiene is not acknowledged the
connection SHALL be detached without sending `BEGIN`;
a prior borrower's uncommitted writes are discarded (documented named
behavior), and a `max_connections=1` regression SHALL prove a block cannot
commit a prior borrower's write. A named fixture SHALL inject an observable
transport failure on the hygiene ROLLBACK before either deadline
(`transacted_hygiene_unacknowledged`) and assert exactly one
ROLLBACK attempt, no BEGIN, detachment, and the `RollbackUncertain` +
`Detached` outcome surfaced to the caller with the pool left usable. Hygiene
is bounded by the datasource acquire deadline; if that deadline expires
while hygiene is pending (fixture `transacted_hygiene_deadline_expiry` holds
the hygiene ROLLBACK pending and advances the virtual clock through the
acquire-first, block-first, and tie cases), the deadline error is primary —
`PoolExhausted` for acquire-first, `Timeout` for block-first and the tie —
and in all cases exactly one ROLLBACK attempt is made, BEGIN is never sent,
the connection is detached, and the pool stays usable.

#### Scenario: second step observes the first step's uncommitted write

- **GIVEN** a `transacted` block with an INSERT followed by a SELECT on the same datasource
- **WHEN** the SELECT runs before commit
- **THEN** it observes the uncommitted row (join proof)

#### Scenario: max_connections=1 does not self-deadlock

- **GIVEN** the datasource pool is configured with `max_connections=1` (test `sql_transacted_join_no_deadlock_maxconn1`, bounded to complete within 10 s)
- **WHEN** a route with two joined sql steps executes inside the block
- **THEN** the route completes without deadlock and BOTH writes persist (the join reused one connection)

#### Scenario: concurrent exchanges get separate transactions

- **GIVEN** two exchanges processed concurrently through the same transacted route, both transactions held open at a barrier (test `sql_transacted_concurrent_exchanges_distinct_pids`)
- **WHEN** both blocks execute
- **THEN** each reports a DISTINCT PostgreSQL backend PID (`pg_backend_pid()`) and no connection is shared

#### Scenario: sequential split inside a block joins

- **GIVEN** a `transacted` block containing a sequential-mode split whose fragments are sql steps on the block datasource
- **WHEN** the block executes
- **THEN** all fragment steps join the block's transaction

#### Scenario: direct callee does not inherit the session

- **GIVEN** a `transacted` block containing a `direct:` call whose target route runs a sql step on the block datasource outside any block
- **WHEN** the callee sql step runs with `transactionMode=Auto`
- **THEN** it executes on its own auto-commit connection, not the block's transaction

#### Scenario: missing session fails, never auto-commits

- **GIVEN** a compiled joined sql step executing with no block session on its task
- **WHEN** the step runs
- **THEN** `JoinSessionMissing` naming the datasource is returned, no write occurs, and it never falls back to auto-commit

#### Scenario: mismatched scope fails, never auto-commits

- **GIVEN** a compiled joined sql step executing with a block session whose scope id differs from the step's baked scope
- **WHEN** the step runs
- **THEN** `JoinScopeMismatch` naming the datasource and both scope ids is returned, no write occurs, and it never falls back to auto-commit

#### Scenario: block cannot commit a prior borrower's abandoned write

- **GIVEN** `max_connections=1` and a pooled connection returned with an abandoned open transaction holding an uncommitted INSERT (prior borrower)
- **WHEN** a transacted block acquires that connection, passes admission hygiene, inserts its own row, and commits
- **THEN** the block's row persists, the prior borrower's row is absent (discarded by the hygiene ROLLBACK, never committed), the route completes without deadlock, and the regression asserts the same PostgreSQL backend PID for both phases so a replacement connection cannot satisfy it

#### Scenario: unacknowledged hygiene detaches without BEGIN

- **GIVEN** a pooled connection whose hygiene ROLLBACK fails with an injected observable transport failure before either deadline (fixture `transacted_hygiene_unacknowledged`)
- **WHEN** the block attempts admission
- **THEN** exactly one ROLLBACK attempt is made, BEGIN is never sent, the connection is detached, the caller observes `RollbackUncertain` with the `Detached` outcome naming the datasource, and the pool stays usable

#### Scenario: deadline expiry during pending hygiene selects the deadline error

- **GIVEN** a pooled connection whose hygiene ROLLBACK is left pending while the virtual clock advances through the acquire-first, block-first, and tie cases (fixture `transacted_hygiene_deadline_expiry`)
- **WHEN** each case's deadline elapses
- **THEN** `PoolExhausted` is returned for acquire-first, `Timeout` for block-first and the tie, with exactly one ROLLBACK attempt, BEGIN never sent, the connection detached, and the pool left usable

#### Scenario: managed steps inside a block join the block transaction

- **GIVEN** a `transacted` block whose sql steps carry `transactionMode=Managed` (fixture `managed_inside_transacted_block_joins_the_transaction`, a two-step outbox shape)
- **WHEN** a later step fails and the block rolls back
- **THEN** both steps' writes are absent — they joined one transaction — and on the clean twin both writes persist

#### Scenario: an Auto step inside a block stays autonomous

- **GIVEN** a `transacted` block containing a `transactionMode=Auto` sql step and a `transactionMode=Managed` sql step on the block datasource, on a datasource with `max_connections≥2` (fixture `auto_inside_a_block_stays_autonomous`)
- **WHEN** the Managed step fails and the block rolls back
- **THEN** the Managed step's write is rolled back while the Auto step's write persists (the Auto step never joined)

#### Scenario: a managed producer borrows the joined handle

- **GIVEN** a `transacted` block on a `max_connections=1` datasource with two `transactionMode=Managed` sql steps (fixture `managed_producer_uses_the_joined_handle`)
- **WHEN** both steps execute inside the block
- **THEN** both run on the block's one session connection (no second checkout, no deadlock) and the SELECT observes the INSERT's uncommitted row

## MODIFIED Requirements

### Requirement: Registration-seam walk for pre-lowered route definitions

The system SHALL run the shared transacted-block walk at the internal route
registration seam (`RuntimeBus::register_route` → `handle_register_internal`)
over an already-lowered `RouteDefinition`, with registry-backed manager
resolution and catalog-backed dialect resolution, BEFORE the runtime side
effect and BEFORE the duplicate-route check. The scan SHALL enter every
outermost `BuilderStep::Transacted` reachable in the definition's step tree,
including the circuit-breaker fallback; a block nested inside another block
remains the shared walk's structural `NestedBlock` rejection. The same scan
SHALL also walk the definition's body steps that sit outside any block — and
the `onException`/`on_exceptions` sequences where the definition carries
them — so a `transactionMode=Managed` sql step outside any `transacted`
block fails at this seam with the typed `ManagedOutsideBlock` error, which
crosses the internal registration port preserved like every other
`TransactionError` variant. The seam SHALL
preserve the typed `TransactionError` variant produced by the scan across the
internal registration port — it SHALL NOT be stringified into `RouteError` —
while every non-scan registration failure keeps its existing formatting
(`invalid state: …`). The `JoinSessionMissing` route-add backstop is removed by the executor
slice deliberately: a clean block on a managed datasource lowers to a
running segment at route compile and registers without a route-add error.
A definition with no transacted block and no `transactionMode=Managed` sql
step SHALL register exactly as before.

#### Scenario: registration rejects a pre-lowered parallel split

- **GIVEN** a pre-lowered `RouteDefinition` whose `BuilderStep::Transacted` block on datasource `pg` contains a parallel split reaching a joined sql step, with no TransactionManager registered
- **WHEN** the definition is registered through `CamelContext::add_route_definition`
- **THEN** registration fails with `TransactionError::ParallelInBlock { step: "split", datasource: "pg" }` and no route aggregate is persisted

#### Scenario: registration rejects a pre-lowered dynamic routing target

- **GIVEN** a pre-lowered `RouteDefinition` whose `circuit_breaker_fallback` holds a container wrapping a `BuilderStep::Transacted` block that contains a recipient list
- **WHEN** the definition is registered
- **THEN** registration fails with `TransactionError::DynamicTargetUnprovable { step: "recipient-list" }`

#### Scenario: registration reports a missing manager as a typed error

- **GIVEN** a pre-lowered `RouteDefinition` whose clean block on datasource `pg` has no registered TransactionManager
- **WHEN** the definition is registered
- **THEN** registration fails with `TransactionError::ManagerMissing { datasource: "pg" }` (asserted as the variant, not as prose), and the `JoinSessionMissing` backstop is never reached

#### Scenario: registration of a plain pre-lowered route is unchanged

- **GIVEN** a pre-lowered `RouteDefinition` with no transacted block
- **WHEN** the definition is registered
- **THEN** registration succeeds and the route reaches `Registered` state

#### Scenario: a clean pre-lowered block registers and lowers to a running segment

- **GIVEN** a pre-lowered `RouteDefinition` whose `BuilderStep::Transacted` block on datasource `pg` contains two joined sql steps, with a TransactionManager registered for `pg`
- **WHEN** the definition is registered and the route compiles
- **THEN** registration succeeds and the block lowers to a running segment (no `JoinSessionMissing` route-add error)

## ADDED Requirements

### Requirement: Managed transaction mode is join-required

The system SHALL treat `transactionMode=Managed` as join-required: a
`Managed` sql step requires an enclosing `transacted { datasource }` block —
outside one, the route fails at load with the named `ManagedOutsideBlock`
error (redacted URI, pointing at the block); endpoint creation SHALL NOT
reject `Managed` (the `validate_transaction_mode` rejection is removed) and
URI parsing SHALL continue to accept and preserve the value; no path SHALL
warn and continue — the producer's and consumer's "not yet implemented;
using Auto mode" fallbacks are removed, a programmatic `Managed` producer
outside a block fails with the typed `ManagedOutsideBlock` error (never an
Auto fallback, no warning), and a `Managed` consumer fails with the
named `ManagedUnsupportedOnConsumer` error — at load through the route-level
scan when the route's `from` URI carries `transactionMode=Managed` (a route
source sits outside any block by construction), and at start as the backstop
for programmatic construction (before pool init, no warning); a
`transacted` block wraps pipeline steps, not route sources, so a consumer
can never join; error
messages SHALL retain URI-secret redaction. `Auto` semantics SHALL be
unchanged everywhere.

#### Scenario: managed outside a block fails at load with a named error

- **GIVEN** a lowered route (no `transacted` block) containing a sql step with `transactionMode=Managed` (test `managed_outside_a_block_fails_at_load_with_a_named_error`)
- **WHEN** the registration seam loads the route
- **THEN** the load fails with the typed `ManagedOutsideBlock` variant carrying the redacted URI and a message pointing at the enclosing `transacted { datasource }` block (or `transactionMode=Auto`)

#### Scenario: the dsl rejects managed outside a block at load

- **GIVEN** a declarative YAML route with a `transactionMode=Managed` sql step outside any block (test `dsl_rejects_managed_outside_a_block_at_load`)
- **WHEN** the route is compiled through the declarative entry
- **THEN** compilation fails with the same typed `ManagedOutsideBlock` error produced by the one walk module

#### Scenario: managed start emits no fallback warning

- **GIVEN** a `Managed`-configured sql producer and consumer started outside any block with captured logs (test `managed_start_emits_no_fallback_warning`)
- **WHEN** the producer processes and the consumer starts
- **THEN** the typed errors are returned, and the log capture contains no "transactionManager not yet implemented" (or any warn-and-continue) record for either surface

#### Scenario: endpoint creation accepts Managed

- **GIVEN** a `sql:` URI with `transactionMode=Managed` (test `managed_endpoint_creation_accepts_managed`)
- **WHEN** `SqlComponent::create_endpoint` builds the endpoint
- **THEN** endpoint creation succeeds — the former rejection no longer exists — and the route-level (or runtime, for programmatic construction) Managed rules above are the only gate

#### Scenario: a managed from endpoint fails at load

- **GIVEN** a route whose `from` URI is a sql consumer endpoint with `transactionMode=Managed` (test `dsl_rejects_managed_consumer_from_uri_at_load`)
- **WHEN** the route is loaded through the declarative entry
- **THEN** the load fails with the typed `ManagedUnsupportedOnConsumer` error naming the URI and the transacted-block rule, before any consumer is built

#### Scenario: a managed consumer fails at start with a named error

- **GIVEN** a sql consumer endpoint constructed programmatically with `transactionMode=Managed` (bypassing load walks)
- **WHEN** the consumer starts
- **THEN** start fails with the typed `ManagedUnsupportedOnConsumer` error naming the URI and the transacted-block rule, before any pool is initialized, and no warning is emitted

#### Scenario: a programmatic Managed producer outside a block fails typed

- **GIVEN** a `SqlEndpoint` constructed programmatically with `transactionMode=Managed` (bypassing load walks) and no enclosing block session
- **WHEN** the producer processes an exchange
- **THEN** the typed `ManagedOutsideBlock` error is returned, no write occurs, no Auto fallback happens, and no warning is emitted

#### Scenario: an in-block Auto step may carry transaction-control text

- **GIVEN** a `transacted` block containing a `transactionMode=Auto` sql step whose statement text contains `COMMIT` (test `auto_step_in_block_control_sql_allowed`)
- **WHEN** the route is loaded
- **THEN** the load succeeds — the step is not joined, so `TransactionControlSql` does not fire for it (the fail-closed guard stays on `Managed` in-block steps)
