## ADDED Requirements

### Requirement: Route-level execution of the transacted block

The system SHALL lower every `BuilderStep::Transacted` block to a running
`TransactedSegment` on route load, on BOTH lowering paths (the declarative
compile and the canonical lowering share one lowering seam): the block body
compiles to the segment's outcome pipeline; a JOIN_SCOPE id is baked at load
(one per compiled block, baked per LEXICALLY ENCLOSED joined sql step — a
`direct:` callee is compiled outside the block context and is never baked,
so its sql steps take the pool path, while sequential-split fragments are
baked and join; a joined step behind a layer that hops to a worker task
(e.g. `tower::buffer::Buffer` behind a `LayeredTo`) fails closed with
`JoinSessionMissing` because the block session is task-local and never
auto-commits — a fail-closed narrowing of the canonical join requirement
for worker-task hops, pending bd `rc-jrs8u`); and the `camel-component-sql` producer branches on the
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

#### Scenario: a buffered layer inside a block fails closed

- **GIVEN** a loaded route whose block contains a `LayeredTo` joined sql step behind a `tower::buffer::Buffer` layer (named unit-tier fixture)
- **WHEN** the joined step runs through the buffer's worker task
- **THEN** it fails with typed `JoinSessionMissing` naming the datasource, no write occurs, and it never falls back to auto-commit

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

## MODIFIED Requirements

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

### Requirement: Registration-seam walk for pre-lowered route definitions

The system SHALL run the shared transacted-block walk at the internal route
registration seam (`RuntimeBus::register_route` → `handle_register_internal`)
over an already-lowered `RouteDefinition`, with registry-backed manager
resolution and catalog-backed dialect resolution, BEFORE the runtime side
effect and BEFORE the duplicate-route check. The scan SHALL enter every
outermost `BuilderStep::Transacted` reachable in the definition's step tree,
including the circuit-breaker fallback; a block nested inside another block
remains the shared walk's structural `NestedBlock` rejection. The seam SHALL
preserve the typed `TransactionError` variant produced by the scan across the
internal registration port — it SHALL NOT be stringified into `RouteError` —
while every non-scan registration failure keeps its existing formatting
(`invalid state: …`). The `JoinSessionMissing` route-add backstop is removed by the executor
slice deliberately: a clean block on a managed datasource lowers to a
running segment at route compile and registers without a route-add error.
A definition with no transacted block SHALL register exactly as before.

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
