# Tasks: sql-transacted-executor

Two phases. Phase 1 makes the block execute (lowering seam, lexical scope
baking, producer lending); Phase 2 turns the eleven prescribed fixtures real
and unsoftens the docs. One commit per task; each green before the next.
PG fixtures run against the host-network container: `docker run -d --rm
--network host --name pg626 -e POSTGRES_PASSWORD=postgres postgres:16-alpine`,
with `SQLTRANS_PG_URL` set on every cargo command that hits `crates/camel-test/tests/sql_transacted_test.rs`.

## Phase 1: the block executes (runtime wiring)

### Task 1.1: failing-first route test

**Files:**
- `crates/camel-test/tests/sql_transacted_test.rs` (modified)

**Steps:**
1. Add a harness helper that boots a `CamelTestContext` with
   `SqlComponent::new()`, installs a datasource catalog backed by the
   suite's `SQLTRANS_PG_URL`/testcontainers selection helper, and registers
   `SqlTransactionManager::new("pg", catalog)` via
   `ctx.register_transaction_manager("pg", manager)` — mirroring bundle-boot
   registration at `crates/camel-bundles/src/lib.rs:470-474`.
2. Add `route_transacted_block_commits`: a route
   `RouteBuilder::from("direct:start").transacted("pg", [BuilderStep::To("sql:insert into t626 (v) values (1)?datasource=pg")])`;
   add_route, start, send one exchange, assert row count 1 in `t626` and no
   dead-letter exchange, then stop. Drop/create `t626` in arrange.
3. Run it under the host-network container and record the failure (today
   `h.add_route(...)` fails — the compile step is the dark gate, so the red
   fires at add_route, before start — with
   `Transaction(JoinSessionMissing)`) as failing-first evidence in the
   commit body.
4. Commit the test alone, red. The wiring tasks turn it green. NOTE: this
   test (and task 1.5) proves the block EXECUTES; JOINING is proved only by
   the 2.3 fixtures (`route_transacted_block_rolls_back_all_steps`,
   `route_transacted_block_borrows_producer_session`) - task 1.5 must not
   claim joining.

**Tests:**
- `route_transacted_block_commits`: arrange as above -> act: add route, start, send -> assert: route
  running, one exchange processed, `t626` has exactly one row.
  Command: `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test route_transacted_block_commits`. Expected BEFORE tasks 1.2-1.5: FAIL with
  `Transaction(JoinSessionMissing)` at `add_route` (compile-time dark
  gate).

**Acceptance:**
- The red output (the `JoinSessionMissing` failure at `add_route`) is pasted
  into the task report; `cargo fmt --check -p camel-test` exits 0.

- [x] 1.1

### Task 1.2: lowering seam — registry threading, segment lowering, dark-gate removal

**Files:**
- `crates/camel-core/src/context_builder.rs` (modified: create + share the registry)
- `crates/camel-core/src/lifecycle/application/runtime_bus.rs` (modified: `with_transaction_registry`)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/mod.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/transacted.rs` (new: the TransactedCompiler arm)
- `crates/camel-core/src/lifecycle/adapters/route_compiler_ext.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_controller.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/step_resolution.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/core.rs` (modified: CompilationContext literals)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/endpoints.rs` (modified: CompilationContext literals)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/middleware.rs` (modified: CompilationContext literals)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/splitting.rs` (modified: CompilationContext literals)
- `crates/camel-core/src/lifecycle/adapters/route_compiler_span_tests.rs` (modified: CompilationContext literals)
- `crates/camel-core/src/transacted_segment.rs` (modified)

**Steps:**
1. Add `with_baked_scope(scope: JoinScope)` to `TransactedSegment`: an `Option<JoinScope>` field;
   when `Some`, `run` delegates to `run_with_scope` with the baked id instead of
   allocating from `scope_seq`. Clones share the baked id.
2. Thread the registry from the TOP: `context_builder::build` creates ONE
   `Arc<TransactionManagerRegistry>` (RuntimeBus::new makes its own today,
   and the bus is built AFTER the controller, so the controller cannot read
   it back); pass it to `controller_impl.set_transaction_managers(..)` in
   BOTH the supervision and the non-supervision branch, and to a new
   `RuntimeBus::with_transaction_registry(arc)` through `build_runtime` so
   bus and controller share the same registry. The controller field defaults
   to an empty registry in its three constructors. Then `route_controller`
   -> `RouteCompilerExt` -> `resolve_steps` -> the new
   `CompilationContext.transaction_managers` field (defaulting `None` at
   every construction site) reads THAT registry - mirroring the
   `idempotent_repositories` plumbing downward.
3. Register a new `TransactedCompiler` (after `ControlFlowCompiler`):
   on `BuilderStep::Transacted { datasource, steps, .. }` resolve the manager via
   `resolve_transaction_manager` (typed `ManagerMissing` when absent or
   unregistered), compile children via `ctx.compile_children_segments`,
   compose with `compose_outcome_segment`, allocate ONE scope id per compiled block from a
   process-global `AtomicU64` (new pub(crate) `next_join_scope()` in
   `transacted_segment.rs` returning `JoinScope`), build
   `TransactedSegment::new(datasource, manager, body).with_baked_scope(scope)`, return
   `CompiledStep::Segment { segment: OutcomeSegment::new(Box::new(segment)),
   body_contract: None, lifecycle: pack_lifecycles(lifecycles), label: None }`.
4. Delete the dark gate in `StepCompilerRegistry::compile_step` (the early
   `Transaction(JoinSessionMissing)` return for `BuilderStep::Transacted`),
   and REPLACE its twin test `registered_manager_dark_gate_no_block_compiles`
   IN THIS TASK with `registered_manager_block_compiles_to_segment` (same
   arrange, opposite assert; the test's `dummy_context` must carry a registry
   with a "pg" manager) - leaving it in place would break this task's own
   `--lib` green acceptance the moment the gate is deleted.
5. Repo-root callers of `resolve_steps` updated for the new parameter.

**Tests:**
- `controller_sees_manager_registered_after_build`: register a manager on the
  built context AFTER `build()` (the shared registry makes it visible to the
  controller), then add a transacted route -> it compiles (no
  `ManagerMissing`). Command:
  `cargo test -p camel-core --lib controller_sees_manager_registered_after_build`.
- `transacted_block_lowers_to_running_segment`: context with a fake manager
  for "pg" whose `open_session` hands a fake session, spy child processor
  recording `current_block_session()` -> compile a route whose step is
  `BuilderStep::Transacted` with the spy as its only child, RUN the compiled
  segment on an exchange -> the spy observed a block session naming
  datasource "pg" (the same session pointer the fake manager handed out) and
  the baked scope id — observable through the existing camel-api surface, no
  downcast seam (camel-api stays untouched). Command:
  `cargo test -p camel-core --lib transacted_block_lowers_to_running_segment`.
  Expected before this task: FAIL (dark gate).
- `unregistered_datasource_fails_manager_missing_at_compile`: context without
  a "pg" manager -> compile -> `CamelError::Transaction(TransactionError::ManagerMissing { datasource: "pg" })`.
  Command: `cargo test -p camel-core --lib unregistered_datasource_fails_manager_missing_at_compile`.
- `baked_scope_stable_across_segment_clones`: `TransactedSegment` with
  `with_baked_scope(JoinScope::new(7))`, cloned -> each clone installs scope id 7
  (via the `BlockSession` accessor on run). Command:
  `cargo test -p camel-core --lib baked_scope_stable_across_segment_clones`.

**Acceptance:**
- All four tests pass; `cargo test -p camel-core --lib` green;
  `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- The dark-gate twin test is REPLACED IN THIS TASK (step 4), not deleted
  silently; `cargo test -p camel-core --lib` green with the replacement in
  place.

- [x] 1.2

### Task 1.3: lexical scope baking — per-joined-step wrapper at the producer

**Files:**
- `crates/camel-core/src/lifecycle/adapters/step_compilers/mod.rs` (modified: `CompilationContext.transacted_block`)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/transacted.rs` (modified, created in task 1.2: set block context for children)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/endpoints.rs` (modified: wrap sites for `To`/`LayeredTo`; CompilationContext literals)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/transforms.rs` (modified: `Enrich` wrap site)
- `crates/camel-core/src/lifecycle/adapters/join_scope_baked.rs` (new: the decorator)

**Steps:**
1. Add `transacted_block: Option<(String, JoinScope)>` (datasource, scope) to
   `CompilationContext`, `None` everywhere by default. `TransactedCompiler` compiles its
   children under a derived context with `Some((datasource, scope))` (build
   the derived `CompilationContext` field-by-field; clone `intercept`).
2. New `JoinScopeBaked` decorator: wraps the resolved producer service; on
   call it installs `JoinScope`(scope) around the inner call (the join module's
   scope-enter helper), then awaits the inner producer. Placement: AT THE
   PRODUCER, INSIDE any layer — `compile_to` for `To`; for `LayeredTo`
   between the layer output and the producer (so a `tower::buffer::Buffer`
   worker task still lands inside the wrapper); for `Enrich` at its producer
   resolution.
3. Wrap condition (one shared helper `fn joined_sql_uri(uri: &str,
   datasource: &str) -> bool` in `join_scope_baked.rs`): the step's effective
   URI is `sql:` with a datasource param equal to the block datasource AND
   `transacted_block` is `Some`. Unwrapped steps keep the pool path.
   Intercepted sends compile through the same `compile_to` on their FINAL
   URI: a `SkipTo` landing on a joined sql URI inside a block IS wrapped
   (membership by final URI); `DivertCopyTo`'s copy stage is NOT wrapped (the
   copy target is outside the block; the real send keeps its wrap).
4. Completeness note recorded in the module doc: the wrap set equals the
   walk's joined-step URI set minus `WireTap` (rejected at load,
   `WireTapInBlock`) and `PollEnrich` (`camel-component-sql` exposes no
   polling consumer, so load fails `EndpointCreationFailed`); children
   inherit the block context transitively through `compile_children`.

**Tests:**
- `joined_sql_step_bakes_scope_at_producer`: block context `(pg, scope 5)`,
  a fake component registered for scheme `sql` whose producer IS the spy
  (recording `JoinScope::current()`; the endpoints tests' `test:` stub
  pattern) -> compile a `To`
  `sql:select 1?datasource=pg` in the block, run inside a `BlockSession` scope ->
  spy observed `JoinScope::new(5)`. Command:
  `cargo test -p camel-core --lib joined_sql_step_bakes_scope_at_producer`.
- `joined_sql_step_behind_buffer_layer_still_baked`: same spy behind
  `tower::buffer::Buffer` (worker task, the `camel-api/src/layer.rs:42`
  pattern) -> call through the buffer -> the spy on the worker task observed
  scope 5. Command:
  `cargo test -p camel-core --lib joined_sql_step_behind_buffer_layer_still_baked`.
- `standalone_sql_step_not_wrapped`: no block context -> compile the same
  step -> spy observed `None`. Command:
  `cargo test -p camel-core --lib standalone_sql_step_not_wrapped`.
- `intercepted_skip_to_joined_sql_is_wrapped`: intercept rules with a
  `SkipTo` targeting `sql:insert into t626 (v) values (1)?datasource=pg`,
  block context `pg` -> compile the ORIGINAL step -> the compiled producer
  installs the baked scope (spy). Command:
  `cargo test -p camel-core --lib intercepted_skip_to_joined_sql_is_wrapped`.

**Acceptance:**
- All four tests pass; `cargo test -p camel-core --lib` green; clippy
  `-D warnings` clean.
- Files deviation recorded: Enrich wrap site lives in transforms.rs (where
  BuilderStep::Enrich compiles), not endpoints.rs.

- [x] 1.3

### Task 1.4: producer lending — join branch, `SqlTxSession::lend`, `TxIo::lend`

**Files:**
- `crates/components/camel-sql/src/producer.rs` (modified)
- `crates/components/camel-sql/src/session.rs` (modified)

**Steps:**
1. Add `TxIo::lend(&mut self) -> Option<&mut AnyConnection>`:
   `AnyConnIo` returns its guarded connection; `DetachedIo` returns `None`;
   the scripted test backend returns `None` (unit fixtures keep their
   contract); `CheckedOutBackend::lend` DELEGATES to its inner backend.
2. Add `SqlTxSession::lend`: admission slot `try_lock` (contention -> typed
   `TransactionError::Busy { datasource }`); then, judging the phase INSIDE
   the held guard by factoring the phase machine of `begin_inner` into an
   internal `begin_locked(slot_guard)` that lend reuses (so begin never
   re-locks a held slot): (a) `Clean` -> BEGIN under the begin deadline
   (errors propagate typed); (b) `Open` (the SECOND joined step's common
   case) -> no-op, proceed on the open transaction; (c) `BeginPending`,
   `CommitInFlight`, `RollbackInFlight`, `Done`, `Detached` ->
   `TransactionError::SessionAborted`; (d) a set
   `rollback_only` flag -> typed `SessionAborted` BEFORE any I/O (the
   canonical admission rejection for further joined SQL after a DB error);
   (e) `TxIo::lend` returning `None` (scripted/Detached backends) -> a typed
   `SessionAborted`-family error, never a panic; (f) hand the
   `&mut AnyConnection` to the caller's closure; (g) on a statement DATABASE
   error mark `rollback_only` via a DROP GUARD that marks the flag unless the
   closure returned `Ok` - any error OR a dropped lend future (a Timeout EIP
   inside the block can drop the statement future mid-statement, leaving the
   phase Open with an unknown outcome) marks `rollback_only` before the slot
   releases: the guard covers everything the canonical
   rollback-only-before-pipeline rule requires and fails closed. One
   statement per lend; the slot releases on return.
3. In `SqlProducer::call`, branch BEFORE pool initialization:
   `JoinScope::current()` absent -> existing pool path unchanged. `Some` ->
   `current_block_session()` absent -> `CamelError::Transaction(JoinSessionMissing { datasource })`;
   block session datasource differs -> same typed error; baked scope differs
   -> `TransactionError::JoinScopeMismatch { datasource, expected_scope, found_scope }`;
   match -> downcast the session to `SqlTxSession` (downcast failure -> `JoinSessionMissing`)
   and run the statement through `lend` + the existing `DbHandle` helpers
   (single statements share the pool path's helpers; no bind-path change).
   For BATCH: extend `execute_batch_borrowed` with
   `enum BatchTxMode { Own, Joined }` - the pool path passes `Own` (its own
   sqlx transaction, begin/commit as today); the JOINED path passes
   `Joined`: `plan_batch_binds` planning and the item execution run straight
   on the lent `&mut AnyConnection` with NO begin/commit (the block's own
   transaction is the unit of atomicity - `execute_batch_borrowed`'s own
   `COMMIT` would commit the whole block mid-route and leave later joined
   steps in autocommit, silently breaking the canonical
   joined-batch-rollback scenario). The joined branch never initializes a
   pool.
4. Module docs record the intercept note: intercepted sends follow their
   FINAL URI (task 1.3); `DivertCopyTo` copy stages take the pool path.

**Tests:**
- `lend_on_unlent_backend_fails_typed`: `SqlTxSession` over the scripted
  backend (its `lend` returns `None`) -> `begin()` then `lend` -> a typed
  fail (no panic); the REAL lend round-trip (statement executes on the
  session's connection, row read back) rides the PG-lane fixtures (`pg_p3`,
  `pg_p6`, `route_transacted_block_commits`), which drive the real session
  through lend end to end. Command:
  `cargo test -p camel-component-sql --lib lend_on_unlent_backend_fails_typed`.
- `lend_marks_rollback_only_on_statement_db_error`: session Open, scripted
  statement fails with a database error -> `lend` -> `rollback_only` set when
  the error returns; a subsequent `begin()` returns `SessionAborted`.
  Command: `cargo test -p camel-component-sql --lib lend_marks_rollback_only_on_statement_db_error`.
- `lend_busy_when_slot_held`: slot held by a pending future -> second
  `lend` -> `TransactionError::Busy` immediately (no await). Command:
  `cargo test -p camel-component-sql --lib lend_busy_when_slot_held`.
- `joined_step_without_block_session_fails_typed`: producer with `JoinScope`
  installed but no `BlockSession` -> call -> `CamelError::Transaction(JoinSessionMissing { datasource: "pg" })`,
  pool cell still uninitialized. Command:
  `cargo test -p camel-component-sql --lib joined_step_without_block_session_fails_typed`.
- `joined_step_scope_mismatch_fails_typed`: session scope 1, baked scope 2 ->
  call -> `TransactionError::JoinScopeMismatch { datasource: "pg", expected_scope: 2,
  found_scope: 1 }`. Command:
  `cargo test -p camel-component-sql --lib joined_step_scope_mismatch_fails_typed`.
- `joined_step_behind_buffer_layer_fails_join_session_missing`: arrange: the
  producer service wrapped in `tower::buffer::Buffer` (camel-component-sql
  test scope; only camel-api is imported — no camel-core edge) whose INNER
  service installs the baked scope via the camel-api join-cell enter helper
  before calling the producer — mirroring the task 1.3 decorator placement
  (inside the layer, so the worker task sees the scope): the caller task
  holds no cells; on the buffer's worker task the inner service installs
  scope 5 around the producer call while `BlockSession` is absent there (the
  segment's body task-local does not cross the hop) -> the producer takes the
  joined branch and fails `CamelError::Transaction(JoinSessionMissing {
  datasource: "pg" })`, no write, pool untouched (the delta's buffered-layer
  scenario composed at the camel-api seam). Command:
  `cargo test -p camel-component-sql --lib joined_step_behind_buffer_layer_fails_join_session_missing`.
- `standalone_producer_pool_path_unchanged`: no join cells -> call ->
  existing producer suite green with ZERO edits to it. Command:
  `cargo test -p camel-component-sql --lib standalone_producer_pool_path_unchanged`.

**Acceptance:**
- All seven pass; full `cargo test -p camel-component-sql --lib` green with no
  edits to existing tests; clippy `-D warnings` clean.

- [x] 1.4

### Task 1.5: flip the dark assertions; the failing-first test turns green

**Files:**
- `crates/camel-core/src/lifecycle/application/commands_tests.rs` (modified)

**Steps:**
1. In `commands_tests.rs`, replace the dark lowering assertion (the
   "must lower to the dark BuilderStep::Transacted" body): KEEP the lowering
   assertion (`definition.steps()` still matches
   `[BuilderStep::Transacted { datasource: "pg", .. }]`) and ADD the compile-level pin
   (task 1.2's segment assertion reused on the lowered definition). Update
   the test comment to the new contract.
2. Run the Phase-1 route test green; record the output. (The dark-gate twin
   test was already replaced in task 1.2.)

**Tests:**
- the replaced lowering test: Command: `cargo test -p camel-core --lib registered_manager`.
- `route_transacted_block_commits` (task 1.1) now PASSES: Command: `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test route_transacted_block_commits`.

**Acceptance:**
- `route_transacted_block_commits` green: `add_route` now succeeds and the
  block executes against the host-network container (paste output);
  `cargo test -p camel-core --lib` green; the rc-ltfyp registration-seam
  suite still green unchanged.

- [x] 1.5

## Phase 2: fixtures real, docs unsoftened

### Task 2.1: P1–P3 frozen (deferred FK at commit, backend kill, cancellation cutoff)

**Files:**
- `crates/camel-test/tests/sql_transacted_test.rs` (modified)

**Steps:**
1. `pg_p1_deferred_fk_violation_at_commit`: route-level. Arrange: `t626_fk_child.pid` references
   `t626_fk_parent(id)` as `DEFERRABLE INITIALLY DEFERRED`; harness + manager
   (task 1.1 helper); route with a transacted block whose joined step inserts
   an FK-violating row -> send an exchange -> the exchange fails with the
   `23503` classification (typed `CommitFailed` naming datasource and
   constraint surfaces through the segment's finalization), zero rows persist
   in both tables, a follow-up SELECT on the pool succeeds.
2. `pg_p2_backend_killed_mid_commit_is_uncertain`: route-level. Arrange: `t626_kill` with a deferred constraint
   trigger calling `pg_terminate_backend(pg_backend_pid())`; route with a
   joined INSERT -> send -> the exchange fails with the uncertain-commit
   classification (FATAL 57P01 at COMMIT), no row persists via a fresh pool
   connection, and a later exchange on the same route succeeds on a DIFFERENT
   backend pid (`pg_backend_pid()` before/after differ).
3. `pg_p3_cancel_before_and_after_handoff`: segment-tier with the REAL `SqlTxSession` over PG (cancellation timing
   needs the segment's biased race; the route layer cannot inject it) — the
   existing `transacted_cancel_before_commit` pattern: before the driver
   handoff -> bounded rollback, no write; after an acknowledged COMMIT -> a
   stray ROLLBACK is a server-side no-op and the row survives. Both halves
   sequential in one test.
4. Each test drops its tables in arrange; reuse the suite's existing serial
   guards where DDL overlaps.

**Tests:**
- `pg_p1_deferred_fk_violation_at_commit` — Command: `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test pg_p1_deferred_fk_violation_at_commit`.
- `pg_p2_backend_killed_mid_commit_is_uncertain` — Command: `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test pg_p2_backend_killed_mid_commit_is_uncertain`.
- `pg_p3_cancel_before_and_after_handoff` — Command: `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test pg_p3_cancel_before_and_after_handoff`.

**Acceptance:**
- All three green against the host-network container (paste output); the
  existing suite fixtures still green; no edits to existing fixtures.

- [x] 2.1

### Task 2.2: P4–P6 frozen (hygiene/poisoning, acquire bound, busy slot)

**Files:**
- `crates/camel-test/tests/sql_transacted_test.rs` (modified)

**Steps:**
1. `pg_p4_rollback_hygiene_and_poisoning`: route-level with `max_connections=1`. Arrange: abandon an open
   transaction on the single pooled connection (the existing
   `abandon_open_transaction` helper) -> run a block whose joined step
   inserts and commits -> the block's row persists, the prior borrower's row
   is absent, same-backend-pid assertion across both phases (the existing
   `current_backend_pid` helper).
2. `pg_p5_acquire_timeout_bounded`: route-level. Arrange: `max_connections=1`, small acquire bound in
   the harness pool options; one exchange holds the connection -> a second
   exchange's block fails with the typed pool-exhausted error naming
   datasource, `max_connections`, and waited time, within the bound.
3. `pg_p6_try_lock_fails_fast`: unit/slot tier with the real `SqlTxSession` over PG (a concurrent join
   cannot happen at route level: parallel splits are load-rejected): hold the
   admission slot with a pending statement -> second `lend` -> typed `Busy`
   immediately; repeat a bounded number of rounds (probe P6's determinism).
4. `pg_lend_dropped_mid_statement_marks_rollback_only` (STAGE-3 obligation
   from the plan bless): real session over PG, `lend` of a `pg_sleep`
   statement under a 100 ms timeout (the future is dropped mid-statement) ->
   assert `rollback_only` is set afterwards and no row persists. Add to
   `crates/camel-test/tests/sql_transacted_test.rs`.

**Tests:**
- `pg_p4_rollback_hygiene_and_poisoning` — Command: `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test pg_p4_rollback_hygiene_and_poisoning`.
- `pg_p5_acquire_timeout_bounded` — Command: `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test pg_p5_acquire_timeout_bounded`.
- `pg_p6_try_lock_fails_fast` — Command: `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test pg_p6_try_lock_fails_fast`.
- `pg_lend_dropped_mid_statement_marks_rollback_only` - Command:
  `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test pg_lend_dropped_mid_statement_marks_rollback_only`.

**Acceptance:**
- All four green; existing fixtures untouched and green.

- [x] 2.2

### Task 2.3: the five route cases (commits, rollback, uncertain fatal, baking visible, borrowing)

**Files:**
- `crates/camel-test/tests/sql_transacted_test.rs` (modified)

**Steps:**
1. `route_transacted_block_commits` graduates from task 1.1 to the full outbox shape: two joined sql
   steps (UPDATE + INSERT), both persist, no dead-letter exchange. (If 1.1
   already authored this shape, this task extends it; the commit message says
   which.)
2. `route_transacted_block_rolls_back_all_steps`: the same route with the second joined step forced to fail -> NEITHER
   write persists, the exchange fails.
3. `route_transacted_block_commit_uncertain_is_fatal`: the backend-kill flow (task 2.1's second fixture) driven through the route error surface -> the
   exchange error carries the uncertain-commit classification and neither the
   error nor the emitted logs claim a rollback (the text must not contain
   "rolled back").
4. `route_transacted_block_bakes_join_scope`: block with an inner joined step, a sequential split whose fragment
   is a joined step, and a `direct:` callee whose target writes on the block
   datasource outside any block -> the in-block step and the fragment share
   one transaction (the SELECT observes the uncommitted INSERT; on a forced
   failure BOTH roll back) while the callee's write persists.
5. `route_transacted_block_joined_batch_atomic` (STAGE-3 obligation from the
   plan bless): marker INSERT, then a joined BATCH step that succeeds, then a
   forced-fail step -> assert ZERO rows persist in any table (the batch did
   not commit the block mid-route); success variant persists everything. Add
   to `crates/camel-test/tests/sql_transacted_test.rs`.
6. `route_transacted_block_borrows_producer_session`: `max_connections=1` route, two joined sql steps -> both run on the
   block's one connection (no deadlock, bounded completion), the second reads
   the first's uncommitted write, both persist; the session served the joins
   (a `pg_stat_activity` backend-count probe bounded to 1 while the block
   runs, or the suite's pool-stat helper).

**Tests:**
- `route_transacted_block_commits` — Command: `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test route_transacted_block_commits`.
- `route_transacted_block_rolls_back_all_steps` — Command: `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test route_transacted_block_rolls_back_all_steps`.
- `route_transacted_block_commit_uncertain_is_fatal` — Command: `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test route_transacted_block_commit_uncertain_is_fatal`.
- `route_transacted_block_bakes_join_scope` — Command: `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test route_transacted_block_bakes_join_scope`.
- `route_transacted_block_joined_batch_atomic` — Command:
  `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test route_transacted_block_joined_batch_atomic`.
- `route_transacted_block_borrows_producer_session` — Command: `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test route_transacted_block_borrows_producer_session`.

**Acceptance:**
- All six green; the whole `crates/camel-test/tests/sql_transacted_test.rs` suite green in one run under
  `SQLTRANS_PG_URL`; no existing fixture modified.

- [x] 2.3

### Task 2.4: ADR-0101 unsoftened; docs stop saying dark; lane verified

**Files:**
- `docs/adr/0101-transacted-block-surface.md` (modified)
- `docs/src/sql-transactions.md` (modified)
- `CONTEXT-MAP.md` (modified)
- `crates/camel-core/src/context.rs` (modified: stale dark-gate/backstop doc wording ~:733-739)
- `crates/camel-core/src/lifecycle/application/route_definition.rs` (modified: stale backstop wording ~:449)
- `crates/camel-bundles/src/lib.rs` (modified: stale backstop wording ~:463-467)

**Steps:**
1. ADR-0101 §h: the S1 paragraph's forward-looking clauses updated to the
   landed state — the `JoinSessionMissing` backstop is REMOVED by the
   executor slice (bd `rc-ggo3d`); a block on a managed datasource lowers to a
   running segment at route compile; runtime behavior CHANGES (the block
   executes). The DARK wording for the route model moves to past tense
   ("shipped dark in S1; the executor slice wired it"). Decision content
   stays intact — unsoftening, not a rewrite.
2. `docs/src/sql-transactions.md`: the Status section ("execution does not",
   the backstop sentence, "the executor slice is pending") rewritten to the
   landed status; "What exists after slice 1" ("All of it is dark") rewritten
   to the executed state with the fixture names; slice-2 items become landed
   wording; the operational-note section fills in what slice 2 owns (hygiene,
   detach, timeouts, PgBouncer guidance, citing ADR-0101 sections).
3. `CONTEXT-MAP.md` entry "transacted block" (~line 249): drop "fails closed
   at route-add with JoinSessionMissing until the executor slice lands";
   state the block lowers to a running segment (executor slice bd `rc-ggo3d`)
   and cite the 604d commit classes.
4. Stale code-comment sweep: update the dark-gate/backstop wording left in
   code docs (`context.rs`, `route_definition.rs`, `camel-bundles/lib.rs`)
   to the landed state; check:
   `grep -rn "backstop" crates/camel-core/src/context.rs crates/camel-core/src/lifecycle/application/route_definition.rs crates/camel-bundles/src/lib.rs | grep -i transaction`
   and
   `grep -rn "until the executor" crates/camel-core/src crates/camel-bundles/src`
   -> assert zero hits for each (paste output).
5. Lane verification (no edits unless the sweep fails): `scripts/gates-lanes-test.sh` exits 0;
   the `crates/camel-test/tests/sql_transacted_test.rs` docker row and the camel-core/camel-component-sql local trigger
   rows still resolve. If the sweep reports a missing lane for a touched
   crate, add ONLY the missing row.

**Tests:**
- `docs_stop_saying_dark`: run
  `grep -rn "executor slice is pending" docs/src/sql-transactions.md CONTEXT-MAP.md docs/adr/0101-transacted-block-surface.md; grep -rn "fails closed at route-add" CONTEXT-MAP.md; grep -n "All of it is dark" docs/src/sql-transactions.md`
  -> assert zero hits for each (paste output).
- `scripts/gates-lanes-test.sh` exits 0.

**Acceptance:**
- The grep checks return zero hits; `scripts/gates-lanes-test.sh` exits 0;
  `bash scripts/gates-local.sh` exits 0; `.review.json` is committed inside
  `openspec/changes/sql-transacted-executor/` when the holistic review
  lands; if `mdbook` is
  available, `cd docs && mdbook test` runs (docs/ changed is a CI gate) —
  otherwise record "doc-guide-test deferred to CI" in the task report.

- [x] 2.4
