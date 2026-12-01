# sql-transactions Specification

## Purpose
The transacted route block: a route step wraps child steps in one datasource transaction. The block lowers to a running segment on both the declarative and canonical paths, bakes JOIN_SCOPE lexically per step, and lends the producer session to the block. Success commits; failure rolls the whole block back. A definitive failed commit is reported as a commit failure, and a connection-fatal with no definitive outcome is reported as uncertain and discarded -- the block never claims a rollback it did not perform (604d ruling).
## Requirements
### Requirement: Transacted route block surface

The system SHALL provide an explicit `transacted { datasource: X }` route
block that composes the existing step model, authored identically through the
fluent builder, YAML, and the canonical form, with strict rejection of unknown
keys.

#### Scenario: YAML transacted block with two sql steps loads

- **GIVEN** a route YAML with `transacted: { datasource: pg, steps: [<two sql steps on pg>] }`
- **WHEN** the route is loaded
- **THEN** the block compiles to the same step model produced by the fluent builder and the canonical form

#### Scenario: unknown key in the transacted block is rejected

- **GIVEN** a `transacted` block containing an unrecognized key
- **WHEN** the route is loaded
- **THEN** the load fails with an error naming the offending key (parser rejection; no datasource fields asserted — none exist at that stage)

The executor slice (`sql-transacted-executor`) lowers the block to a running
segment on route load (requirement "Route-level execution of the transacted
block"); slice 3 (`sqltrans-modes`) owns mode semantics ("Transaction mode
semantics"). The surface, authoring equivalence, and the load-time rejection
of requirement "Load-time validation is fail-closed and typed" are landed.

### Requirement: Load-time validation is fail-closed and typed

The system SHALL reject at load, with a typed error asserting its variant,
the offender (route, step), and the datasource: StreamList production inside a
block (unconditional); parallel split, multicast, wiretap, async handoff, and
seda escape each reaching a joined sql step inside a block (each a distinct
case); a sql step on a datasource other than the block's; a sql step without a
named datasource inside a block; a nested `transacted` block; an unknown
datasource with no registered TransactionManager; an unknown block key.
StreamList production inside a block is rejected unconditionally, separate
from the reachability-based cases. Every structural rejection SHALL have a
named test with concrete input asserting the exact error variant and, where
applicable, the route, offender, and datasource; parser-level rejections
(unknown block key) assert only the offending key.

Every STRUCTURAL and per-arm rejection above SHALL hold on EVERY entry point
that admits a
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
would pass. This every-entry guarantee covers the structural and per-arm
rejections ONLY; manager-existence validation is phase-owned by route build
per the paragraph below. A dynamic-routing step (recipient list, routing slip, or
dynamic router) inside a block SHALL be rejected at load: its target is
chosen by an expression evaluated at exchange time, so membership in the
block cannot be proven statically (fail-closed default); the canonical form
cannot author such a step at all.
The manager-existence check is owned by route build — the load phase that
holds the `TransactionManager` registry (`add_route_definition` through the
internal registration seam) — and fails closed there with the typed
manager-missing error naming the datasource. A parse/lowering entry that
supplies no registry SHALL NOT reject a structurally clean block on the
manager check: it represents "no registry supplied" distinctly from "a
registry was supplied and the datasource is unregistered" (the latter stays a
typed fail-closed error), defers the manager decision to route build, and
keeps every structural and per-arm rejection above firing at parse, still
before route build. The typed manager-missing error and its message are
unchanged; what changes is which load phase consults the registry. The typed
error SHALL cross the `camel run` loader seam without being stringified into
a route error: the run seam's fail-closed route-add path returns it typed
(the datasource in the rendered message), while unrelated route-add failures
keep their existing formatting. Because parse no longer rejects clean blocks
there, a `transacted` block authored inside an inline `on_exceptions` clause
— whose lowering executes only Processor steps and would otherwise silently
drop the block — SHALL be rejected explicitly at parse, after the block's own
structural and per-arm checks, with a typed error pointing at `handled_by`;
handler execution support is not added.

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

Slice 2 (`sqltrans-runtime`) owns the runtime join-side rejections of
requirement "Join semantics for sql steps on the block datasource"
(`RuntimeSqlInJoinedStep`, `TransactionControlSql`, `JoinSessionMissing`,
`JoinScopeMismatch`, `DialectUnprovable`, `UnsupportedJoinDialect`); this
slice owns every load-time structural rejection above.

#### Scenario: a registered datasource loads through parse and route build

- **GIVEN** a `transacted` block naming a datasource for which a `TransactionManager` is registered and a datasource URL the dialect stage accepts
- **WHEN** the route is parsed through a production parse entry and then added through route build
- **THEN** parse accepts the block with no manager error and route build accepts the route with no error

#### Scenario: a parse entry without a registry defers the manager check

- **GIVEN** a structurally clean `transacted` block naming datasource `pg` and a production parse entry that supplies no registry
- **WHEN** the route is parsed
- **THEN** parsing succeeds, no manager error is produced, and the manager-existence decision is left to route build

#### Scenario: the run seam preserves the typed manager-missing error

- **GIVEN** a parsed route whose `transacted` block names a datasource absent from the registry
- **WHEN** the `camel run` fail-closed route-add path registers it
- **THEN** the returned boot error is the typed `TransactionError::ManagerMissing` naming the datasource (the datasource in the rendered message), not a stringified route error; unrelated route-add failures keep their existing formatting

#### Scenario: a transacted block in an inline on_exceptions clause is rejected at parse

- **GIVEN** an inline `on_exceptions` clause whose steps contain a structurally clean `transacted` block
- **WHEN** the route is parsed
- **THEN** parse fails with a typed error naming the clause and pointing at `handled_by` — the block is neither silently dropped nor left to disappear before route build; a per-arm rejection inside that block (e.g. transaction-control text) still wins first

### Requirement: TransactionManager port and registry resolution

The system SHALL expose a provider-neutral, object-safe `TransactionManager`
port in camel-api — full public rustdoc, `#[non_exhaustive]` error and outcome
types (including `TransactionOutcome`) — implemented by camel-sql over sqlx,
resolved by datasource name from a camel-core registry, failing closed with a
named error when no manager is registered, with no core→component dependency
in the other direction.

#### Scenario: port surface is documented and versioned

- **GIVEN** the public `TransactionManager`, `TransactionSession`, and outcome/error types
- **WHEN** the crate is documented
- **THEN** every public item carries rustdoc and the outcome/error types carry `#[non_exhaustive]`

Slice 2 (`sqltrans-runtime`) delivers the camel-sql implementation of this
port over sqlx and its registration; this slice delivers the port surface,
the `CamelError::Transaction` mapping, and the fail-closed registry
resolution.

### Requirement: ADR and operational documentation

The system SHALL ship ADR 0101 covering the chosen surface, both rejected
surfaces (per-exchange and per-endpoint), the concurrency and pool cost, the
at-least-once idempotent window, restart-on-upgrade statement-cache
clearing, and PgBouncer session-mode `server_reset_query=DISCARD ALL`
guidance; the camel-sql component documentation SHALL carry the same
operational note; the docker Postgres suite in `camel-test/tests/sql_test.rs`
SHALL exercise the runtime capability scenarios — outbox commit and rollback,
join proof, `max_connections=1` join, concurrent separate transactions,
discard-under-abort, commit-uncertainty backend replacement, pool exhaustion,
block timeout, joined mixed-shape batch
rollback, and the idempotent key dispositions — while the load rejections
SHALL be covered by unit-tier route-loading tests.

#### Scenario: ADR content

- **GIVEN** ADR 0101 in `docs/adr/`
- **WHEN** it is reviewed
- **THEN** it states the chosen `transacted` surface, rejected surfaces (a) per-exchange and (c) per-endpoint with reasons, pool/concurrency cost, the at-least-once window, and the operational notes

#### Scenario: docker verification exists

- **GIVEN** the `camel-test` integration suite
- **WHEN** `cargo test -p camel-test --features integration-tests --test sql_test` runs against Docker Postgres
- **THEN** the listed runtime scenarios of this capability are exercised against Docker Postgres

#### Scenario: load rejections are unit-tier

- **GIVEN** each load rejection of this capability
- **WHEN** the named unit-tier route-loading test runs (no Docker required)
- **THEN** it asserts the exact error variant and offender/datasource fields (parser-level unknown-key rejection asserts the offending key only)

This slice delivers ADR 0101 and the unit-tier load-rejection coverage;
slice 2 (`sqltrans-runtime`) delivers the camel-sql operational note, the
docker-suite runtime scenarios, and the idempotent-key disposition tests
(requirement "idempotent consumer composition"); slice 3
(`sqltrans-modes`) delivers the `Managed` join-required rework.

### Requirement: Lazy begin and block-owned commit/rollback

The system SHALL begin the transaction lazily at the first joined sql step,
commit when the block body returns Ok or a clean `PipelineOutcome::Stopped`
(propagated unchanged per ADR-0025), and roll back on Err or cancellation;
the
owned transaction lives in the block's scope, not in exchange extensions. The
discard guard SHALL be armed before BEGIN is sent and disarmed only after an
acknowledged COMMIT or ROLLBACK; the session's discard guard is the sole
owner of the pooled connection and session state tracks transaction state
explicitly (`Fresh → Active → Finalizing → Done | Detached`), lending short
`&mut` borrows of the guarded connection per operation (BEGIN, joined-step
statements, COMMIT/ROLLBACK) — a borrowing `Transaction` is never stored
beside its owner; any sqlx `Transaction` wrapper is confined to a single
borrow scope. Cooperative cancellation SHALL await
a bounded rollback; a forced drop (task abort/panic) at any point SHALL
detach the connection (DiscardOnDrop). Dropping the sqlx
transaction object alone is not confirmation — finalization is an explicitly
awaited rollback (or commit) issued on the borrowed connection, and only its
acknowledged outcome may be reported; finalization (rollback and commit) is
bounded by the same 5 s finalize grace.

#### Scenario: outbox two-write commit

- **GIVEN** a route whose `transacted` block contains an UPDATE and an INSERT (transactional outbox)
- **WHEN** both sql steps succeed
- **THEN** both writes are visible after the block completes

#### Scenario: rollback under injected failure

- **GIVEN** the same outbox route with the second sql step forced to fail
- **WHEN** the block body returns Err
- **THEN** neither write is persisted and the exchange fails

#### Scenario: clean Stop commits and propagates

- **GIVEN** a `transacted` block whose first sql step writes a row and whose body ends with the Stop EIP (`PipelineOutcome::Stopped`)
- **WHEN** the block finalizes
- **THEN** the transaction commits, the written row persists, the Stop propagates unchanged, and steps after the block do not run

### Requirement: Cancellation cutoff

The observable cutoff is handing COMMIT to the driver after the final
cancellation check. Cancellation before the cutoff SHALL trigger a bounded
rollback (5 s grace). After the cutoff, the body deadline SHALL NOT trigger
rollback and the block SHALL resolve within the bound: an acknowledged COMMIT
yields Committed; a lost COMMIT acknowledgment SHALL be reported as
`CommitUncertain` and never as a rollback; a COMMIT rejected by the database
SHALL fail with a typed `CommitFailed`, and the connection SHALL be cleaned
up within the bound or detached — never returned to the pool with an active
transaction. A forced drop (the pipeline future
being dropped, e.g. by the inline dispatcher) cannot await rollback — the
armed DiscardOnDrop guard SHALL detach the connection. `CommitFailed` is
reserved for a definitive database rejection of COMMIT; a connection-fatal
response without a definitive outcome (e.g. PostgreSQL `FATAL 57P01`) is
`CommitUncertain`, detaches the connection, and issues no rollback. Named
fixtures SHALL
pin all paths.

#### Scenario: cancellation before COMMIT rolls back

- **GIVEN** a block whose cancellation arrives before the cutoff (fixture `transacted_cancel_before_commit`)
- **WHEN** the block unwinds
- **THEN** a bounded rollback completes within the 5 s grace and no partial write persists

#### Scenario: cancellation after the cutoff with a deterministic ACK

- **GIVEN** a block whose cancellation arrives after COMMIT was handed to the driver and whose COMMIT is acknowledged (fixture `transacted_cancel_after_commit_ack`)
- **WHEN** the commit resolution completes within the bound
- **THEN** the outcome is Committed and no ROLLBACK is issued

#### Scenario: cancellation after the cutoff with a lost ACK

- **GIVEN** a block whose cancellation arrives after COMMIT was handed to the driver and whose COMMIT acknowledgment is lost (fixture `transacted_cancel_after_commit_lost`)
- **WHEN** the commit resolution completes within the bound
- **THEN** the outcome is `CommitUncertain` naming the datasource and no ROLLBACK is issued or claimed

#### Scenario: COMMIT rejected by the database fails typed and cleans up

- **GIVEN** a block whose COMMIT returns a database error (fixture `transacted_commit_rejected`, a PostgreSQL `DEFERRABLE INITIALLY DEFERRED` foreign-key violation returning `23503`)
- **WHEN** the block finalizes
- **THEN** the exchange fails with typed `CommitFailed`, no write persists, and the connection is cleaned up within the bound or detached — never returned to the pool with an active transaction

#### Scenario: definitive COMMIT rejection maps to CommitFailed

- **GIVEN** a block whose transaction holds a write violating a PostgreSQL `DEFERRABLE INITIALLY DEFERRED` foreign key, so the write succeeds before COMMIT and COMMIT itself returns `23503` (fixture `transacted_commit_deferred_fk`)
- **WHEN** the block finalizes
- **THEN** COMMIT's definitive rejection maps to `CommitFailed` naming the datasource and the constraint error, and no row persists

#### Scenario: forced drop detaches via the guard

- **GIVEN** a block whose pipeline future is dropped mid-body (fixture `transacted_forced_drop_inline`, inline-dispatcher drop path)
- **WHEN** the armed discard guard drops with the connection still armed
- **THEN** the connection is detached (DiscardOnDrop) and the pool stays usable

### Requirement: Handled joined DB errors are rollback-only

After any joined step returns a database execution error, the session SHALL
be marked rollback-only BEFORE the error is returned to the pipeline, and
further joined SQL SHALL be rejected at admission (`SessionAborted`) without
touching the connection — a statement must never run on a server-aborted
transaction (SQLite autocommits statements after a trigger-rolled-back
transaction). A `do_try` catch inside the block may make the body
return Ok, but the block SHALL then fail with a typed
`AbortedByHandledError` and roll back — the server may have aborted the
transaction, and a commit path must never report Committed for a
server-aborted transaction.

#### Scenario: further joined SQL after a caught DB error is rejected at admission

- **GIVEN** a block where a joined step's duplicate-key DB error is caught by a `do_try` and a later joined sql step attempts to run
- **WHEN** the later step tries to join
- **THEN** the join is rejected with `SessionAborted` before any connection I/O, and neither the pre-error write nor the later attempt's write persists

#### Scenario: caught prepare error cannot produce Committed

- **GIVEN** a block that first writes a marker row successfully, then a joined step with a parameterized statement (non-empty binds, so the planner cannot skip probing) whose PREPARE fails with a database error, and a `do_try` catch that handles the flattened `ProcessorError`
- **WHEN** the block body ends Ok
- **THEN** the statement execution never started, the session is rollback-only, the block fails with `AbortedByHandledError`, and the marker row is absent (the failure classification is preserved before error mapping)

#### Scenario: do_try catching a joined DB error fails the block

- **GIVEN** a `transacted` block that inserts a marker row and a `do_try` whose try body causes a duplicate-key DB error on a joined step and whose catch handles it
- **WHEN** the block body ends Ok
- **THEN** the block fails with the typed `AbortedByHandledError`, the session rolls back, and the marker row is absent

### Requirement: Join semantics for sql steps on the block datasource

The system SHALL join every sql step on the block's datasource inside the
block into the same transaction — membership is the lexically baked scope, not
task or exchange membership — so `max_connections=1` does not self-deadlock,
concurrent exchanges SHALL hold separate transactions, and a sequential split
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

### Requirement: Busy block session

The system SHALL admit at most one concurrent join per transaction session via
`try_lock`, returning a typed Busy error naming the datasource.

#### Scenario: concurrent join attempt on a held session returns Busy

- **GIVEN** a transaction session whose single execution slot is held
- **WHEN** another join is attempted on the same session
- **THEN** the attempt returns the typed Busy error naming the datasource

### Requirement: Block timeout

The system SHALL bound block execution with a timeout (default 30 s,
per-block override), rolling back and failing the exchange with the typed
Timeout error naming the datasource and elapsed time when it elapses. When a
deadline race could apply (block timeout versus datasource acquire timeout),
the deadline that elapses first wins; on an exact tie the block-timeout error
is reported. Deadlines are compared as absolute instants — not by
outer-timeout polling order. Finalization — rollback or commit — after the
deadline is
bounded by a fixed 5 s finalize grace; finalization that stalls past the
grace leaves Timeout as the primary error with `RollbackUncertain` and
`Detached` as cleanup context. If the body already
failed, the body error is primary and finalization uncertainty is carried in
the outcome, not substituted for it. Named fixtures SHALL cover both deadline
orderings and the tie with a deterministic virtual clock (injected timer):
`transacted_block_deadline_first` (block deadline 30 s, acquire deadline 60 s
→ `Timeout { datasource, elapsed }`), `transacted_acquire_deadline_first`
(acquire deadline 5 s, block deadline 60 s → `PoolExhausted { datasource,
max_connections, waited }`), `transacted_deadline_tie` (both 30 s →
`Timeout` wins), and `transacted_stalled_rollback` (rollback stalls past the
5 s grace → `Timeout` primary, `RollbackUncertain`, `Detached`), and
`transacted_stalled_commit` (successful body, COMMIT stalls past the 5 s
grace under the virtual clock → `CommitUncertain`, connection discard, no
rollback claim — the grace bound, distinct from the backend-termination
fixture); the
`CommitUncertain` backend-termination fixture is exercised in the Docker
suite by
terminating the backend at COMMIT from a server-side trigger
(`pg_terminate_backend` in a deferred trigger), so the client's COMMIT
acknowledgment is lost — distinct from a failure before COMMIT.

The cleanup-carry mechanism is fixed by the mission 640 adjudication
(bd rc-ngk4e; ruled by e_opus, 2026-11-28): when the block's body already
failed and finalization is unacknowledged, the segment reports
`CamelError::WithCleanup` — the primary body error preserved as the source
with classification (`classify()`, `variant_name()`, error-handler
matching) delegating to it, and the cleanup uncertainty (`RollbackUncertain`
on this row; the carry type also admits `CommitUncertain`, which the commit
path reports directly) plus the `Detached` outcome as typed fields — so
programmatic consumers observe the uncertainty through the typed outcome, not
only the log. The segment-tier fixture asserts the outcome through the typed
carry and SHALL NOT scrape logs for it. Limits: no new `TransactionError`
variants (604d); the `PipelineOutcome` shape and the ADR-0024 §3.5
reply-channel adapter are unchanged; the `warn!` log remains as observability
but is no longer the carrier. If the segment's cleanup `rollback()` returns an
error, that error SHALL be present on the reported outcome — as the cleanup
context when a primary error exists, or as the reported error itself when none
does. A session-internal cleanup after a rejected COMMIT is outside this row:
it keeps the typed `CommitFailed` primary per "Cancellation cutoff".

#### Scenario: block exceeding the timeout rolls back

- **GIVEN** a transacted block whose body exceeds the block timeout (injected `pg_sleep`)
- **WHEN** the timeout elapses
- **THEN** the transaction rolls back, the exchange fails with the typed Timeout error naming datasource and elapsed time, and no partial write persists

#### Scenario: stalled cleanup after a failed body carries the uncertainty in the typed outcome

- **GIVEN** a transacted block whose body deadline fires (Timeout primary) and whose cleanup ROLLBACK stalls past the 5 s finalize grace
- **WHEN** the block finalizes
- **THEN** the outcome is the primary Timeout, classified and routed as a Timeout; the cleanup context exposes `RollbackUncertain` naming the datasource and the `Detached` outcome as typed fields on the reported error; and a programmatic consumer reading the outcome sees the uncertainty without parsing logs

### Requirement: Uncertain finalization detaches the connection

The system SHALL discard (DiscardOnDrop) a connection whose rollback outcome
is uncertain — reporting the typed RollbackUncertain error and the Detached
outcome when cleanup is observable — and SHALL treat an unacknowledged COMMIT
as a failure carrying an explicit uncertain-commit error that does not claim
rollback was confirmed; in both cases the pool SHALL remain usable for later
exchanges.

#### Scenario: rollback failure leaves the pool usable

- **GIVEN** a block whose rollback cannot be acknowledged
- **WHEN** the rollback fails or times out
- **THEN** the session reports RollbackUncertain with the Detached outcome, the connection is discarded, and subsequent exchanges on the same pool succeed

#### Scenario: unacknowledged commit fails without claiming rollback

- **GIVEN** a block whose COMMIT acknowledgment is lost because the backend is terminated at COMMIT by a server-side deferred trigger (`pg_terminate_backend`)
- **WHEN** the block finalizes
- **THEN** the exchange fails with the typed CommitUncertain error naming the datasource, without asserting the transaction was rolled back, and the pool serves a later exchange on a different backend connection

#### Scenario: discard proof under max_connections=1

- **GIVEN** `max_connections=1` and a block that aborts after its first write
- **WHEN** the aborted block's connection is discarded and a later exchange runs on the same pool
- **THEN** no write from the aborted block persists, the pool serves the later exchange on a different backend connection, and the route completes

### Requirement: Pool exhaustion is bounded and named

The system SHALL bound transaction begin and connection acquisition by the
datasource `acquire_timeout` (sqlx default 30 s), surfacing the typed
PoolExhausted error that names the datasource, `max_connections`, and the
time waited.

#### Scenario: exhausted pool produces a typed named error

- **GIVEN** `max_connections=1` and one exchange holding the single connection inside a block
- **WHEN** a second exchange's block waits for a connection
- **THEN** within the acquire bound it fails with the typed PoolExhausted error naming datasource, max_connections, and waited time

### Requirement: Bind path invariance inside joined steps

The system SHALL keep `plan_binds` as the only bind path for sql steps —
batch planning SHALL route through one shared planner entry point that
accepts all batch shapes together (not per-shape calls into the single-shape
planner) without changing `sql-binds` whole-batch rules — and bind-kind
probing SHALL work over a transaction-scoped connection.

#### Scenario: joined step executes a parameterized statement via plan_binds

- **GIVEN** a joined sql step with typed parameters inside a `transacted` block
- **WHEN** the step executes
- **THEN** binds are planned by `plan_binds` against the transaction connection and the statement applies

#### Scenario: joined mixed-shape batch rolls back fully on a later bind failure

- **GIVEN** a block that writes a marker row, then a joined batch step whose DDL pins a `NUMERIC` target (`v NUMERIC`) and whose statement uses a variable-length `IN` list so describe cannot pin one shape (forcing the whole-batch shape scan); item 0 binds the float `1.5` at parameter 0 and item 1 binds the integer `9007199254740993` at parameter 0
- **WHEN** the batch executes inside a `transacted` block
- **THEN** `CamelError::ProcessorError` is returned naming batch item 1 and parameter 0, and neither the marker row nor any batch write persists (the whole block rolls back)

### Requirement: idempotent consumer composition

The system SHALL place the transacted block inside the `idempotent_consumer`
body; a block rollback SHALL fail the exchange. Key disposition follows
ADR-0099 exactly: with the eager default `remove_on_failure=true` the key is
removed on the child failure, permitting redelivery; with an explicit
`remove_on_failure=false` the reservation is retained (at-most-once, with the
load-time warning ADR-0099 already requires); when removal itself fails the
key enters the pending-set single-owner recovery path; with
`on_missing_key: process` and an absent key no reservation exists, so the
failure path performs no repository add or remove. Each disposition SHALL be
tested separately. The window between DB commit and idempotent-key confirm is an
inherent at-least-once window: outbox rows SHALL carry a unique message id and
the relay/downstream SHALL deduplicate.

#### Scenario: rollback releases the idempotent key (eager default)

- **GIVEN** an `idempotent_consumer` with default `remove_on_failure=true` whose body wraps a transacted block that rolls back
- **WHEN** the block rolls back
- **THEN** the exchange fails, the idempotent key is removed, and redelivery is possible

#### Scenario: explicit retain-on-failure keeps the reservation

- **GIVEN** an `idempotent_consumer` with explicit `remove_on_failure=false` whose body wraps a transacted block that rolls back
- **WHEN** the block rolls back
- **THEN** the exchange fails and the reservation is retained (at-most-once), with the ADR-0099 load-time warning present

#### Scenario: failed removal enters pending recovery

- **GIVEN** an `idempotent_consumer` whose block rolled back and whose key removal fails
- **WHEN** the removal failure is recorded
- **THEN** the key enters the pending-set single-owner recovery path and a raced redelivery fails loudly per ADR-0099

#### Scenario: process mode with absent key performs no repository write

- **GIVEN** an `idempotent_consumer` with `on_missing_key: process`, an absent key, and a transacted block body that rolls back
- **WHEN** the child fails
- **THEN** the exchange fails, the key stays absent, and no repository add or remove occurs on the failure path

#### Scenario: at-least-once window is documented

- **GIVEN** the operational documentation for transacted blocks
- **WHEN** a DB commit succeeds but the idempotent-key confirm is not yet recorded
- **THEN** the documentation specifies the unique outbox message id and relay/downstream deduplication as the required mitigation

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

### Requirement: Route-level execution of the transacted block

The system SHALL lower every `BuilderStep::Transacted` block to a running
`TransactedSegment` on route load, on BOTH lowering paths (the declarative
compile and the canonical lowering share one lowering seam): the block body
compiles to the segment's outcome pipeline; a JOIN_SCOPE id is baked at load
(one per compiled block, baked per LEXICALLY ENCLOSED joined sql step — a
`direct:` callee is compiled outside the block context and is never baked,
so its sql steps take the pool path, while sequential-split fragments are
baked and join; a joined step behind a `tower::buffer::Buffer` layer inside
a `LayeredTo` also joins — the buffer's worker only runs the inner call and
returns the response future to the caller, which polls it inside the block
session, so the producer observes both the baked scope and the block session
(`JoinSessionMissing` remains defence in depth for a layer that genuinely
polls the inner future on another task); and the `camel-component-sql` producer branches on the
baked JOIN_SCOPE before any pool initialization: a step with no baked scope
runs the unchanged pool path; a baked step joins the block's lent session —
session missing → typed `JoinSessionMissing` (never auto-commit); baked scope ≠ the block
session's scope → typed `JoinScopeMismatch` (never auto-commit, naming the datasource
and both scope ids); match → the producer borrows the session's guarded
connection per statement under the session's admission slot (`try_lock` →
typed `Busy`), the transaction begins lazily at the first joined step, and a
statement database error marks the session rollback-only before the error
returns to the pipeline. Commit failure semantics stay split per the 604d
ruling: a definitive database rejection of COMMIT (PostgreSQL severity
`ERROR`, SQLSTATE class 23 or 40) fails the exchange with typed `CommitFailed`
carrying the driver-level reason; a connection-fatal response with no
definitive outcome (PostgreSQL `FATAL 57P01`, transport loss, finalize grace
elapsed) fails the exchange with typed `CommitUncertain` and detaches the
connection — never a fabricated rollback claim — and the pool serves a
replacement backend for later exchanges. The eleven named route-level
PostgreSQL fixtures SHALL pin the paths: `pg_p1_deferred_fk_violation_at_commit`, `pg_p2_backend_killed_mid_commit_is_uncertain`, `pg_p3_cancel_before_and_after_handoff`, `pg_p4_rollback_hygiene_and_poisoning`, `pg_p5_acquire_timeout_bounded`, `pg_p6_try_lock_fails_fast`, and `route_transacted_block_commits`, `route_transacted_block_rolls_back_all_steps`, `route_transacted_block_commit_uncertain_is_fatal`, `route_transacted_block_bakes_join_scope`, `route_transacted_block_borrows_producer_session`.

#### Scenario: route with a transacted block commits end to end

- **GIVEN** a loaded route whose `transacted` block on a catalog datasource contains two joined sql steps (fixture `route_transacted_block_commits`)
- **WHEN** an exchange runs through the route
- **THEN** both writes persist after the block completes and the route completes without error (today the same route fails at start with `JoinSessionMissing`)

#### Scenario: a failing joined step rolls back the whole block

- **GIVEN** the same route with the second joined step forced to fail (fixture `route_transacted_block_rolls_back_all_steps`)
- **WHEN** the block body unwinds with an error
- **THEN** neither write persists and the exchange fails

#### Scenario: backend killed mid-commit is fatal and uncertain

- **GIVEN** a route whose block's COMMIT is terminated server-side by a deferred constraint trigger (`pg_terminate_backend`, fixtures `pg_p2_backend_killed_mid_commit_is_uncertain` and `route_transacted_block_commit_uncertain_is_fatal`, probe P2)
- **WHEN** the block finalizes
- **THEN** the exchange fails with typed `CommitUncertain` naming the datasource, no rollback is issued or claimed, no write persists, and the pool serves a later exchange on a different backend connection

#### Scenario: the producer borrows the block session, not a pool connection

- **GIVEN** a route whose block runs on a `max_connections=1` datasource with two joined sql steps (fixture `route_transacted_block_borrows_producer_session`, probe P4's join proof)
- **WHEN** both joined steps execute inside the block
- **THEN** both run on the block's one session connection (no second checkout, no deadlock), the SELECT observes the INSERT's uncommitted row, and the write persists

#### Scenario: join scope is baked at load and visible across the block

- **GIVEN** a loaded route whose block contains an inner joined sql step, a sequential split whose fragment is a joined sql step, and a `direct:` callee whose target writes on the block datasource outside any block (fixture `route_transacted_block_bakes_join_scope`)
- **WHEN** the block rolls back after the callee write happened
- **THEN** the in-block step and the split fragment share the block's one transaction (both roll back), and the callee's write survives — the baking is visible per step, lexically

#### Scenario: mismatched baked scope fails closed at a named unit fixture

- **GIVEN** a compiled joined sql step (baked scope) executing with a block session whose scope id differs (named unit-tier fixture installing the mismatched task-local, DISTINCT from the missing-session fixture)
- **WHEN** the step runs
- **THEN** it fails with typed `JoinScopeMismatch` naming the datasource and both scope ids, no write occurs, and it never falls back to auto-commit

#### Scenario: a buffered layer inside a block joins

- **GIVEN** a joined sql step behind a `tower::buffer::Buffer` layer: at the compiled-route seam a `LayeredTo` step polled inside `BlockSession::enter` on a multi-thread runtime; at the producer seam the producer service called inside a matching block session (fixtures `buffered_layer_inside_a_block_joins_the_session` and `buffered_layer_join_does_not_emit_join_session_missing`)
- **WHEN** the joined step runs buffered inside the block
- **THEN** the producer is polled on the caller task, joins the block session, no `JoinSessionMissing` is produced, and no auto-commit occurs

#### Scenario: deferred FK violation surfaces at commit as CommitFailed

- **GIVEN** a block whose transaction writes a row violating a `DEFERRABLE INITIALLY DEFERRED` foreign key (fixture `pg_p1_deferred_fk_violation_at_commit`, probe P1)
- **WHEN** the block finalizes
- **THEN** COMMIT's `23503` maps to typed `CommitFailed` carrying the constraint reason, no row persists, and the pool stays usable

#### Scenario: cancel before and after the driver handoff

- **GIVEN** cancellation arriving before the COMMIT handoff and, separately, after an acknowledged COMMIT (fixture `pg_p3_cancel_before_and_after_handoff`, probe P3)
- **WHEN** each block unwinds
- **THEN** the pre-handoff cancellation completes a bounded rollback (no write persists), and the post-acknowledgment stray ROLLBACK is a server-side no-op with the committed row surviving

#### Scenario: rollback hygiene discards a prior borrower's abandoned write

- **GIVEN** `max_connections=1` and a pooled connection returned with an abandoned open transaction (fixture `pg_p4_rollback_hygiene_and_poisoning`, probe P4)
- **WHEN** a block acquires that connection, passes hygiene, writes its own row, and commits
- **THEN** the block's row persists, the prior borrower's row is absent, and the naive-`BEGIN` poisoning hazard (committing a prior borrower's write) cannot reproduce under the mandatory hygiene

#### Scenario: acquire timeout is bounded and typed

- **GIVEN** `max_connections=1` held by one exchange and the datasource acquire bound (fixture `pg_p5_acquire_timeout_bounded`, probe P5)
- **WHEN** a second exchange's block waits for a connection
- **THEN** it fails after the bound with typed `PoolExhausted` naming datasource, `max_connections`, and the waited time

#### Scenario: a held session slot fails a concurrent join fast

- **GIVEN** a block session whose single execution slot is held (fixture `pg_p6_try_lock_fails_fast`, probe P6)
- **WHEN** a concurrent join is attempted on the same session
- **THEN** the attempt returns the typed `Busy` error deterministically without awaiting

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

