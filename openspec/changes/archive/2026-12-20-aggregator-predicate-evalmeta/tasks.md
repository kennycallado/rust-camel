# Tasks: aggregator-predicate-evalmeta

Single phase (mission 765 order). Workers: implement the Tests block EXACTLY
(name/arrange/act/assert); do NOT invent additional test design — if a needed
test is not specified, STOP and report `test-design-gap: <what>`. Write the
tests first, verify they fail, then implement until they pass.

Coverage disposition (explicit decision, r_glm ses_d6e14095cffeBfaxps0UYG31nl):
the requirement-body clause "embedded-path failure behaves like any other
route exception for `do_try`/`on_exception` matching" and the embedded
counting shapes (do_try-catch-before-arm not counted; surfaced-at-arm counted
once before handler recovery) are exercised TRANSITIVELY — the generic
dispatch machinery is canon-tested (route_compiler.rs:662-674 runs before
`match_policy`), and this change only alters the error's variant identity,
which IS asserted at the processor boundary (Task 1.2) and end-to-end on the
split reply (Task 1.3). No dedicated doTry-wrapped-aggregate test is added;
the suite keeps the no-invented-tests discipline.

## camel-processor

### Task 1.1: Thread per-condition language + trusted route meta into aggregator evaluation errors

**Files:**
- `crates/camel-processor/src/aggregator.rs` (modified)

**Steps:**
1. Change `CompiledAggregatorConfig.completion_predicates` from
   `Arc<[Arc<dyn Predicate>]>` to `Arc<[(Arc<dyn Predicate>, String)]>` — each
   compiled predicate is paired with its condition's `language` (taken from
   `CompletionCondition::PredicateExpr { language, .. }` inside
   `compile_completion_predicates`). `CompletionMode::Any` may mix languages,
   so the pairing is per-condition. Update `compile_completion_predicates`
   accordingly and KEEP its compile-time `create_predicate` error arm as
   `CamelError::ProcessorError(e.to_string())` (unchanged per blessed design).
2. Add a new pub struct beside `CompiledAggregatorConfig`:
   `pub struct AggregatorRouteMeta { pub route_id: String, pub verb: String,
   pub step_index: usize }` with `#[derive(Clone, Debug)]` and a doc comment
   stating: trusted compile-time route provenance (ADR-0032 operator config,
   never runtime exchange data) set by the camel-core construction sites via
   `with_eval_meta`; composed into a full `camel_language_api::EvalMeta` per
   condition at evaluation time (`language` from the stored condition
   language, `step_id = format!("{verb}#{step_index}")`, `target: None`).
3. Add field `route_meta: Option<AggregatorRouteMeta>` to `AggregatorService`,
   initialized `None` in `try_new`'s `Ok(Self { .. })`, and a pub builder
   beside `with_queue_metrics`:
   `pub fn with_eval_meta(mut self, route_id: impl Into<String>,
   verb: impl Into<String>, step_index: usize) -> Self` that sets
   `self.route_meta = Some(AggregatorRouteMeta { .. })` and returns `self`.
   Document the fallback contract on the method: callers that never call it
   (benches/tests, direct `new`/`try_new`) keep the legacy
   `ProcessorError(e.to_string())` evaluation-failure mapping.
4. Change `evaluate_completion_predicate` to
   `async fn evaluate_completion_predicate(
   predicates: &[(Arc<dyn Predicate>, String)], incoming: &Exchange,
   route_meta: Option<&AggregatorRouteMeta>) -> Result<bool, CamelError>`:
   for each `(predicate, language)` pair, map a `LanguageError` from
   `predicate.matches(incoming)` with an explicit
   `match route_meta { Some(m) =>
   camel_language_api::to_expression_failed(err, &EvalMeta {
   language: language.clone(), route_id: m.route_id.clone(),
   step_id: format!("{}#{}", m.verb, m.step_index), verb: m.verb.clone(),
   target: None }), None => CamelError::ProcessorError(err.to_string()) }`
   (the typed arm consumes the error; only the fallback arm renders it — no
   `Option::map`; ONE error binding `err` used in BOTH arms). Imports: extend
   the existing `use camel_language_api::{Expression, Language, Predicate};`
   (aggregator.rs:26) to `{EvalMeta, Expression, Language, Predicate}` — the
   TYPE is imported unqualified per ADR-0091 — and keep the FUNCTION call
   fully qualified as `camel_language_api::to_expression_failed(err, ...)`
   (functions are called via their module per ADR-0091; importing it while
   calling qualified would be an unused-import failure under `-D warnings`).
5. Update the single call site in `submit_with_claim` (~:810-811) to pass
   `self.route_meta.as_ref()`. Update the in-crate test helper
   `compile_test_completion` (~:1390) and the direct-call tests
   (`evaluate_completion_predicate_or_combines_any`,
   `evaluate_completion_predicate_size_only_returns_false`,
   `evaluate_completion_predicate_all_miss_returns_false`) for the pair-list
   signature, passing `None` as route meta — their semantics are unchanged.

**Tests:** (in `crates/camel-processor/src/aggregator.rs` `#[cfg(test)] mod`)
- `completion_predicate_non_bool_is_error` (ADAPTED — intent kept: a
  non-bool predicate is an error, never coerced): `#[tokio::test]` returning
  `()` (module style, `.unwrap()`/`.unwrap_err()`, no `?`). Arrange:
  `let mut config = AggregatorConfig::correlate_by("k")
  .complete_when_size(1).build().expect("valid aggregator config");`
  (a completion bound is MANDATORY — `try_build` fails without one,
  camel-api/src/aggregator.rs:384-392) then
  `config.completion = CompletionMode::Single(CompletionCondition::PredicateExpr
  { expr: "${body}".into(), language: "simple".into() });` (mutate-after-build
  precedent aggregator.rs:3073-3080 / splitting.rs:804-811); build
  `let mut svc = AggregatorService::try_new(config, tx, registry_with_simple(),
  cancel).expect("valid config").with_eval_meta("r1", "aggregate", 3)`; act
  `let err = svc.ready().await.unwrap().call(make_exchange("k", "X",
  "nonbool-body-value")).await.unwrap_err();` then assert the EXACT fields
  via a BORROW match — `let CamelError::ExpressionFailed { language,
  route_id, step_id, verb, class, .. } = &err else { panic!("wrong variant:
  {err:?}") };` with `language == "simple"`, `route_id == "r1"`,
  `step_id == "aggregate#3"`, `verb == "aggregate"`, `class ==
  ExpressionErrorClass::TypeMismatch` (fields, not message text; matching on
  `&err` keeps ownership — a by-value destructure moves the String fields and
  the later checks E0382); then assert `format!("{err}")` and
  `format!("{err:?}")` contain no `"nonbool-body-value"` (redaction holds on
  the mapped error). Command: `cargo test -p camel-processor
  completion_predicate_non_bool_is_error`. Expected before implementation:
  compile error (no `with_eval_meta`) — RED; after: pass.
- `completion_predicate_without_eval_meta_is_processor_error` (NEW sibling —
  fallback, keeps the old test's intent): same arrange (including
  `.complete_when_size(1)`) as above but WITHOUT
  `.with_eval_meta`; act same `call` with body `"x"`; assert
  `Err(CamelError::ProcessorError(msg))` with `msg.contains("bool")` (legacy
  shape: type-mismatch text, type names only; same `&err` borrow discipline
  as above). Command: `cargo test
  -p camel-processor completion_predicate_without_eval_meta_is_processor_error`.
- `completion_predicate_eval_error_propagates` (ADAPTED): direct-call form —
  `compile_test_completion` of `"${body} > 1"` simple, then
  `evaluate_completion_predicate(&compiled, &incoming, None)` →
  `Err(ProcessorError(_))` (fallback path through the direct evaluator).
  Command: `cargo test -p camel-processor completion_predicate_eval_error_propagates`.
- `completion_predicate_expr_completes_on_match` (EXISTING test, unchanged):
  pins the strict-bool match path of the MODIFIED canon scenario "completion
  predicate is strict" — MUST keep passing with zero edits.
- `evaluate_completion_predicate_or_combines_any`,
  `evaluate_completion_predicate_size_only_returns_false`,
  `evaluate_completion_predicate_all_miss_returns_false` (ADAPTED,
  semantics unchanged): pair-list + `None` meta arguments; same assertions as
  today. Command: `cargo test -p camel-processor evaluate_completion_predicate`.

**Acceptance:**
- `cargo test -p camel-processor` exits 0 (full crate, no regressions).
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- `cargo fmt --check -p camel-processor` exits 0.
- The compile-time arm of `compile_completion_predicates` still maps to
  `ProcessorError` (grep-visible, unchanged from main).

- [x] 1.1

## camel-core

### Task 1.2: Embedded Aggregate arm threads route provenance (compile-through proof)

**Files:**
- `crates/camel-core/src/lifecycle/adapters/step_compilers/splitting.rs` (modified)

**Steps:**
1. In the `BuilderStep::Aggregate` arm (~:556-583), after the existing
   `try_new` call and BEFORE/AFTER the `with_queue_metrics` conditional (same
   `let mut svc` binding), add unconditionally:
   `svc = svc.with_eval_meta(ctx.route_id.unwrap_or("(unassigned)"),
   "aggregate", step_index);` — unconditional (mirrors
   `step_resolution.rs::eval_meta`'s `"(unassigned)"` fallback) so id-less
   routes still get typed errors. `step_index` is the `compile_step` argument
   already in scope in this match.
2. Add the compile-through test below to the existing tests module of the
   same file (it has `languages_with_simple()`, `test_ctx(...)`,
   `StepCompilerRegistry`, and imports `BoxProcessorExt`, `OpaqueProcessor`,
   `PipelineOutcome` already; do NOT add a `tower::ServiceExt` import — the
   single fully-qualified call below would make it a dead `unused_imports`
   failure under the task's clippy gate). Set `ctx.route_id =
   Some("r9")` on the local `ctx` binding after `test_ctx(...)` returns it —
   make the binding `mut`. Invoke the compiled processor with the
   header-bearing exchange built in the Tests bullet below via
   `tower::ServiceExt::oneshot(processor, exchange).await`
   (fully-qualified `ServiceExt` precedent join_scope_baked.rs:422; no
   `tower::ServiceExt` import in this module).

**Tests:**
- `aggregate_completion_predicate_error_carries_route_meta`: arrange
  `test_ctx(...)` with `route_id: None` then `ctx.route_id = Some("r9")`,
  `languages_with_simple()` registry; config =
  `AggregatorConfig::correlate_by("id").complete_when_size(1)
  .build().expect("valid aggregator config")` then
  `config.completion = CompletionMode::Single(CompletionCondition::PredicateExpr
  { expr: "${body}".into(), language: "simple".into() });`; compiler
  registration: `let mut reg = StepCompilerRegistry::new();
  reg.register(Box::new(super::SplittingCompiler));` (the registry starts
  empty — without registration `compile_step` cannot match the step); act
  `reg.compile_step(BuilderStep::Aggregate { config }, 4, &ctx)` →
  `CompiledStep::Process { processor, .. }`, then
  build the exchange WITH the correlation header (HeaderName correlation
  fails before the predicate runs without it — aggregator.rs:1044-1055 vs
  the predicate eval at ~:805-811): `let mut msg =
  Message::new("nonbool-body-value");
  msg.headers.insert("id".to_string(), serde_json::json!("k1"));` then
  `tower::ServiceExt::oneshot(processor, Exchange::new(msg)).await`;
  assert `Err(CamelError::ExpressionFailed { .. })` with EXACT fields
  `route_id == "r9"`, `step_id == "aggregate#4"`, `verb == "aggregate"`,
  `language == "simple"`, `class == ExpressionErrorClass::TypeMismatch`
  (variant + fields, not message text). Command: `cargo test -p camel-core
  --lib aggregate_completion_predicate_error_carries_route_meta`. Expected
  before implementation: RED (fields absent → the assertion fails on
  route_id/step_id/verb, since the error is `ProcessorError`).

**Acceptance:**
- `cargo test -p camel-core --lib splitting` exits 0 (module + new test).
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- `cargo fmt --check -p camel-core` exits 0.

- [x] 1.2

### Task 1.3: Split-pipeline aggregate: provenance threading + one-shot metric + runtime proof

**Files:**
- `crates/camel-core/src/lifecycle/adapters/route_helpers.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_compiler_ext.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_controller.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs` (modified)

**Steps:**
1. `route_helpers.rs`: add `pub(super) step_index: usize` to
   `AggregateSplitInfo` (~:98) with a doc line: top-level ordinal of the
   Aggregate step (from `find_top_level_aggregate_requiring_split`), threaded
   so the split-pipeline construction can build `aggregate#{index}` step ids.
2. `route_compiler_ext.rs` (~:587): initialize the new field with
   `step_index: idx` in the single `AggregateSplitInfo { .. }` construction
   inside `detect_and_validate_route_split`.
3. `route_controller.rs` split-pipeline construction (~:1234-1244): after
   `try_new`, add
   `svc = svc.with_eval_meta(route_id, "aggregate", split.step_index);`
   (before the `with_queue_metrics` conditional is fine — same `mut svc`).
4. `route_controller.rs` split forward loop, the `submit_with_claim` `Err`
   arm at route_controller.rs:1453-1461 (NOT the `Pending Ok` send directly
   above it at ~:1444-1451): BEFORE that arm's existing
   `send_reply_or_b_prime` call, add
   `if let Some(m) = metrics_for_reply_drop.as_deref() {
   record_language_eval_failure(m, &route_id_for_metrics, &e); }` and import
   `record_language_eval_failure` from
   `crate::shared::observability::adapters::tracer` (pub(crate)). The
   helper's `ExpressionFailed`-only + route-id-equality guards prevent
   double-counting via reply-drop/b′ paths or foreign loops.
5. `route_controller_tests.rs`: add the runtime test below using the
   explicit direct-including registry arrange from the Tests bullet (NOT the
   `build_controller_with_components` helper, which lacks `direct`), plus
   `register_simple_language`, the `channel_sender` + `ExchangeEnvelope`
   dispatch pattern from ~:6778-6794, and `controller.cohort.open()`. Define a
   small test-local collector struct (e.g. `LabelCaptureCollector`) MIRRORING
   `RecordingCollector`'s 7 required `MetricsCollector` methods (no-op the
   rest), whose `record_counter(name, _value, labels)` pushes each call as
   `name:k=v:...` joined in label order — the existing `RecordingCollector`
   discards labels, so do NOT reuse it for the counter assertion.

**Tests:**
- `split_aggregate_predicate_failure_delivers_typed_reply_and_counts_once`:
  arrange a controller whose registry includes `direct` (the
  `build_controller_with_components()` helper registers timer/mock/log but
  NOT direct, and startup resolves the consumer by scheme —
  consumer_management.rs:24-38; mirror the explicit registration precedent
  route_controller_tests.rs:6742-6748): fresh
  `Arc<Mutex<Registry::new()>>` registering
  `camel_component_direct::DirectComponent::new()`, timer, mock, log, then
  `DefaultRouteController::new(registry, Arc::new(NoopPlatformService::default()))`;
  + `register_simple_language`,
  `controller.set_tracer_metrics(Arc::new(LabelCaptureCollector::default()))`
  (keep an `Arc` handle to the collector), route
  `RouteDefinition::new("direct:agg-in", vec![
  BuilderStep::DeclarativeSetHeader { key: "key".into(), value:
  camel_api::ValueSourceDef::Literal(camel_api::Value::String("order-1".into())) }, BuilderStep::Aggregate { config }, BuilderStep::To("mock:out".into())
  ]).with_route_id("agg-evalmeta")` where `config` =
  `AggregatorConfig::correlate_by("key")` built with
  `complete_on_timeout(Duration::from_secs(2))` then
  `config.completion = CompletionMode::Any(vec![
  CompletionCondition::PredicateExpr { expr: "${body}".into(), language:
  "simple".into() }, CompletionCondition::Timeout(Duration::from_secs(2)) ])`
  (timeout condition ⇒ split requirement; leading SetHeader is DELIBERATE so
  the aggregate's original ordinal is 1); `add_route`, `start_route`,
  `controller.cohort.open()`; act: clone `channel_sender`, create
  `(reply_tx, reply_rx)` oneshot, send ONE `ExchangeEnvelope { exchange:
  Exchange::new(Message::new("abandoned")), reply_tx: Some(reply_tx),
  in_flight_claim: None }`, RETAIN `reply_rx`, await
  `tokio::time::timeout(Duration::from_secs(5), reply_rx)`; assert (1) the
  reply is `Err(CamelError::ExpressionFailed { .. })` with EXACT fields
  `language == "simple"`, `route_id == "agg-evalmeta"`, `step_id ==
  "aggregate#1"`, `verb == "aggregate"`, `class ==
  ExpressionErrorClass::TypeMismatch` (variant + fields, not message text);
  (2) the collector recorded EXACTLY ONE `language_eval_failures_total`
  counter call with all four labels `language=simple`, `route=agg-evalmeta`,
  `verb=aggregate`, `class=type-mismatch`; then `stop_route` +
  `remove_route`. Command: `cargo test -p camel-core --lib
  split_aggregate_predicate_failure_delivers_typed_reply_and_counts_once`.
  Expected before implementation: RED (no `with_eval_meta` call at the split
  site → error is `ProcessorError` and no counter fires).

**Acceptance:**
- `cargo test -p camel-core --lib route_controller::tests` exits 0 (no
  regressions in the controller suite).
- `cargo test -p camel-core --lib` exits 0.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- `cargo fmt --check -p camel-core` exits 0.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`
  exits 0 (no new crate edges: camel-processor already depends on
  camel-language-api; camel-core already depends on camel-processor).
- `cargo test -p camel-core --lib --features test-support` exits 0 (the
  idempotent-reservation lane row triggered by camel-core changes).
- `cargo test -p camel-test --features integration-sql --test
  sql_deadline_ordering` exits 0 (the deadline-ordering lane row triggered
  by camel-core changes).

- [x] 1.3
