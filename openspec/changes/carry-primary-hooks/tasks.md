# Tasks: carry-primary-hooks

Single phase. No `## Phase N` headings: one deliverable (hooks classify a
carry on its primary) across three crates, each task independently testable.

## camel-processor

### Task 1.1: retry hook classifies a carry on its primary and never redelivers a carried stop

**Files:**
- `crates/camel-processor/src/error_handler.rs` (modified)

**Steps:**
1. Next to the existing `fn is_business` (module-private, top of file), add
   three module-private helpers with doc comments that name bd `rc-ddw4c` and
   the carry contract:
   - `fn is_graceful_stop(error: &CamelError) -> bool` returning
     `matches!(error.primary(), CamelError::ConsumerStopping)`. Say in the doc
     comment that `camel-processor` cannot depend on `camel-core`'s copy and
     that the two must stay identical.
   - `fn is_carry_graceful_stop(error: &CamelError) -> bool` returning
     `matches!(error, CamelError::WithCleanup { .. }) && is_graceful_stop(error)`.
     Doc: the scope guard exists only to keep a bare `ConsumerStopping` on its
     pre-existing path (mission requirement "no behaviour change for a bare
     error"); the rule itself reads the primary.
   - `fn dispatch_cancel_error(error: CamelError) -> CamelError` returning the
     input unchanged when it is `CamelError::WithCleanup { .. }`, else
     `CamelError::ConsumerStopping`. Doc: replacing a carry with a fresh stop
     drops the primary and the cleanup context.
2. In `DefaultRouteErrorHandler::retry_step`, immediately after the
   `if is_business(&error) { ... }` block (before the `let Some(PolicyId(idx))`
   destructure), add:
   `if is_carry_graceful_stop(&error) { return RetryOutcome::Exhausted { exchange: original, error, policy }; }`
   with a comment: a carried graceful stop is final, the carry is returned
   intact (primary, cleanup, outcome), never a fresh `ConsumerStopping`.
3. In the three dispatch-cancelled hooks (`if step.dispatch_cancelled()` blocks
   before the loop, between attempts, and after a failed attempt), replace
   `error: CamelError::ConsumerStopping` with `error: dispatch_cancel_error(error)`
   for the first two hooks and `error: dispatch_cancel_error(retry_err)` for the
   hook inside the `PipelineOutcome::Failed(retry_err)` arm.
4. In the same `PipelineOutcome::Failed(retry_err)` arm, immediately after the
   existing `if is_business(&retry_err) { ... }` block and before the
   `attempt + 1 == backoff.max_attempts` branch, add:
   `if is_carry_graceful_stop(&retry_err) { return RetryOutcome::Exhausted { exchange: original, error: retry_err, policy }; }`
   with a comment: a graceful carry produced by an attempt must not be
   redelivered while attempts remain.
5. In the existing `#[cfg(test)] mod tests` (same file), add exactly one test
   double next to `fail_n_times`:
   `struct CountingRetryableStep { calls: Arc<AtomicU32>, result: Option<CamelError>, dispatch_cancelled_after: Option<u32>, checks: Arc<AtomicU32> }`.
   - `invoke`: increment `calls`; when `result` is `None` return
     `PipelineOutcome::Completed(exchange)`, else
     `PipelineOutcome::Failed(result.clone().expect("configured result"))`.
   - `dispatch_cancelled`: `let n = checks.fetch_add(1, Ordering::SeqCst) + 1;`
    then return `dispatch_cancelled_after.is_some_and(|limit| n >= limit)`
    (checks are counted from 1: before the loop, between attempts, after an
    attempt).
   - Implement `camel_api::error_handler::RetryableStep`. All needed imports
     are already present in the test module (`RetryableStep`, `TransactionError`,
     `TransactionOutcome`, `RedeliveryPolicy`, `Arc`, `AtomicU32`, `Ordering`,
     `Future`, `Pin`) — do not add duplicates.
   - Add `fn retry_policy() -> ExceptionPolicy` = `ExceptionPolicy::new(|_| true)`
     with `retry = Some(RedeliveryPolicy::new(3).with_initial_delay(Duration::from_millis(1)).with_max_delay(Duration::from_millis(2)))`.
   - Reuse the existing `fn cleanup()` (`error_handler.rs:2821`); do NOT add a
     copy. Reuse `make_exchange()`.
6. Add the eight tests listed below.

**Tests:** (executable spec — name, arrange, act, assert)
- `retry_step_does_not_retry_a_carried_graceful_stop`: arrange handler with
  `vec![(retry_policy(), None)]`, `CountingRetryableStep { calls, result: None, dispatch_cancelled_after: None, checks }`,
  incoming `CamelError::ConsumerStopping.with_cleanup(cleanup(), TransactionOutcome::Detached)`,
  policy `Some(PolicyId(0))`; act `retry_step(...)`; assert `calls == 0`,
  outcome is `Exhausted { policy: Some(PolicyId(0)), error: WithCleanup { primary, cleanup: c, outcome: o }, .. }`
  with `matches!(*primary, CamelError::ConsumerStopping)`, `c == cleanup()`,
  `o == TransactionOutcome::Detached`.
  Command: `cargo test -p camel-processor retry_step_does_not_retry_a_carried_graceful_stop`.
  Expected before: FAIL (today the `Completed` double is invoked once and the
  outcome is `Recovered`).
- `retry_step_does_not_redeliver_a_carried_graceful_stop_from_an_attempt`:
  arrange `CountingRetryableStep { result: Some(CamelError::ConsumerStopping.with_cleanup(cleanup(), TransactionOutcome::Detached)), dispatch_cancelled_after: None, .. }`,
  retry policy with 3 attempts; act `retry_step`; assert `calls == 1` and the
  outcome is `Exhausted` with that attempt's carry intact (primary
  `ConsumerStopping`, same cleanup/outcome).
  Command: `cargo test -p camel-processor retry_step_does_not_redeliver_a_carried_graceful_stop_from_an_attempt`.
  Expected before: FAIL (today the loop invokes 3 times, then exhausts with the
  carry and redelivery headers set).
- `retry_step_still_retries_a_carried_business_error`: arrange a carried
  `CamelError::Business { code: "ORDER_NOT_FOUND".into(), kind: "not-found".into(), message: "m".into(), data: None }`
  with `with_cleanup(cleanup(), TransactionOutcome::Detached)`, the same
  `retry_policy()` (so a backoff exists and the no-backoff early return cannot
  mask the path), `dispatch_cancelled_after: None`; act `retry_step`; assert
  `calls == 0` (business errors are never redelivered — existing rule), the
  outcome is `Exhausted { policy: Some(PolicyId(0)), error: WithCleanup { .. }, .. }`
  and the inner `Business` still has `code == "ORDER_NOT_FOUND"` and
  `kind == "not-found"`. The test name follows the mission's prescribed name;
  its doc comment must state that "retries" means the ordinary retry decision
  runs (business policy: zero redeliveries) and the graceful branch does not
  swallow the carry.
  Command: `cargo test -p camel-processor retry_step_still_retries_a_carried_business_error`.
  Expected before: PASSES today — regression guard for the new branch.
- `retry_step_graceful_rule_is_scoped_to_a_stop_carry`: (a) arrange a carried
  `CamelError::ProcessorError("boom".into())`, `result: None`,
  `dispatch_cancelled_after: None`, retry policy; act `retry_step`; assert
  `calls == 1` and `Recovered`. (b) arrange a bare
  `CamelError::ConsumerStopping`, `result: None`, `dispatch_cancelled_after: None`;
  assert `calls == 1` and `Recovered` (bare stop keeps its pre-existing path).
  (c) assert the helpers directly:
  `!super::is_carry_graceful_stop(&carried_business)`,
  `!super::is_carry_graceful_stop(&CamelError::ConsumerStopping)`,
  `super::is_carry_graceful_stop(&carried_stop)`, where
  `let carried_business = CamelError::Business { code: "ORDER_NOT_FOUND".into(), kind: "not-found".into(), message: "m".into(), data: None }.with_cleanup(cleanup(), TransactionOutcome::Detached);`
  and `carried_stop` is `CamelError::ConsumerStopping.with_cleanup(cleanup(), TransactionOutcome::Detached)`.
  Command: `cargo test -p camel-processor retry_step_graceful_rule_is_scoped_to_a_stop_carry`.
  Expected before: PASSES today for (a)/(b) (they pin bare and non-carry
  behaviour); (c) does not compile until the helpers exist.
- `retry_step_dispatch_hook_preserves_a_carried_technical_error`: arrange
  `CountingRetryableStep { dispatch_cancelled_after: Some(1), result: None }`,
  incoming `CamelError::ProcessorError("boom".into()).with_cleanup(cleanup(), TransactionOutcome::Detached)`,
  `retry_policy()`; act `retry_step`; assert `calls == 0` and the outcome error
  is `WithCleanup` with primary `ProcessorError("boom")`, cleanup `cleanup()`,
  outcome `Detached` (not a bare `ConsumerStopping`).
  Command: `cargo test -p camel-processor retry_step_dispatch_hook_preserves_a_carried_technical_error`.
  Expected before: FAIL (a bare `ConsumerStopping` is returned).
- `retry_step_dispatch_hook_preserves_a_carry_between_attempts`: arrange
  `CountingRetryableStep { dispatch_cancelled_after: Some(2), result: None }`,
  incoming carried `CamelError::ProcessorError("initial".into())`; act
  `retry_step`; assert `calls == 0` and the outcome error is that initial carry
  intact (the second check fires after the backoff sleep, before the invoke).
  Command: `cargo test -p camel-processor retry_step_dispatch_hook_preserves_a_carry_between_attempts`.
  Expected before: FAIL (a bare `ConsumerStopping` is returned).
- `retry_step_dispatch_hook_preserves_a_carry_after_an_attempt`: arrange
  `CountingRetryableStep { dispatch_cancelled_after: Some(3), result: Some(CamelError::ProcessorError("attempt".into()).with_cleanup(cleanup(), TransactionOutcome::Detached)) }`,
  incoming bare `CamelError::ProcessorError("initial".into())`, retry policy;
  act `retry_step`; assert `calls == 1` and the outcome error is the attempt's
  carry (primary `ProcessorError("attempt")`, cleanup/outcome intact), not a
  bare `ConsumerStopping`.
  Command: `cargo test -p camel-processor retry_step_dispatch_hook_preserves_a_carry_after_an_attempt`.
  Expected before: FAIL (a bare `ConsumerStopping` is returned).
- `retry_step_dispatch_hook_still_synthesises_stop_for_a_bare_error`: arrange
  `CountingRetryableStep { dispatch_cancelled_after: Some(1), result: None }`,
  incoming bare `CamelError::ProcessorError("boom".into())`; act `retry_step`;
  assert `calls == 0` and the outcome error is exactly
  `CamelError::ConsumerStopping` (bare behaviour unchanged).
  Command: `cargo test -p camel-processor retry_step_dispatch_hook_still_synthesises_stop_for_a_bare_error`.
  Expected before: PASSES today — bare-behaviour pin.

**Acceptance:**
- `cargo test -p camel-processor retry_step_` passes (all eight).
- `cargo test -p camel-processor` passes (AGENTS.md COMPONENT LANES).
- `cargo fmt --check --all` and
  `cargo clippy -p camel-processor --all-targets -- -D warnings` exit 0.
- No new `unwrap()` outside tests (`cargo xtask lint-unwrap` exits 0).
- `git diff` touches only `crates/camel-processor/src/error_handler.rs`.

- [x] 1.1

## camel-component-mcp

### Task 1.2: project_failure resolves the carry's primary before the business envelope

**Files:**
- `crates/components/camel-component-mcp/src/consumer.rs` (modified)

**Steps:**
1. In `fn project_failure(error: &CamelError) -> serde_json::Value` change the
   scrutinee from `match error` to `match error.primary()`. Keep both arms and
   the call to `camel_api::error_projection::business_envelope(code, kind)`
   byte-identical; keep `INTERNAL_ERROR_BODY.clone()` for the wildcard.
2. Extend the function's doc comment: classification resolves a cleanup
   carry (`CamelError::WithCleanup`) through `primary()` (bd `rc-6vsyd`); the
   cleanup context is never projected and `message`/`data` stay log-only.
3. Append a `#[cfg(test)] mod tests` at the end of the file (there is none
   today) importing `super::{INTERNAL_ERROR_BODY, project_failure}` and
   `camel_api::{CamelError, TransactionError, TransactionOutcome}`; add a
   `fn carried(error: CamelError) -> CamelError` helper applying
   `with_cleanup(TransactionError::RollbackUncertain { datasource: "pg".into() }, TransactionOutcome::Detached)`.
4. Add the two tests below.

**Tests:** (executable spec — name, arrange, act, assert)
- `mcp_projects_a_carried_business_error_as_the_business_envelope`: arrange
  `carried(CamelError::Business { code: "ORDER_NOT_FOUND".into(), kind: "not-found".into(), message: "m".into(), data: None })`;
  act `project_failure(&value)`; assert it equals
  `camel_api::error_projection::business_envelope("ORDER_NOT_FOUND", "not-found")`,
  `project_failure(...).get("message").is_none()`,
  `.get("data").is_none()`, `.get("cleanup").is_none()`, and it does not equal
  `*INTERNAL_ERROR_BODY`.
  Command: `cargo test -p camel-component-mcp mcp_projects_a_carried_business_error_as_the_business_envelope`.
  Expected before: FAIL (wildcard arm returns the internal body).
- `mcp_projects_a_bare_business_error_unchanged`: arrange a bare
  `CamelError::Business { code: "ORDER_NOT_FOUND".into(), kind: "not-found".into(), message: "m".into(), data: None }`
  and a `carried(CamelError::ProcessorError("boom".into()))`; act
  `project_failure` on both; assert the bare business error equals
  `business_envelope("ORDER_NOT_FOUND", "not-found")` and the carried
  non-business error equals `*INTERNAL_ERROR_BODY`.
  Command: `cargo test -p camel-component-mcp mcp_projects_a_bare_business_error_unchanged`.
  Expected before: PASSES today — bare-behaviour pin.

**Acceptance:**
- `cargo test -p camel-component-mcp mcp_projects_` passes (both).
- `cargo test -p camel-component-mcp` passes (AGENTS.md COMPONENT LANES).
- `cargo test -p camel-component-mcp --test error_projection_test` passes (the
  existing wire-level business/generic projection contract is unchanged).
- `cargo fmt --check --all` and
  `cargo clippy -p camel-component-mcp --all-targets -- -D warnings` exit 0.
- `git diff` touches only `crates/components/camel-component-mcp/src/consumer.rs`.

- [x] 1.2

## camel-component-seda

### Task 1.3: is_direct_startup_race classifies the primary

**Files:**
- `crates/components/camel-component-seda/src/lib.rs` (modified)

**Steps:**
1. In `pub fn is_direct_startup_race(err: &CamelError) -> bool` bind
   `let primary = err.primary();`, match on `primary`, and pass `primary` to
   both `is_no_active_consumers_gate(primary)` and
   `is_seda_terminal_config_error(primary)` (the marker walk destructures
   `EndpointCreationFailedWithSource`, so it must receive the unwrapped error).
   Update the rustdoc with one sentence: classification reads the primary so a
   cleanup carry over an endpoint-creation failure still classifies as the race
   (audit row 47 of this change); a bare error's primary is itself, so bare
   behaviour is unchanged.
2. In the existing `#[cfg(test)] mod consumer_producer_tests` (declared at
   `seda/lib.rs:1644`), next to the other `is_direct_startup_race` tests, add
   the test below. Reuse the existing `single_mode_gate_rejection("q")` helper
   and the `ChainHop(8)` fixture (a source chain whose gate marker sits one hop
   beyond the bounded walk, so the error classifies as a retryable startup
   race); import `camel_api::{TransactionError, TransactionOutcome}` if the
   module does not already.

**Tests:** (executable spec — name, arrange, act, assert)
- `is_direct_startup_race_sees_the_primary_of_a_carry`: arrange
  `let bare = CamelError::EndpointCreationFailed("direct endpoint 'x' not registered".into());`
  `let carried = bare.clone().with_cleanup(TransactionError::RollbackUncertain { datasource: "pg".into() }, TransactionOutcome::Detached);`
  `let with_source_bare = CamelError::EndpointCreationFailedWithSource("outer".to_string(), OpaqueErrorSource::new(Arc::new(ChainHop(8))));`
  `let with_source_carried = with_source_bare.clone().with_cleanup(<same cleanup>, TransactionOutcome::Detached);`
  `let carried_gate = single_mode_gate_rejection("q").with_cleanup(<same cleanup>, TransactionOutcome::Detached);`
  act `is_direct_startup_race` on each; assert `is_direct_startup_race(&bare) == true`,
  `is_direct_startup_race(&carried) == true` (today: false — failing first),
  `is_direct_startup_race(&with_source_bare) == true`,
  `is_direct_startup_race(&with_source_carried) == true` (today: false — the
  `WithSource` arm is exercised through the primary; `ChainHop(8)` places the
  gate marker beyond the bounded walk, so the error is a startup race), and
  `is_direct_startup_race(&carried_gate) == false` (the gate marker still wins
  through the primary; this case is also false before the fix, so it is a
  guard, not the failing assertion).
  Command: `cargo test -p camel-component-seda is_direct_startup_race_sees_the_primary_of_a_carry`.
  Expected before: FAIL on the two `carried` assertions only.

**Acceptance:**
- `cargo test -p camel-component-seda --lib` passes (the new test plus the
  existing startup-race/gate tests).
- `cargo fmt --check --all` and
  `cargo clippy -p camel-component-seda --all-targets -- -D warnings` exit 0.
- `git diff` touches only `crates/components/camel-component-seda/src/lib.rs`.

- [x] 1.3
