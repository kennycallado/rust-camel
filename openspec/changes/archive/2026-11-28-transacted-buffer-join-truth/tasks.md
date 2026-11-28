# Tasks: transacted-buffer-join-truth

Single phase: correct the false Buffer narrowing (comments + tests) and keep
the mission-644 probe as the regression guard. No runtime behavior changes, no
loader rejection, no layer API. The spec delta was authored and blessed in
STAGE 1; both tasks below are comment/test work.

Reference for every before/after quote: the park must show the exact old and
new text. The canonical spec's unaffected scenarios are not edited.

## camel-core

### Task 1.1: Correct the join_scope_baked Buffer-hop explanation and land the regression guard

**Files:**
- `openspec/changes/transacted-buffer-join-truth/proposal.md` (modified — one-sentence count fix, non-binding blessing nit)
- `crates/camel-core/src/lifecycle/adapters/join_scope_baked.rs` (modified)

**Steps:**
1. Proposal nit: in `proposal.md` "Why", replace
   `Three repository sites carry the false premise.` with
   `Three comment sites plus the misleading unit test carry the false premise; a fourth comment site (the module doc of join_scope_baked.rs) was found while editing and is reported and parked, not rewritten.`
   Keep the following sentence (`One is a unit test ...`) unchanged.
2. In `crates/camel-core/src/lifecycle/adapters/join_scope_baked.rs`, replace the
   doc comment of `joined_sql_step_behind_buffer_layer_still_baked` (old text
   says the worker "calls the baked producer on its own task, and the scope
   install happens THERE") with:
   `/// The wrapper travels with the producer, not with the route task: a`
   `/// tower::buffer::Buffer worker runs the wrapper's synchronous call on its`
   `/// own task but returns the inner response future to the caller, which`
   `/// polls it. JoinScope::set installs the scope while the future is polled,`
   `/// so the scope lands on the caller task. The recorded scope proves the`
   `/// wrapper travelled with the producer across the layer, not that the`
   `/// worker polled it.`
3. Replace that test's inline comment (old: "Buffer hands the call to its
   worker task: the spy future is polled there, so the recorded scope proves
   the wrapper crossed the task hop with the producer.") with:
   `// Buffer's worker only runs the synchronous call and hands the response`
   `// future back; the spy future is polled on the caller task, so the`
   `// recorded scope proves the wrapper travelled with the producer.`
4. Replace its assertion message (`"the buffer worker task must land inside the
   baked scope"`) with
   `"the polling task must land inside the baked scope (the wrapper travelled with the producer)"`.
5. Add the mission-644 probe as `buffered_layer_inside_a_block_joins_the_session`
   directly after that test, adapting only the doc comment (old text calls it a
   "probe for bd rc-jrs8u (mission 644)"; new text: "Regression guard for the
   task-local contract behind tower::buffer::Buffer: the worker returns the
   inner response future to the caller, so the caller's poll holds both the
   baked JoinScope and the block session and the joined branch is taken.").
   Keep the probe body verbatim in structure: inner `use camel_api::LayerFactory;`
   and `use camel_api::transaction::join::current_block_session;`;
   `Cells = Arc<Mutex<Vec<(Option<u64>, bool)>>>`; `CellsEndpoint` recording
   `(JoinScope::current().map(JoinScope::get), current_block_session().is_some())`;
   `CellsComponent` with scheme `"sql"`; `StubManager` implementing
   `TransactionManager` with `open_session` panicking and a 1 s acquire
   deadline; `#[tokio::test(flavor = "multi_thread", worker_threads = 2)]`;
   `BuilderStep::LayeredTo { uri: "sql:select 1?datasource=pg&transactionMode=Managed", factory: LayerFactory::new(tower::buffer::BufferLayer::new(4)) }`;
   assert `walk_transacted_block` accepts it, `build_registry().compile_step`
   yields `CompiledStep::Process`, run inside
   `BlockSession::new("pg", JoinScope::new(5), Arc::new(StubTxSession))`, and
   assert the recorded cells are `vec![(Some(5), true)]`.
6. Do NOT touch the module doc lines 22-25: the mission requires that extra
   site to be listed and parked, not rewritten.

**Tests:** (executable spec — name, arrange, act, assert)
- `buffered_layer_inside_a_block_joins_the_session`:
  arrange the cells component + fixture from step 5, ctx with
  `Some(("pg".into(), JoinScope::new(5)))`; act walk the `Transacted` step,
  compile the `LayeredTo`, then `ServiceExt::oneshot` inside
  `BlockSession::enter` on a multi-thread runtime; assert the mutex-held cells
  equal `vec![(Some(5), true)]`.
  Command: `cargo test -p camel-core --lib buffered_layer_inside_a_block_joins_the_session`.
  Expected: PASS — the behavior is already correct; this is the regression
  guard, not a failing-first reproduction.
- `joined_sql_step_behind_buffer_layer_still_baked`:
  the existing spy fixture, buffered compiled step polled inside
  `BlockSession::new("pg", JoinScope::new(5), ..)`; assert `spy.observed() ==
  vec![Some(5)]`; the corrected comments must agree with the assertion.
  Command: `cargo test -p camel-core --lib joined_sql_step_behind_buffer_layer_still_baked`.
  Expected: PASS (unchanged behavior, corrected explanation).

**Acceptance:**
- Both commands above exit 0.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- `rg -n "worker task|polled there|happens there" crates/camel-core/src/lifecycle/adapters/join_scope_baked.rs` returns exactly three hits: the parked module-doc lines 24 and 25, and line 72's true `Clone` doc (`handoffs to worker tasks`). No hit may remain in the corrected test region.
- The module doc lines 22-25 are untouched:
  `diff <(git show HEAD:crates/camel-core/src/lifecycle/adapters/join_scope_baked.rs | sed -n 1,40p) <(sed -n 1,40p crates/camel-core/src/lifecycle/adapters/join_scope_baked.rs)`
  prints nothing.

- [x] 1.1

## camel-sql

### Task 1.2: Correct the producer comments and pin the buffered join at the producer seam

**Files:**
- `crates/components/camel-sql/src/producer.rs` (modified)

**Steps:**
1. Replace the `run_joined_statement` guard comment (old: "The segment's body
   task-local does not cross layer hops: a joined step polled outside the block
   body (the buffered-layer scenario) fails typed instead of auto-committing.")
   with:
   `// The block session is task-local and is installed by whichever task polls`
   `// the step. A tower::buffer::Buffer layer is safe: its worker only runs the`
   `// synchronous call and returns the response future to the caller, so a`
   `// buffered joined step is still polled inside the block's session scope.`
   `// A genuinely task-spawning layer (none in-tree) would lose the session;`
   `// fail typed below instead of auto-committing.`
2. Replace the `BakedScopeFive` doc (old: "the wrapper runs INSIDE the layer, so
   the buffer's worker task — which carries no task-locals of its own — sees
   the scope through JoinScope::set.") with:
   `/// Producer wrapper that installs the baked scope around the inner call
   /// (the task 1.3 decorator shape). JoinScope::set installs the scope while
   /// the returned future is polled, so the install lands on the task that
   /// polls the buffer's response future — the caller.`
3. Rename `joined_step_behind_buffer_layer_fails_join_session_missing` to
   `baked_scope_is_present_without_a_block_session`. Replace its doc with:
   `/// No block session exists on any task: the wrapper's baked scope still
   /// travels with the producer across the Buffer hop, so the producer enters
   /// the joined branch and returns the exact missing-session error. A
   /// producer that read the scope in `call()` (on the worker, before the
   /// install) would surface ManagedOutsideBlock instead. No write, no pool.`
   Replace the inline comment (old: "The caller task holds no join cells; the
   scope lands on the buffer's worker task only.") with:
   `// No block session exists anywhere; the wrapper's baked scope is installed`
   `// while the caller polls the buffered future, so the producer reaches the`
   `// joined branch's missing-session guard.`
   Add `let pool = Arc::clone(&producer.pool);` before the `Buffer::new` call
   (the producer moves into the buffer) and, after the `JoinSessionMissing`
   match, assert
   `assert!(pool.get().is_none(), "the joined branch must not initialize the pool");`.
   Keep the rest of the body: downcast the BoxError to `CamelError`, match
   `Transaction(JoinSessionMissing { datasource })`, assert `"pg"`.
4. Rename `joined_step_without_block_session_fails_typed` to
   `missing_block_session_still_fails_closed`. Keep its doc (it is the
   defence-in-depth pin) and body unchanged: `JoinScope::new(7).set(producer.call(..))`
   with no `BlockSession`, exact `JoinSessionMissing { datasource: "pg" }`, and
   `producer.pool.get().is_none()`.
5. Add `buffered_layer_join_does_not_emit_join_session_missing` directly after
   `baked_scope_is_present_without_a_block_session`:
   `let producer = joined_step_producer("join-buffered-in-block-route");`
   `let pool = Arc::clone(&producer.pool);`
   `let buffered = tower::buffer::Buffer::new(BakedScopeFive { inner: producer }, 16);`
   `let block = BlockSession::new("pg", JoinScope::new(5), noop_block_session());`
   `let result = block.enter(buffered.oneshot(Exchange::new(Message::default()))).await;`
   Then: unwrap the `Err` (panic if `Ok`), downcast the `BoxError` to
   `CamelError`, match `CamelError::Transaction(TransactionError::RollbackUncertain { datasource })`
   and assert `datasource == "pg"`; panic with
   `"expected RollbackUncertain from the joined BEGIN, got {other}"` otherwise.
   Assert `pool.get().is_none()`. Add a comment that the noop backend's lazy
   BEGIN returns `TxIoFailure::Lost`, so `RollbackUncertain` proves the join
   guards (datasource + scope) passed; `JoinSessionMissing` and
   `JoinScopeMismatch` would be different variants.
6. Run the tests below; fix only failures caused by names/imports, not by
   changing the intended assertions.

**Tests:** (executable spec — name, arrange, act, assert)
- `buffered_layer_join_does_not_emit_join_session_missing`:
  arrange producer + `Buffer(BakedScopeFive)`, block session scope 5 /
  datasource `pg` over `noop_block_session()`; act one buffered `oneshot`
  inside `block.enter`; assert the error downcasts to
  `CamelError::Transaction(TransactionError::RollbackUncertain { datasource: "pg" })`
  and the saved pool cell is empty.
  Command: `cargo test -p camel-component-sql buffered_layer_join_does_not_emit_join_session_missing`.
  Expected: PASS after step 5; the assertion fails if the error is
  `JoinSessionMissing`, `JoinScopeMismatch`, or `ManagedOutsideBlock`.
- `baked_scope_is_present_without_a_block_session`:
  arrange buffered `BakedScopeFive(producer)` with NO `BlockSession`; act
  `oneshot`; assert the typed error is exactly
  `JoinSessionMissing { datasource: "pg" }` (not `ManagedOutsideBlock`) and the
  producer pool is empty.
  Command: `cargo test -p camel-component-sql baked_scope_is_present_without_a_block_session`.
  Expected: PASS.
- `missing_block_session_still_fails_closed`:
  arrange plain producer, baked scope 7 via `JoinScope::new(7).set(..)`, no
  block session; act call; assert `JoinSessionMissing { datasource: "pg" }` and
  no pool init.
  Command: `cargo test -p camel-component-sql missing_block_session_still_fails_closed`.
  Expected: PASS.
- `joined_step_scope_mismatch_fails_typed` (existing, must stay green):
  block scope 1 vs baked scope 2 → `JoinScopeMismatch`.
  Command: `cargo test -p camel-component-sql joined_step_scope_mismatch_fails_typed`.
  Expected: PASS.

**Acceptance:**
- `cargo test -p camel-component-sql` exits 0.
- `rg -n "joined_step_behind_buffer_layer_fails_join_session_missing|joined_step_without_block_session_fails_typed" crates/components/camel-sql/src/producer.rs` returns no hits.
- `rg -n "worker task|does not cross|polled there" crates/components/camel-sql/src/producer.rs` returns no hits.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-sql --all-targets -- -D warnings` exits 0.

- [x] 1.2

## Verification

### Task 1.3: Run the mission verification sweep and return the exit-code table

**Files:**
- none (verification task; the evidence table is returned in the task result and feeds the mission park)

**Steps:**
1. From the worktree, run each command below separately and record its exit
   code. Do not aggregate them into one shell line; a failure must name the
   gate that failed.
2. `openspec validate transacted-buffer-join-truth --type change --json` must
   report `valid: true`.
3. Return the table of `command → exit code` plus the names of the four
   prescribed tests observed in the test output.

**Tests:** (verification commands — command, expected)
- `cargo fmt --check --all` → exit 0.
- `cargo build --workspace` → exit 0.
- `cargo clippy --workspace --all-features --exclude camel-cli --exclude camel-component-kafka --exclude security-keycloak --exclude security-wasm-policy --all-targets -- -D warnings` → exit 0.
- `cargo clippy -p camel-component-kafka --all-targets -- -D warnings` → exit 0.
- `cargo clippy -p camel-cli -- -D warnings` → exit 0.
- `cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec --all-targets -- -D warnings` → exit 0.
- `cargo test -p camel-component-sql` → exit 0.
- `cargo test -p camel-core --lib` → exit 0.
- `cargo test --workspace --lib` → exit 0.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` → exit 0.
- `bash scripts/gates-local.sh` → exit 0; run it as a transient
  `systemd-run --user --unit=gates-transacted-buffer-join-truth --collect`
  unit and poll it inside the same turn until it exits.
- `openspec validate transacted-buffer-join-truth --type change --json` →
  `valid: true`.

**Acceptance:**
- Every command above exits 0 (or is explicitly reported as N/A with the
  reason; no silent skips).
- The four prescribed test names appear in the outputs:
  `buffered_layer_inside_a_block_joins_the_session`,
  `buffered_layer_join_does_not_emit_join_session_missing`,
  `baked_scope_is_present_without_a_block_session`,
  `missing_block_session_still_fails_closed`.
- The exit-code table and observed test names are returned for the park.

- [x] 1.3
