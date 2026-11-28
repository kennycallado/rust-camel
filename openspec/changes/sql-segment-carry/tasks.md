# Tasks: sql-segment-carry

Single phase: wire the typed carry into the transacted segment, update the
precedence table, and replace the log-scrape fixture. Slice 1 (`camel-api`
`CamelError::WithCleanup`) is already on `main` at `8641df9d8`; no task here
touches `camel-api`, `camel-sql`, `PipelineOutcome`, or dependencies.

## camel-core

### Task 1.1: Report `WithCleanup` on the `(Some(p), Err(u))` row and replace the log-scrape fixture

**Files:**
- `crates/camel-core/src/transacted_segment.rs` (modified)

**Steps:**
1. In `finalize`'s `match (primary, r)` block, replace the `(Some(p), Err(u))`
   arm body with
   `PipelineOutcome::Failed(p.with_cleanup(u, TransactionOutcome::Detached))`.
   Keep the existing `tracing::warn!` immediately above the return as
   observability (log text unchanged: `"transacted block cleanup was not
   acknowledged; the primary error stands"`). Delete the arm comment saying
   `CamelError` carries no cleanup field and replace it with a one-line comment:
   the typed carry is the outcome; the warn is observability only.
2. Update the module doc-comment bullet "Cleanup context." (currently
   `transacted_segment.rs:48-53`): the `(Some(p), Err(u))` row reports
   `p.with_cleanup(u, TransactionOutcome::Detached)`; the primary stays the
   `#[source]` and classification delegates to it; the `warn!` is observability
   and no longer the carrier; the `(None, Err(u))` row reports `u` itself.
3. Delete `use camel_component_api::test_support::log_capture;` (line 532) and
   the `ensure_global_tracing_default` helper (lines 539-554): the only fixture
   using them is replaced in step 5.
4. Add test helpers used by both tasks:
   `fn rollback_uncertain() -> TransactionError` returning
   `TransactionError::RollbackUncertain { datasource: DS.to_owned() }`, and make
   the existing `uncertain()` return `Err(rollback_uncertain())` (same scripted
   value, one construction site);
   `fn failed(outcome: PipelineOutcome) -> CamelError` that panics unless the
   outcome is `PipelineOutcome::Failed(e)` and returns `e`;
   `fn expect_timeout(e: &CamelError, min_elapsed_ms: u64)` that matches
   `tx_err(e.primary())` as `TransactionError::Timeout { datasource, elapsed_ms }`,
   asserts `datasource == DS` and `*elapsed_ms >= min_elapsed_ms`;
   `fn expect_processor(e: &CamelError)` that matches `e.primary()` as
   `CamelError::ProcessorError(m)` and asserts `m == "body failed"`;
   `fn assert_cleanup(e: &CamelError, expected: &TransactionError)` asserting
   `e.cleanup()` is `Some((expected, TransactionOutcome::Detached))`, and
   `fn assert_no_cleanup(e: &CamelError)` asserting `e.cleanup().is_none()`.
   In the same step, route the existing primary helpers through the carry's
   accessor so the task leaves a green test module: `tx_err` (line 846) matches
   `e.primary()` instead of `e` (keep the panic message);
   `assert_failed_timeout` (line 853) becomes
   `let e = failed(outcome); expect_timeout(&e, min_elapsed_ms);`;
   `assert_failed_processor` (line 879) becomes
   `let e = failed(outcome); expect_processor(&e);`;
   `assert_failed_tx` (line 872) becomes
   `let e = failed(outcome); assert_eq!(tx_err(&e), expected); assert_no_cleanup(&e);`
   (the added `assert_no_cleanup` keeps the looser `primary()` routing from
   accepting a wrapped error where a bare one is required).
5. Delete the fixture `transacted_stalled_rollback_logs_cleanup_context`
   (lines 1174-1206) and add the four fixtures below. No fixture in this module
   may use `log_capture` after the deletion.

**Tests:** (executable spec — name, arrange, act, assert)
- `stalled_block_reports_with_cleanup_carry`:
  arrange `FakeSession::new(TransactionState::Active, committed(), uncertain())`,
  `BodyScript::Fail`, block timeout 1 s; act
  `segment.run(Exchange::new(Message::new("m"))).await`; assert the outcome is
  `PipelineOutcome::Failed(CamelError::WithCleanup { .. })`, then
  `let e = failed(outcome); expect_processor(&e); assert_cleanup(&e, &rollback_uncertain());`
  and `session.calls()` is exactly `["rollback"]`.
  Command: `cargo test -p camel-core --lib stalled_block_reports_with_cleanup_carry`.
  Expected before the wiring: FAIL (`cleanup()` is `None` on the bare primary).
- `with_cleanup_carries_timeout_primary_and_rollback_uncertain`:
  arrange `FakeSession::new(Active, committed(), uncertain())`,
  `BodyScript::Hang`, block timeout 30 ms; act run; then
  `let e = failed(outcome); expect_timeout(&e, 30); assert_cleanup(&e, &rollback_uncertain());`,
  assert `e.variant_name() == "Transaction"` and
  `e.classify() == e.primary().classify()`, and `calls() == ["rollback"]`.
  Command: `cargo test -p camel-core --lib with_cleanup_carries_timeout_primary_and_rollback_uncertain`.
  Expected before the wiring: FAIL.
- `cleanup_without_primary_reports_the_error_itself`:
  arrange `FakeSession::new(TransactionState::Fresh, committed(), uncertain())`,
  `BodyScript::Complete("ok")`, block timeout 1 s; act run; then
  `let e = failed(outcome);` assert `matches!(e, CamelError::Transaction(_))`,
  `assert_eq!(tx_err(&e), &rollback_uncertain())` (the cleanup error IS the
  reported error), `assert_no_cleanup(&e)`, and `calls() == ["rollback"]`.
  Command: `cargo test -p camel-core --lib cleanup_without_primary_reports_the_error_itself`.
  Expected before the wiring: PASS (defensive precondition already holds; this
  is the regression guard for "never construct a carry without a primary").
- `no_finalization_uncertainty_is_log_only`:
  arrange the same session/body/timeout as
  `with_cleanup_carries_timeout_primary_and_rollback_uncertain`, but WITHOUT
  `log_capture` or any tracing subscriber; act run; pattern-match the outcome
  inline as `let PipelineOutcome::Failed(e) = outcome else { panic!("expected Failed, got {outcome:?}"); };`
  (the seed's F4b wording) and assert `e.cleanup().is_some()`.
  Command: `cargo test -p camel-core --lib no_finalization_uncertainty_is_log_only`.
  Expected before the wiring: FAIL (the uncertainty is only in the log).

**Acceptance:**
- `cargo test -p camel-core --lib` passes the four fixtures above.
- `rg -n "log_capture|transacted_stalled_rollback_logs_cleanup_context" crates/camel-core/src/transacted_segment.rs` returns nothing.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- The `warn!` callsite still exists with its original message.

- [x] 1.1

### Task 1.2: Precedence-table cells assert the carry; add the per-cell loss guard

**Files:**
- `crates/camel-core/src/transacted_segment.rs` (modified — `#[cfg(test)]` module)

**Steps:**
1. In `transacted_fresh_rollback_precedence`: the first `(Some(p), Err(u))` cell
   (lines 946-955) becomes
   `let e = failed(outcome); expect_timeout(&e, 30); assert_cleanup(&e, &rollback_uncertain());`;
   the second cell (lines 972-981) becomes
   `let e = failed(outcome); expect_processor(&e); assert_cleanup(&e, &rollback_uncertain());`.
   Delete the now-wrong comment "cleanup carried in the log" and any reference
   to a log carrier. Leave every other cell and its call assertion unchanged.
   (`failed`, `expect_timeout`, `expect_processor`, `assert_cleanup`,
   `assert_no_cleanup`, `rollback_uncertain` and the `primary()`-routed
   `tx_err`/`assert_failed_*` helpers were added in Task 1.1.)
2. Add `every_precedence_cell_keeps_or_carries_its_cleanup` covering every
   rollback-table cell plus the extra `(Some, Err)` primary shapes, exactly as
   listed below. Every carry cell is written
   `let e = failed(outcome);` then the cell's `expect_timeout(&e, min_elapsed)`
   or `expect_processor(&e)` (or primary-specific assertion), then
   `assert_cleanup(&e, &rollback_uncertain());`. Every `Ok` cell ends with
   `assert_no_cleanup(&e)` (the `(None, Ok)` cell has no error and asserts the
   completed exchange instead).
3. Mutation proof (not committed): temporarily replace the carry line from
   Task 1.1 with `PipelineOutcome::Failed(p)`, run
   `every_precedence_cell_keeps_or_carries_its_cleanup`, confirm it fails on the
   first carry cell, then restore the carry line and rerun green.

**Tests:** (executable spec — name, arrange, act, assert)
- `every_precedence_cell_keeps_or_carries_its_cleanup` — cells, in order:
  - `(Some(Timeout deadline), Err(u))`: `Active`/`committed()`/`uncertain()`,
    `BodyScript::Hang`, 30 ms → `let e = failed(outcome); expect_timeout(&e, 30); assert_cleanup(&e, &rollback_uncertain());`,
    calls `["rollback"]`.
  - `(Some(ProcessorError), Err(u))`: `Active`/`committed()`/`uncertain()`,
    `BodyScript::Fail`, 1 s → `let e = failed(outcome); expect_processor(&e); assert_cleanup(&e, &rollback_uncertain());`,
    calls `["rollback"]`.
  - `(Some(ConsumerStopping), Err(u))` (pre-cancelled body race): a pre-cancelled
    `CancellationToken`, run inside
    `CANCEL_TOKEN.scope(token, async move { seg.run(Exchange::new(Message::new("m"))).await })`,
    `Active`/`committed()`/`uncertain()`, `BodyScript::Hang`, 1 s →
    `let e = failed(outcome); assert!(matches!(e.primary(), CamelError::ConsumerStopping)); assert_cleanup(&e, &rollback_uncertain());`,
    calls `["rollback"]`.
  - `(Some(AbortedByHandledError), Err(u))`: `Active`/`committed()`/`uncertain()`
    `.with_flag()`, `BodyScript::Complete("ok")`, 1 s →
    `let e = failed(outcome); assert_eq!(tx_err(&e), &TransactionError::AbortedByHandledError { datasource: DS.to_owned() }); assert_cleanup(&e, &rollback_uncertain());`,
    calls `["rollback"]`.
  - `(Some(ConsumerStopping R6 cutoff), Err(u))`: create a FRESH
    `CancellationToken::new()` (do NOT reuse cell 3's pre-cancelled token;
    assert `!token.is_cancelled()` before running), `Active`/`committed()`/`uncertain()`,
    `BodyScript::CancelThenComplete("ok", token.clone())`, 1 s, run inside
    `CANCEL_TOKEN.scope(token, async move { seg.run(Exchange::new(Message::new("m"))).await })`
    → `let e = failed(outcome); assert!(matches!(e.primary(), CamelError::ConsumerStopping)); assert_cleanup(&e, &rollback_uncertain());`,
    calls `["rollback"]`.
  - `(None, Err(u))`: `Fresh`/`committed()`/`uncertain()`,
    `BodyScript::Complete("ok")`, 1 s → `let e = failed(outcome); assert_eq!(tx_err(&e), &rollback_uncertain()); assert_no_cleanup(&e);`,
    calls `["rollback"]`.
  - `(Some(ProcessorError), Ok(_))`: `Active`/`committed()`/`rolled_back()`,
    `BodyScript::Fail`, 1 s → `let e = failed(outcome); expect_processor(&e); assert_no_cleanup(&e);`,
    calls `["rollback"]`.
  - `(Some(Timeout deadline), Ok(_))`: `Active`/`committed()`/`rolled_back()`,
    `BodyScript::Hang`, 30 ms → `let e = failed(outcome); expect_timeout(&e, 30); assert_no_cleanup(&e);`,
    calls `["rollback"]`.
  - `(None, Ok(_))`: `Fresh`/`committed()`/`rolled_back()`,
    `BodyScript::Complete("ok")`, 1 s → `PipelineOutcome::Completed` carrying
    `"ok"` (asserted with `assert_completed_text`), calls `["rollback"]`.
  Command: `cargo test -p camel-core --lib every_precedence_cell_keeps_or_carries_its_cleanup`.
  Expected before Task 1.1's wiring: FAIL on the first carry cell.
- `transacted_fresh_rollback_precedence`: the existing fixture keeps its name
  and all cells; the two `(Some, Err)` cells assert the carry pair in addition
  to the primary (see step 2). Command:
  `cargo test -p camel-core --lib transacted_fresh_rollback_precedence`.

**Acceptance:**
- `cargo test -p camel-core --lib` passes, including
  `transacted_fresh_rollback_precedence` and the loss guard.
- The mutation proof in step 4 fails the guard when the carry is removed and
  passes after restore (evidence recorded in the task result).
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` exits 0.
- `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering` exits 0.
- `cargo test -p camel-component-sql transacted_stalled_rollback` exits 0
  (session-tier frozen fixture unchanged).
- `cargo test -p camel-test --features integration-tests --no-run` exits 0
  (out-of-crate fixtures still compile against the segment outcome).
- `openspec validate sql-segment-carry --type change --json` reports `valid: true`.

- [x] 1.2
