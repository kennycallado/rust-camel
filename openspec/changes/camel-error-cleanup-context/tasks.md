# Tasks: camel-error-cleanup-context

Single-phase change: one coherent slice (the `camel-api` typed carry plus a
uniform consumer delegation). No `## Phase N` headings. Tasks are ordered so
the type exists before its consumers; each later task is independently
reviewable.

Prescribed mission tests (names are fixed by the order):
`with_cleanup_delegates_classify_to_the_primary`,
`with_cleanup_delegates_variant_name_to_the_primary`,
`with_cleanup_clone_is_field_by_field`, `with_cleanup_source_is_the_primary`
(Task 1.1); `all_camel_error_variants_includes_with_cleanup` (Task 1.2);
`error_handler_matching_sees_the_primary_of_a_carry` (Task 1.3);
`http_projection_of_a_carry_uses_the_primary_status` (Task 1.4).

Environment for every task: work in
`/home/shared/rust-camel-worktrees/camel-error-cleanup-context` with
`CARGO_TARGET_DIR=/home/shared/tmp/camel-error-cleanup-context/target`.
Never build in `/home/kenny/dev/rust-camel`.

Recorded limits (accepted; not defects for slice 1):
- The broker terminal arms (`redis ChannelGone`, `mail RouteClosed`, `rabbitmq
  RouteTransportLoss`, the jms stream drop) end the consumer loop and do not
  re-emit the carry. The typed error already passed through the route error
  handler and the span's `exception.message` formats the whole error, so the
  cleanup context is observable upstream when tracing is enabled — not from the
  terminal arm itself. The typed projection arms in HTTP/gRPC/WS log their
  mapped class rather than the full Display; their fallbacks do format the
  original error. Escalating a carry out of a terminating consumer loop or into
  the typed-arm log records is slice-2 scope if ever needed.
- A glossary entry for "cleanup-context carry" in `CONTEXT-MAP.md` /
  `crates/camel-api/CONTEXT.md` is deferred to slice 2 (`rc-ngk4e`), which
  makes the carry normative in the segment.
- The MCP business projection (`camel-component-mcp` `project_failure`) is
  affected but owned by mission 639; deferred there (bd rc-6vsyd).
- The retry path (`error_handler.rs` `retry_step`) replaces the error with a
  bare `ConsumerStopping` when dispatch is cancelled mid-redelivery; the
  cleanup context is dropped there. Pre-existing replacement, recorded for
  slice 2 (`rc-ngk4e`).

## Task 1.1: Define the cleanup-context carry and delegate classification

**Files:**
- `crates/camel-api/src/error.rs` (modified)
- `crates/camel-api/src/exchange.rs` (modified)

**Steps:**
1. In `crates/camel-api/src/error.rs`, import
   `crate::transaction::{TransactionError, TransactionOutcome}` and add the
   `#[non_exhaustive] CamelError` variant
   `WithCleanup { #[source] primary: Box<CamelError>, cleanup: TransactionError,
   outcome: TransactionOutcome }` with
   `#[error("{primary} (cleanup: {cleanup})")]`. Give every field a `///` doc
   (the `Business` precedent) and a rustdoc comment stating the carry contract:
   the primary is the boxed source, classification and matching delegate to it,
   the cleanup context is not a substitute for the primary, and
   `Error::source()` exposes the `Box<CamelError>` (thiserror keeps the box).
2. Add `pub fn with_cleanup(self, cleanup: TransactionError, outcome:
   TransactionOutcome) -> CamelError` to `impl CamelError`, boxing `self` into
   the new variant.
3. Add `pub fn primary(&self) -> &CamelError`: loop while the value is
   `WithCleanup`, returning the innermost non-wrapper; document that a bare
   variant returns itself. Add `pub fn cleanup(&self) ->
   Option<(&TransactionError, TransactionOutcome)>` returning `Some` only for
   the carry's own pair. Both need rustdoc (missing-docs ratchet).
4. Add `Self::WithCleanup { .. } => self.primary().classify()` to `classify()`
   and `Self::WithCleanup { .. } => self.primary().variant_name()` to
   `variant_name()`, so a wrapped Timeout classifies as `transaction` /
   `"Transaction"`.
5. Add the manual `Clone` arm:
   `Self::WithCleanup { primary, cleanup, outcome } => Self::WithCleanup {
   primary: primary.clone(), cleanup: cleanup.clone(), outcome: *outcome }`.
   Do NOT delegate the clone to the primary.
6. In `crates/camel-api/src/error.rs` `mod variant_name_tests`, add a
   `WithCleanup` row to `variant_name_covers_all_variants` built as
   `CamelError::Transaction(TransactionError::Timeout { datasource: "pg".into(),
   elapsed_ms: 30 }).with_cleanup(TransactionError::RollbackUncertain {
   datasource: "pg".into() }, TransactionOutcome::Detached)` expecting
   `"Transaction"`, and raise both `cases.len()` / the expected literal to 30.
7. In `crates/camel-api/src/exchange.rs` `Exchange::set_error`, change the
   `HttpOperationFailed` header projection to match
   `error.primary()` (keep the existing `classify()`/Display lines unchanged),
   so a carry over a failed HTTP call still sets `CamelHttpResponseCode` /
   `CamelHttpResponseText`.
8. Add a new `#[cfg(test)] mod cleanup_context_tests` at the end of
   `crates/camel-api/src/error.rs` for the tests below; add the exchange test to
   the existing `mod tests` in `crates/camel-api/src/exchange.rs`.

**Tests:** (name — arrange / act / assert; command; expected)
- `with_cleanup_delegates_classify_to_the_primary` — arrange a bare
  `CamelError::Transaction(TransactionError::Timeout { datasource: "pg".into(),
  elapsed_ms: 30 })` and its `classify()`; act by wrapping it with
  `with_cleanup(RollbackUncertain { datasource: "pg".into() }, Detached)` and
  calling `classify()`; assert the wrapped result equals the bare result
  (`"transaction"`) and `primary()` matches `Transaction(Timeout { .. })`.
  Command: `cargo test -p camel-api with_cleanup_delegates_classify_to_the_primary`.
  Expected: fails before Step 4, passes after.
- `with_cleanup_delegates_variant_name_to_the_primary` — same arrangement; act
  on `variant_name()`; assert it equals the bare `"Transaction"`.
  Command: `cargo test -p camel-api with_cleanup_delegates_variant_name_to_the_primary`.
- `with_cleanup_clone_is_field_by_field` — arrange the wrapped error; act by
  cloning; assert `clone.cleanup() == Some((&RollbackUncertain, Detached))`,
  `clone.primary()` matches the Timeout, and `clone.to_string()` equals the
  original's. Command: `cargo test -p camel-api with_cleanup_clone_is_field_by_field`.
- `with_cleanup_source_is_the_primary` — arrange the wrapped error; act with
  `std::error::Error::source(&wrapped)`; assert `Some(source)`,
  `source.downcast_ref::<Box<CamelError>>()` is `Some(boxed)`, and
  `**boxed` matches `Transaction(Timeout { .. })` (thiserror exposes the boxed
  source as `Box<CamelError>`, not as `CamelError`). Command:
  `cargo test -p camel-api with_cleanup_source_is_the_primary`.
- `cleanup_accessor_returns_payload_only_when_wrapped` — assert the wrapped
  error's `cleanup()` is `Some((&RollbackUncertain { datasource: "pg" },
  TransactionOutcome::Detached))` and a bare Timeout's `cleanup()` is `None`.
  Command: `cargo test -p camel-api cleanup_accessor_returns_payload_only_when_wrapped`.
- `with_cleanup_display_includes_both` — assert `to_string()` contains the
  primary text (`timed out after 30 ms`) and the cleanup text (`rollback on
  datasource 'pg' is uncertain`). Command:
  `cargo test -p camel-api with_cleanup_display_includes_both`.
- `nested_carry_primary_skips_wrappers` — arrange
  `CamelError::ProcessorError("p".into()).with_cleanup(RollbackUncertain{..},
  Detached).with_cleanup(CommitUncertain{..}, Detached)`; assert `primary()`
  matches `ProcessorError`, `classify()` is `"processor"`, `variant_name()` is
  `"ProcessorError"`, `cleanup()` reports the outer `CommitUncertain` pair, and
  `source()` downcasts to `Box<CamelError>` whose inner value matches
  `WithCleanup` (the inner carry). Command:
  `cargo test -p camel-api nested_carry_primary_skips_wrappers`.
- `exchange_set_error_sets_http_status_headers_from_a_carry` — arrange an
  `Exchange`; act with `set_error(CamelError::HttpOperationFailed { method,
  url, status_code: 418, status_text: "I'm a teapot", response_body: None }
  .with_cleanup(RollbackUncertain{..}, Detached))`; assert the
  `CamelHttpResponseCode` header equals `Value::Number(418.into())` and the
  text header equals `Value::String("I'm a teapot".into())`. Command:
  `cargo test -p camel-api exchange_set_error_sets_http_status_headers_from_a_carry`.

**Acceptance:**
- `cargo test -p camel-api` exits 0; all eight tests above pass.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-api --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-missing-docs-ratchet` exits 0; the new public variant and
  accessors carry rustdoc.
- Public-surface check:
  `git diff main -- crates/camel-api | grep -c '^+.*pub fn'` prints exactly
  `3` (the `with_cleanup`/`primary`/`cleanup` signatures); no other public
  accessor was added.
- No new `TransactionError` variant; `PipelineOutcome` is unchanged; no new
  public accessor beyond `with_cleanup`/`primary`/`cleanup`.

- [x] 1.1

## Task 1.2: Route the DSL structural matcher through primary()

**Files:**
- `crates/camel-dsl/src/compile.rs` (modified)

**Steps:**
1. In `exception_kind_matches(kind: &str, err: &CamelError)`, bind
   `let err = err.primary();` before the `match kind` (keep the `"*" => true`
   behavior identical). Every structural arm then matches the primary; no
   `WithCleanup` arm is added to this match (it is not a matchable kind).
2. Add `"WithCleanup"` to `ALL_CAMEL_ERROR_VARIANTS` (keeping the existing
   ordering style). Raise the two count assertions in
   `test_exception_kind_vocabulary_classification_guard` from 29 to 30.
3. Add `const TRANSPARENT_WRAPPER_VARIANTS: &[&str] = &["WithCleanup"];` and
   include it in the disjoint-union hit count (a variant must be classified in
   exactly one of: vocabulary, startup-unmatchable, deferred, grouped-under-kind,
   transparent-wrapper). Assert every entry of the new set is a real variant.
   Do not add `WithCleanup` to `supported_exception_kinds()`.
4. In the `on_exception` closure built around `compile.rs:972`, bind
   `let primary = e.primary();` and use `primary` in all three checks:
   `code_ok` (`matches!(primary, CamelError::Business { code, .. } if code == expected)`),
   `kind_ok` (`exception_kind_matches(expected, primary)`) and `message_ok`
   (`primary.to_string().contains(needle)`). The policy predicate therefore
   behaves exactly as it would for the bare primary error. Do not change the
   closure's `Fn(&CamelError) -> bool` shape.
5. Update the doc comment of `supported_exception_kinds()` to mention
   `WithCleanup` as a transparent wrapper: handlers match the primary, never
   the wrapper.
6. Add the three tests below to the `tests` module in `compile.rs`.

**Tests:** (name — arrange / act / assert; command; expected)
- `all_camel_error_variants_includes_with_cleanup` — act on the constant and
  the guard sets; assert `ALL_CAMEL_ERROR_VARIANTS.len() == 30`, contains
  `"WithCleanup"`, `TRANSPARENT_WRAPPER_VARIANTS == ["WithCleanup"]`, and
  `supported_exception_kinds()`, `STARTUP_UNMATCHABLE_VARIANTS`,
  `DEFERRED_VARIANTS` and `GROUPED_UNDER_KIND` do not contain it. Command:
  `cargo test -p camel-dsl all_camel_error_variants_includes_with_cleanup`.
- `on_exception_transaction_kind_matches_wrapped_timeout` — arrange
  `CamelError::Transaction(TransactionError::Timeout { datasource: "pg".into(),
  elapsed_ms: 30 }).with_cleanup(RollbackUncertain { datasource: "pg".into() },
  Detached)`, a wrapped `ProcessorError("p".into())` and a wrapped
  `Unauthenticated("no token".into())`; act with
  `exception_kind_matches("Transaction", &wrapped_timeout)`,
  `exception_kind_matches("ProcessorError", &wrapped_processor)` and
  `exception_kind_matches("Unauthenticated", &wrapped_unauth)`; assert all
  three are `true`, and `exception_kind_matches("Io", &wrapped_timeout)` is
  `false` (a concrete non-primary kind). Command:
  `cargo test -p camel-dsl on_exception_transaction_kind_matches_wrapped_timeout`.
- `on_exception_business_code_matches_wrapped_business` — arrange the
  declarative `error_handler.on_exceptions` config used by the existing
  code-clause tests (compile.rs:3351 pattern), with a `code` clause
  `ORDER_NOT_FOUND`; act by calling `(config.policies[0].matches)(&wrapped)`
  where `wrapped` is a `Business { code: "ORDER_NOT_FOUND", kind: "not-found",
  message: "m", data: None }` under `with_cleanup(RollbackUncertain { datasource:
  "pg".into() }, Detached)`; assert `true`, and `false` for a wrapped
  `Business` with a different code. Command:
  `cargo test -p camel-dsl on_exception_business_code_matches_wrapped_business`.

**Acceptance:**
- `cargo test -p camel-dsl` exits 0; the existing classification-guard test
  passes with the 30 count.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-dsl --all-targets
  -- -D warnings` exits 0.
- `supported_exception_kinds()` does not contain `"WithCleanup"`.

- [x] 1.2

## Task 1.3: Make error-handler and error-management matching primary-aware

**Files:**
- `crates/camel-processor/src/error_handler.rs` (modified)
- `crates/camel-processor/src/do_try.rs` (modified)
- `crates/camel-processor/src/do_try_segment.rs` (modified)
- `crates/camel-processor/src/circuit_breaker.rs` (modified)

**Steps:**
1. `error_handler.rs`: `is_business(error)` returns
   `matches!(error.primary(), CamelError::Business { .. })`; the business log
   helpers (`log_business_disposition` at `:78`, `log_business_handled`,
   `log_business_propagated`) match `error.primary()` for their `code`/`kind`;
   `DefaultRouteErrorHandler::match_policy` passes `err.primary()` to each
   `(p.matches)` predicate.
2. `error_handler.rs` `ErrorHandlerService::call` (`:816`): pass
   `err.primary()` to the policy find,
   `policies.into_iter().find(|(p, _)| (p.matches)(err.primary()))` (same
   delegation as step 1; there are two policy-match sites).
3. `error_handler.rs` `send_to_handler`: the terminal-ERROR suppression becomes
   `matches!(exchange.error.as_ref().map(CamelError::primary), Some(CamelError::Business { .. }))`
   and the dispatch record matches
   `exchange.error.as_ref().map(CamelError::primary)` for its `code`/`kind`.
4. `do_try.rs`: in `CatchMatcher::matches`, bind `let err = err.primary();`
   before the match so `ByCode`/`ByBusinessKind` match the primary; `ByVariant`
   keeps using the delegated `variant_name()`.
5. `do_try_segment.rs`: `log_catch_business(error)` matches `error.primary()`.
6. `circuit_breaker.rs`: at both breaker-success sites (the service layer
   `:287` and `after_result` `:557`), compute
   `let business = matches!(&result, Err(e) if matches!(e.primary(), CamelError::Business { .. }));`
   and replace the `Ok(_) | Err(CamelError::Business { .. })` arm with
   `if result.is_ok() || business` (keeping the existing success/failure
   bodies byte-equivalent). Do not change breaker state semantics for any
   non-business error.
7. Add the four tests below: `error_handler.rs` and `circuit_breaker.rs` have
   existing test modules; `do_try.rs` has none, so add a new
   `#[cfg(test)] mod tests` there.

**Tests:** (name — arrange / act / assert; command; expected)
- `error_handler_matching_sees_the_primary_of_a_carry` — arrange
  `DefaultRouteErrorHandler::new(None, vec![(ExceptionPolicy::new(|e|
  matches!(e, CamelError::ProcessorError(_))), None)])`; act with
  `match_policy(&CamelError::ProcessorError("p".into()).with_cleanup(
  RollbackUncertain { datasource: "pg".into() }, Detached))`; assert
  `Some(PolicyId(0))`. Command:
  `cargo test -p camel-processor error_handler_matching_sees_the_primary_of_a_carry`.
- `is_business_sees_the_primary_of_a_carry` — assert `is_business(&wrapped)`
  is `true` for a `Business{..}` primary and `false` for a wrapped `Io`.
  Command: `cargo test -p camel-processor is_business_sees_the_primary_of_a_carry`.
- `business_matching_sees_the_primary_of_a_carry` — `#[tokio::test]`; arrange
  `CatchMatcher::ByCode("ORDER_NOT_FOUND".into())` and
  `CatchMatcher::ByBusinessKind("not-found".into())`; act with
  `.matches(&wrapped, &exchange)` (signature: `err` first, `ex` second) using
  `Exchange::default()` and a wrapped
  `Business { code: "ORDER_NOT_FOUND", kind: "not-found", message: "m", data:
  None }`; assert both return `Ok(true)`, and a non-matching code/kind returns
  `Ok(false)`. Command:
  `cargo test -p camel-processor business_matching_sees_the_primary_of_a_carry`.
- `business_under_a_carry_is_breaker_neutral` — mirror the existing
  `breaker_service_records_success` and `half_open_gate_closes_on_business`
  harnesses; act by feeding a wrapped `Business` result through (a) the
  breaker service path and (b) `after_result`; assert both stay breaker-neutral
  (closed state, consecutive-failure count unchanged, half-open probe closes).
  Command:
  `cargo test -p camel-processor business_under_a_carry_is_breaker_neutral`.

**Acceptance:**
- `cargo test -p camel-processor` exits 0.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-processor
  --all-targets -- -D warnings` exits 0.
- No behavior change for bare errors (existing tests pass unchanged).

- [x] 1.3

## Task 1.4: Project carry errors through the primary in HTTP, gRPC and WebSocket

**Files:**
- `crates/components/camel-http/src/lib.rs` (modified)
- `crates/components/camel-http/src/lib_tests.rs` (modified)
- `crates/components/camel-component-grpc/src/consumer.rs` (modified)
- `crates/components/camel-component-grpc/src/server.rs` (modified)
- `crates/components/camel-ws/src/lib.rs` (modified)

**Steps:**
1. `camel-http` `pipeline_error_to_reply`: keep the original `e` binding,
   obtain `let primary = e.primary();`, and match the TYPED arms on `primary`
   (`&CamelError`); clone `msg` only where a `String` is required by
   `json_error_reply`; `Business` passes `code`/`kind` by reference to
   `business_error_reply`. The fallback arm SHALL log and format the ORIGINAL
   `e` (not the primary) so the cleanup text survives in the 500 record/body
   path, keeping the existing
   `tracing::warn!(error = %e, path = %path, "Pipeline error processing HTTP request")`
   record unchanged. Do not add a public accessor — the variant fields are
   public.
2. `camel-component-grpc` `pipeline_error_to_status`: obtain
   `let primary = e.primary();`; match the typed `Unauthorized` arm on
   `primary` with `msg.clone()` into `Status::permission_denied`; every other
   error keeps the INTERNAL mapping but formats the ORIGINAL `e`, so the
   cleanup context is not dropped from the status message.
3. `camel-component-grpc` `auth_error_to_status`: obtain
   `let primary = e.primary();`; `Unauthenticated`/`AuthProviderUnavailable`
   map as before with cloned messages; the fallback logs/formats the ORIGINAL
   `e`.
4. `camel-ws` `ws_upgrade_auth_error`: obtain `let primary = e.primary();`
   before the match; responses unchanged; the fallback stays a 500 response
   (no body text is rendered today).
5. Add the three tests below where each mapper's existing tests live:
   `lib_tests.rs` (HTTP), `consumer.rs`/`server.rs` test modules (gRPC),
   `lib.rs` test module (WS).

**Tests:** (name — arrange / act / assert; command; expected)
- `http_projection_of_a_carry_uses_the_primary_status` — arrange
  `CamelError::Unauthenticated("no token".into()).with_cleanup(
  RollbackUncertain { datasource: "pg".into() }, Detached)`; act with
  `pipeline_error_to_reply(wrapped, "/api/users", None)`; assert status `401`
  and a `WWW-Authenticate: Bearer` header (the bare `Unauthenticated` cell).
  Command: `cargo test -p camel-component-http http_projection_of_a_carry_uses_the_primary_status`.
- `grpc_projection_of_a_carry_uses_the_primary_status_pipeline` — in
  `crates/components/camel-component-grpc/src/consumer.rs` `mod tests`; arrange
  a wrapped `Unauthorized("denied".into())`; act with
  `pipeline_error_to_status`; assert `Code::PermissionDenied`. Command:
  `cargo test -p camel-component-grpc grpc_projection_of_a_carry_uses_the_primary_status`.
- `grpc_projection_of_a_carry_uses_the_primary_status_auth` — in
  `crates/components/camel-component-grpc/src/server.rs` `mod tests`; arrange a
  wrapped `Unauthenticated("no token".into())` and a wrapped
  `AuthProviderUnavailable("down".into())`; act with `auth_error_to_status`;
  assert `Code::Unauthenticated` and `Code::Unavailable` respectively. Command:
  `cargo test -p camel-component-grpc grpc_projection_of_a_carry_uses_the_primary_status`.
  (The shared name filter runs both tests; do not widen the functions'
  visibility.)
- `ws_upgrade_projection_of_a_carry_uses_the_primary_status` — arrange a
  wrapped `Unauthenticated` and a wrapped `AuthProviderUnavailable`; act with
  `ws_upgrade_auth_error`; assert `401` and `503` responses respectively.
  Command:
  `cargo test -p camel-component-ws ws_upgrade_projection_of_a_carry_uses_the_primary_status`.

**Acceptance:**
- `cargo test -p camel-component-http`, `-p camel-component-grpc`,
  `-p camel-component-ws` each exit 0; existing status-mapping tests pass
  unchanged for bare errors.
- `cargo fmt --check --all` exits 0; `cargo clippy` with `-D warnings` exits 0
  for the three packages.

- [x] 1.4

## Task 1.5: Make camel-core labels and language business reads primary-aware

**Files:**
- `crates/camel-core/src/shared/observability/adapters/tracer.rs` (modified)
- `crates/camel-core/src/shared/observability/adapters/tracer_tests.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_compiler.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_helpers.rs` (modified)
- `crates/languages/camel-language-simple/src/evaluator.rs` (modified)

**Steps:**
1. `tracer.rs`: the breaker-neutral business test at the step-outcome site
   becomes `matches!(e.primary(), CamelError::Business { .. })`; both
   `ExpressionFailed` label extractions (step span, `record_exception`) bind
   `let error = e.primary();` before destructuring; `record_language_eval_failure`
   destructures `error.primary()` (keep the existing out-of-scope note for
   errors wrapped in a cause chain, and state that a cleanup carry is a
   transparent wrapper, not a cause chain).
2. `route_compiler.rs`: the dispatch-cancelled exhaustion check becomes
   `if dispatch_cancelled() && is_graceful_stop(&error) { return PipelineOutcome::Failed(error); }`
   — preserve the ORIGINAL error rather than constructing a fresh
   `CamelError::ConsumerStopping`, so a carry's cleanup context is not lost on
   the dispatch-cancelled path. Import `is_graceful_stop` from
   `route_helpers` (make it `pub(super)` as in step 3).
3. `route_helpers.rs`: extract
   `pub(super) fn is_graceful_stop(error: &CamelError) -> bool { matches!(error.primary(), CamelError::ConsumerStopping) }`
   (mandatory — the test calls it) and use it for the reply-dropped
   graceful-stop suppression. Add the test inside the existing
   `#[cfg(test)] mod resequence_tests` (or a sibling test module if the
   resequencing fixture does not fit).
4. `evaluator.rs`: `business_code_value`, `business_kind_value` and
   `business_data_value` match `exchange.error.as_ref().map(CamelError::primary)`
   so a wrapped business error still yields `${exception.code}`,
   `${exception.kind}` and the payload; non-business stays `Null`.
5. Add the three tests below.

**Tests:** (name — arrange / act / assert; command; expected)
- `record_language_eval_failure_sees_a_wrapped_expression_failure` — arrange
  the existing recording metrics double and a wrapped `ExpressionFailed {
  language: "rhai", route_id: "r1", .. }`; act with
  `record_language_eval_failure(&metrics, "r1", &wrapped)`; assert the
  `language_eval_failures_total` counter is recorded once with the primary's
  labels (same assertion shape as the existing bare test). Command:
  `cargo test -p camel-core record_language_eval_failure_sees_a_wrapped_expression_failure`.
- `graceful_stop_sees_the_primary_of_a_carry` — arrange a wrapped
  `ConsumerStopping`; act with `is_graceful_stop`; assert `true` (and `false`
  for a wrapped `Io`). Command:
  `cargo test -p camel-core graceful_stop_sees_the_primary_of_a_carry`.
- `language_business_reads_see_the_primary_of_a_carry` — arrange an `Exchange`
  whose error is a wrapped `Business { code: "ORDER_NOT_FOUND", kind:
  "not-found", message: "m", data: Some(RedactedJson::new(json!({"id": 7}))) }`;
  act with the three business read helpers, using the explicit path segments
  `[PathSegment::Key("id".to_string())]` for the data read; assert
  `"ORDER_NOT_FOUND"`, `"not-found"`, and `Value::Number(7.into())` respectively
  (and `Null` for a wrapped non-business error). Command:
  `cargo test -p camel-language-simple language_business_reads_see_the_primary_of_a_carry`.

**Acceptance:**
- `cargo test -p camel-core` and `cargo test -p camel-language-simple` exit 0.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`
  exits 0; `cargo test -p camel-test --features integration-sql --test
  sql_deadline_ordering` exits 0.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-core
  -p camel-language-simple --all-targets -- -D warnings` exits 0.
- Dispatch-cancelled path keeps the original error:
  `grep -A1 'is_graceful_stop(&error)' crates/camel-core/src/lifecycle/adapters/route_compiler.rs | grep -c 'Failed(error)'`
  prints `1`.

- [x] 1.5

## Task 1.6: Make stop/transport classification primary-aware in the brokers

**Files:**
- `crates/components/camel-direct/src/lib.rs` (modified)
- `crates/components/camel-direct/src/direct_tests.rs` (modified)
- `crates/components/camel-jms/src/consumer.rs` (modified)
- `crates/components/camel-rabbitmq/src/consumer.rs` (modified)
- `crates/components/camel-rabbitmq/src/consumer/tests.rs` (modified)
- `crates/components/camel-redis/src/consumer.rs` (modified)
- `crates/components/camel-redis/src/consumer_tests.rs` (modified)
- `crates/components/camel-mail/src/consumer.rs` (modified)
- `crates/components/camel-mail/src/consumer/tests.rs` (modified)

**Steps:**
1. `camel-direct` `lib.rs`: extract
   `fn is_graceful_stop(error: &CamelError) -> bool { matches!(error.primary(),
   CamelError::ConsumerStopping) }` and use it in the suppression condition
   (replacing the bare `matches!` check); the ERROR log stays loud for every
   other error.
2. `camel-jms` `consumer.rs`: extract
   `fn is_pipeline_channel_closed(result: &Result<Exchange, CamelError>) -> bool`
   implemented as `matches!(result, Err(e) if matches!(e.primary(),
   CamelError::ChannelClosed))`, and use it for the `pipeline_channel_closed`
   binding.
3. `camel-rabbitmq` `consumer.rs`: extract
   `fn is_route_transport_loss(result: &Result<Exchange, CamelError>) -> bool`
   implemented as `matches!(result, Err(e) if matches!(e.primary(),
   CamelError::ChannelClosed))`, and use it for the `RouteTransportLoss` check;
   keep the no-disposition abandon semantics.
4. `camel-redis` `consumer.rs`: extract
   `fn is_channel_closed(error: &CamelError) -> bool { matches!(error.primary(),
   CamelError::ChannelClosed) }`; change the delivery arm to
   `Err(e) if is_channel_closed(&e)` and keep the `ChannelGone`
   metric/outcome.
5. `camel-mail` `consumer.rs`: extract the same
   `fn is_channel_closed(error: &CamelError) -> bool` and change the arm to
   `Err(e) if is_channel_closed(&e) => return Ok(Polled::RouteClosed)`; the
   `variant_name()` arms stay unchanged.
6. Add the five tests below, one per crate, next to each crate's existing test
   module.

**Tests:** (name — arrange / act / assert; command; expected)
- `graceful_stop_under_a_carry_is_still_suppressed` — arrange a wrapped
  `ConsumerStopping`; act with `is_graceful_stop`; assert `true` (and `false`
  for a wrapped `Io`). Command:
  `cargo test -p camel-component-direct graceful_stop_under_a_carry_is_still_suppressed`.
- `channel_closed_under_a_carry_still_drops_the_jms_stream` — arrange a
  `Result::Err(wrapped ChannelClosed)` and a `Result::Err(wrapped Io)`; act with
  the extracted channel-closed predicate used by the consumer loop; assert
  `true` / `false`. Command:
  `cargo test -p camel-component-jms channel_closed_under_a_carry_still_drops_the_jms_stream`.
- `route_transport_loss_under_a_carry_is_still_abandoned` — arrange a
  `Result::Err(wrapped ChannelClosed)`; act with the extracted transport-loss
  predicate; assert `true` (and `false` for a wrapped `Business`). Command:
  `cargo test -p camel-component-rabbitmq route_transport_loss_under_a_carry_is_still_abandoned`.
- `channel_closed_under_a_carry_is_still_channel_gone` — arrange a wrapped
  `ChannelClosed` and a wrapped `Io`; act with `is_channel_closed`; assert
  `true` for the carry and `false` for the wrapped `Io`. Command:
  `cargo test -p camel-component-redis channel_closed_under_a_carry_is_still_channel_gone`.
- `channel_closed_under_a_carry_still_closes_the_mail_route` — arrange a
  wrapped `ChannelClosed`; act with the extracted route-close predicate; assert
  `true` and `false` for a wrapped `Io`. Command:
  `cargo test -p camel-component-mail channel_closed_under_a_carry_still_closes_the_mail_route`.

**Acceptance:**
- `cargo test -p camel-component-direct`, `-p camel-component-jms`,
  `-p camel-component-redis`, `-p camel-component-mail` and
  `cargo test -p camel-component-rabbitmq --lib` each exit 0; existing
  stop/transport tests pass unchanged. (The rabbitmq unit test lives in the
  lib; its `tests/` suites need containers and are not a local worker gate.)
- `cargo fmt --check --all` exits 0; `cargo clippy` with `-D warnings` exits 0
  for the five packages.
- No consumer changes its decision for a bare error; the carry only adds the
  primary check.

- [x] 1.6

## Task 1.7: Declare the integration lanes for the newly touched crates

**Files:**
- `AGENTS.md` (modified)

**Steps:**
1. Add these rows to the `## COMPONENT LANES` fenced `lanes` block (one per
   line, exact `crate | mode | command` shape):
   - `camel-component-grpc | local | cargo test -p camel-component-grpc`
   - `camel-component-ws | local | cargo test -p camel-component-ws`
   - `camel-language-simple | local | cargo test -p camel-language-simple`
   - `camel-component-rabbitmq | local | cargo test -p camel-component-rabbitmq --lib`
     (runs the new carry test in the lib)
   - `camel-component-rabbitmq | docker | cargo test -p camel-component-rabbitmq`
     (its `tests/` tree starts real `rabbitmq:3.13-alpine` containers; the row
     runs only under `GATES_LANES=all`, and no CI workflow covers it today)
2. Place each row under a `# --- <reason>` comment naming this change (the
   file's existing style), so the rows are auditable.
3. Do not remove or reorder existing rows.

**Tests:** (name — arrange / act / assert; command; expected)
- `lane_rows_cover_touched_crates` — arrange the edited `AGENTS.md`; act with
  the five greps (`camel-component-grpc | local`, `camel-component-ws | local`,
  `camel-language-simple | local`, `camel-component-rabbitmq | local`,
  `camel-component-rabbitmq | docker`); assert each prints `1`. Do not chain
  the greps with `&&` (grep exits 1 on zero hits, which would obscure the
  result); compare the printed counts instead. Command:
  `grep -c '^camel-component-grpc | local |' AGENTS.md; grep -c '^camel-component-ws | local |' AGENTS.md; grep -c '^camel-language-simple | local |' AGENTS.md; grep -c '^camel-component-rabbitmq | local |' AGENTS.md; grep -c '^camel-component-rabbitmq | docker |' AGENTS.md`.
  Expected: `1` five times.
- `lane_rows_do_not_remove_existing_rows` — act with
  `git diff main -- AGENTS.md | grep -cE '^-[^-].*\|'`; assert it prints `0`
  (the lane edit is additive only). Command:
  `git diff main -- AGENTS.md | grep -cE '^-[^-].*\|'`. Expected: `0`.

**Acceptance:**
- The four rows are present exactly once with the stated modes (five rows for
  four crates: rabbitmq has a `local --lib` row plus a `docker` row).
- `bash scripts/gates-local.sh` (full, at STAGE 4) reports no
  `NO LANE for <crate>` line for the four crates and exits 0.
- `cargo fmt --check --all` exits 0 (AGENTS.md is not formatted by cargo; this
  confirms the tree stays clean).

- [x] 1.7
