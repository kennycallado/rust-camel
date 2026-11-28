# Tasks: transacted-review-minors

Single-phase change: no `## Phase N` headings (design.md declares no phases).

All commands run from `/home/shared/rust-camel-worktrees/transacted-review-minors`
with `CARGO_TARGET_DIR=/home/shared/tmp/transacted-review-minors/target` and
`TMPDIR=/home/shared/tmp/transacted-review-minors`. Never build in main.

Source requirements: bd `rc-ncnix` / mission order finding 1, 2, 3 (there are
no spec deltas; `skip_specs: true`). Each task cites its finding.

## camel-core

### Task 1.1: Fold both session/manager double pairs into `crate::test_support` (finding 1)

**Files:**
- `crates/camel-core/src/registry.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs` (modified)
- `crates/camel-core/src/lifecycle/application/commands_tests.rs` (modified)

**Steps:**
1. In `#[cfg(test)] mod test_support` (`registry.rs:171`), update the module doc: it now holds the registry/walk manager AND the session/manager doubles; keep the sentence that `FakeTransactionManager::open_session` panics by design for the dark registry/walk slice.
2. Add `pub(crate) struct FakeTransactionSession { datasource: String, rollback_only: std::sync::atomic::AtomicBool }` with `pub(crate) fn new(datasource: impl Into<String>) -> Self`.
3. Implement `camel_api::transaction::TransactionSession` for it: `datasource()` → `&self.datasource`; `state()` → `TransactionState::Active`; `begin()` → `Box::pin(std::future::ready(Ok(())))`; `set_rollback_only()` stores `true` with `Ordering::Relaxed`; `is_rollback_only()` loads with `Ordering::Relaxed`; `commit()` → ready `Ok(TransactionOutcome::Committed)`; `rollback()` → ready `Ok(TransactionOutcome::RolledBack)`.
4. Add `pub(crate) struct FixedSessionManager { datasource: String, session: Arc<dyn camel_api::transaction::TransactionSession> }` with `pub(crate) fn new(session: Arc<dyn camel_api::transaction::TransactionSession>) -> Self` that stores `session.datasource().to_owned()` in `datasource` and the Arc in `session` (the manager keeps its own copy; it cannot borrow through the Arc in `datasource()`).
5. Implement `camel_api::transaction::TransactionManager` for it: `datasource()` → `&self.datasource`; `acquire_deadline()` → `Duration::from_secs(5)`; `open_session()` clones the Arc and returns `Box::pin(std::future::ready(Ok(session)))`.
6. In `route_controller_tests.rs`, delete `BlockSessionDouble` and `BlockManagerDouble` with their doc comments. In `transacted_block_lowers_to_running_segment` (`:6878`) construct `let session: Arc<dyn camel_api::transaction::TransactionSession> = Arc::new(crate::test_support::FakeTransactionSession::new("pg"));` and `let manager = crate::test_support::FixedSessionManager::new(Arc::clone(&session));`. Keep `managers.register("pg", Arc::new(manager))`, the spy body, and every assertion unchanged.
7. In `commands_tests.rs`, delete `PinSession` and `PinManager` from the compile-pin block of `registered_manager_and_catalog_url_pass_the_walk` (`:1234`, block starts `:1308`). Construct the same shared pair (`FakeTransactionSession::new("pg")`, `FixedSessionManager::new(Arc::clone(&session))`) and keep `SpyEndpoint`, `SpyComponent`, the registration and every assertion unchanged.
8. Do not touch `StubTxSession` (`join_scope_baked.rs`), `FakeSession` or `LeaseSession` (`transacted_segment.rs`): their scripts differ and the finding does not name them.
9. Run `cargo fmt --all` then the task's Tests commands.

**Tests:** (executable spec — name, setup, action, assert, command, expected)
- `transacted_block_lowers_to_running_segment`
  - setup: `FakeTransactionSession::new("pg")` pinned by `FixedSessionManager::new`, registered as "pg".
  - action: compile a `BuilderStep::Transacted` block and run the compiled segment twice.
  - assert: both runs `PipelineOutcome::Completed`; body sees datasource "pg"; `Arc::ptr_eq(running.session(), spy_session)` holds; the recorded scope id is identical across runs.
  - command: `cargo test -p camel-core --lib transacted_block_lowers_to_running_segment`
  - expected: green before and after (the consolidation must change no assertion).
- `registered_manager_and_catalog_url_pass_the_walk`
  - setup: the shared double pair registered as "pg"; `SpyComponent` vending the `sql:` spy endpoint.
  - action: lower the canonical spec to a definition, compile it, run the segment twice.
  - assert: both runs complete; two observations, both "pg"; stable scope id; `Arc::ptr_eq` to the manager's session.
  - command: `cargo test -p camel-core --lib registered_manager_and_catalog_url_pass_the_walk`
  - expected: green before and after.
- No new test is added: these two already pin the folded doubles' contract (identity, datasource, state, finalize outcomes, stable scope).

**Acceptance:**
- `rg -n "BlockSessionDouble|BlockManagerDouble|PinSession|PinManager" crates/camel-core/src` prints nothing (exit 1).
- `cargo test -p camel-core --lib` exits 0.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- `git diff --name-only` lists exactly the three files above for this task.
- `FakeTransactionManager::open_session` still panics (`rg -n 'must never open a transaction session' crates/camel-core/src/registry.rs` still hits).

- [x] 1.1

## camel-component-sql

### Task 1.2: Type the begin-slot borrow in `begin_locked` (finding 2)

**Files:**
- `crates/components/camel-sql/src/session.rs` (modified)

**Steps:**
1. In `SqlTxSession::begin_locked` (`:707`), after the `BeginPending` store and the deadline computation, insert `let io: &mut dyn TxIo = &mut ***slot;` on its own line.
2. Change the match scrutinee from `run_statement(&mut ***slot, SQL_BEGIN, deadline, self.timer.as_ref()).await` to `run_statement(io, SQL_BEGIN, deadline, self.timer.as_ref()).await`. Keep every match arm, `detach_slot(slot)` call and error value identical.
3. Leave `commit_inner` (`run_statement(&mut **slot, …)`) and `detach_slot`'s `&mut **slot` untouched: they hold the guard by value and need one fewer deref.
4. Run the task's Tests commands.

**Tests:** (existing tests exercise the phase machine through `begin_locked`; no new test)
- `begin_is_idempotent_when_open`
  - setup: a session double already `Open`.
  - action: call `begin()`.
  - assert: returns `Ok(())`, no second BEGIN.
  - command: `cargo test -p camel-component-sql begin_is_idempotent_when_open`
  - expected: green before and after.
- `begin_from_non_clean_phases_is_aborted`
  - setup: a session in a non-Clean/non-Open phase.
  - action: call `begin()`.
  - assert: typed `SessionAborted`, no SQL.
  - command: `cargo test -p camel-component-sql begin_from_non_clean_phases_is_aborted`
  - expected: green before and after.
- `begin_racing_detach_never_overwrites_detached`
  - setup: the begin/detach race fixture.
  - action: drive the race.
  - assert: `Detached` stays terminal, no overwrite.
  - command: `cargo test -p camel-component-sql begin_racing_detach_never_overwrites_detached`
  - expected: green before and after.

**Acceptance:**
- `rg -n '&mut \*\*\*slot' crates/components/camel-sql/src/session.rs` prints nothing (exit 1).
- `cargo test -p camel-component-sql` exits 0.
- `cargo clippy -p camel-component-sql --all-targets -- -D warnings` exits 0.
- `git diff` in `session.rs` shows only the new binding line plus the one changed argument (no arm or signature edit).

- [x] 1.2

### Task 1.3: Document the joined-batch lend-before-validate asymmetry (finding 3)

**Files:**
- `crates/components/camel-sql/src/producer.rs` (modified — comment only)

**Steps:**
1. In `run_joined_statement`, in the `if config.batch` branch immediately above `let mut guard = session.lend().await…` (`:1146`), add exactly one sentence as a comment:
   `// Lend-before-validate asymmetry (rc-ncnix, accepted at the mission-626 review): a caught malformed joined-batch body marks the session rollback-only and dooms the block, while the single path validates before its lend and leaves the block free to commit — do not reorder without a behaviour-changing spec delta.`
2. Change no code: the lend stays before `execute_batch_borrowed`, and single-statement `resolve_single_prepared` stays before its lend.
3. Do not say the batch body is validated "after the BEGIN": BEGIN is sent only on the first joined step, as part of the lend.

**Tests:** (no behaviour change; the existing joined-batch and single-statement tests must stay green)
- Joined-batch and single-statement producer cases in the crate suite: `cargo test -p camel-component-sql`.
- `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering` (the lane row declared for camel-component-sql) exercises the lend/acknowledge path.
- expected: green before and after; the change is a comment.

**Acceptance:**
- The comment appears exactly once in `producer.rs` and mentions `rc-ncnix`, the doomed-block difference, and "do not reorder".
- `git diff -- crates/components/camel-sql/src/producer.rs` contains only added comment lines (no code line added, removed or moved).
- `cargo test -p camel-component-sql` exits 0.

- [x] 1.3

## Close

### Task 1.4: Run the mission gate table and record exit codes

**Files:**
- none in the repo (exit codes go into the park report)

**Steps:**
1. Run every gate in design.md "## Gate table (mission 648)" from the worktree with `CARGO_TARGET_DIR` and `TMPDIR` set. Record each exit code.
2. Run the sweep as a transient unit that captures its own exit code:
   `systemd-run --user --unit=gates-transacted-review-minors --collect --working-directory=/home/shared/rust-camel-worktrees/transacted-review-minors --setenv=PATH="$PATH" --setenv=CARGO_TARGET_DIR=/home/shared/tmp/transacted-review-minors/target --setenv=TMPDIR=/home/shared/tmp/transacted-review-minors -- bash -c 'bash scripts/gates-local.sh > /home/shared/tmp/transacted-review-minors/gates.log 2>&1; echo $? > /home/shared/tmp/transacted-review-minors/gates.exit'`.
   Poll `systemctl --user is-active gates-transacted-review-minors` inside this turn until inactive; read `gates.exit` and the tail of `gates.log`. Never leave a detached sweep.
3. Enumerate every AGENTS.md gate plus the conductor additions (build, workspace --lib, boundary test) and mark each run / N/A / pre-existing-with-bd-id. `lint-commits` skipped (fetches `origin/main`); `doc-guide-test`/`cargo-audit`/`audit`/Docker lanes recorded as deferred-to-CI.
4. `du -sh /home/shared/tmp/transacted-review-minors/target` must stay under 25 G.

**Tests:** each command's exit status is the assertion; a failure touching this change loops back to its task.

**Acceptance:**
- Every gate exits 0, is N/A with a reason, or is a pre-existing failure verified on `main` and recorded with a bd id.
- `gates.exit` exists, contains 0, and `gates.log` shows the lane phase for the touched crates.
- Target dir under 25 G; no systemd unit left running.

- [x] 1.4

### Task 1.5: Commit, holistic review, park

**Files:**
- `openspec/changes/transacted-review-minors/.review.json` (new)

**Steps:**
1. `git add -A` and commit the implementation (one commit, conventional subject).
2. Dispatch `@experts/e_opus` WITHOUT task_id for the holistic review of the complete diff against the blessed spec/design/tasks; write its verdict, session id, implementation sha and `family_separation` note into `.review.json`.
3. Commit `.review.json`.
4. Write the park to `/home/kenny/dev/rust-camel/.opencode/fleet/inbox/transacted-review-minors-parked.json`: commits, gate table, double inventory (before → after), finding 3's disposition, substitution notes, deferred-to-CI.
5. Do not merge, push, tag or archive.

**Tests:** the holistic review verdict is the assertion: APPROVE or APPROVE-WITH-FINDINGS (findings resolved or recorded as non-blocking). A REJECT loops back to the affected task.

**Acceptance:**
- `.review.json` exists with verdict, reviewer, session, impl commit and the family-separation note.
- Worktree clean; park JSON exists at the absolute path; `bd` issue still in progress (closed only after merge by the master).
- No `git push`, `git tag`, `git merge`, or `openspec archive` was run.

- [x] 1.5
