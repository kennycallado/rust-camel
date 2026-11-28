## MODIFIED Requirements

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
