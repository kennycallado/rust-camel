# Design: aggregator-predicate-evalmeta

Probe + audit results (mission 765), then the fix design. bd: rc-dhppc.

## Probe findings

### The failing path

`crates/camel-processor/src/aggregator.rs`:

- `compile_completion_predicates` (~:1013) compiles every
  `CompletionCondition::PredicateExpr { expr, language }` via
  `lang.create_predicate(expr)` at `try_new` time and stores bare
  `Arc<dyn Predicate>` in `CompiledAggregatorConfig.completion_predicates`
  (~:156-163). The condition's `language` is used here and then dropped.
- `evaluate_completion_predicate` (~:1084), called from `submit_with_claim`
  (~:810-811, before the buckets lock), OR-combines the compiled predicates and
  maps a `LanguageError` to `CamelError::ProcessorError(e.to_string())` —
  the bug: no `EvalMeta`, no `to_expression_failed`.
- `AggregatorService::try_new` (~:338) / `new` (~:418) take
  `(config, late_tx, registry, cancel)`; `with_queue_metrics` (~:436) is the
  existing post-construction builder precedent (plain `Option` field set
  before clones — `BoxProcessor::new(svc)` / `Arc::new(svc)`).

### `EvalMeta` / `to_expression_failed` (camel-language-api `eval.rs`)

`EvalMeta { language, route_id, step_id, verb, target }` — all compile-time
configuration, never runtime exchange data. `to_expression_failed(err, &meta)`
builds `CamelError::ExpressionFailed { language, route_id, step_id, verb,
class, position, conversion, cause }`; class from `err.class()` (default
`Runtime`), cause = contractually redacted detail only (free-form payloads keep
`cause: None`). Redaction rules apply unchanged.

### camel-core `eval_meta` conventions (`step_resolution.rs:36`)

- `route_id = ctx.route_id.unwrap_or("(unassigned)")`.
- `step_id = format!("{verb}#{index}")`, index = step ordinal from the compile
  loop; threaded into every `compile_step(…, step_index, ctx)`.
- `target: None` for every predicate verb call site: `filter`, `loop while`,
  `catch when`, `catch on_when`, `finally on_when` (`control_flow.rs`),
  `validate` (`core.rs`), `split` (`splitting.rs:221`). A predicate returns a
  bool — there is no exchange-slot destination. Confirmed: the aggregator
  completion predicate also takes `target: None`.

### Verb conventions

Existing verbs are the DSL verb (occasionally phrase) naming the evaluating
step: `filter`, `validate`, `script`, `sort`, `split`, `loop while`,
`routing_slip`, `cache*`, `claim_check`. **Decision: verb = `"aggregate"`** at
both construction sites — the EIP is `BuilderStep::Aggregate`; step id becomes
`aggregate#{index}`.

### Construction sites (both camel-core, both own completion predicates)

1. **Embedded Aggregate arm** — `step_compilers/splitting.rs` ~:556-583.
   `AggregatorService::try_new(config, late_tx, ctx.languages, cancel)`.
   `ctx.route_id: Option<&str>` and the compile-loop `step_index: usize` are
   both in scope here. Index source: the `step_index` argument of
   `compile_step`.
2. **Split-processing pipeline construction** —
   `route_controller.rs` ~:1234-1244 (`AggregateSplitInfo` from
   `find_top_level_aggregate_requiring_split`, `route_compiler_ext.rs`
   ~:546-593). `route_id: &str` is a parameter. Index source: `idx` — the
   top-level ordinal returned by `find_top_level_aggregate_requiring_split` —
   which is currently discarded after `split_off`. **Decision: thread it as a
   new `pub(super) step_index: usize` field on `AggregateSplitInfo`** (single
   construction site `route_compiler_ext.rs:587`, so the churn is one field +
   one initializer).

**Does the Split path share completion-predicate evaluation?** The Split EIP
(`BuilderStep::Split` / `DeclarativeSplit` / `StreamSplit`) does NOT construct
an `AggregatorService` — its aggregation strategies are plain closures
(`multicast_aggregator` / split aggregation), which cannot fail with
`LanguageError`. The only two `AggregatorService` construction sites in
camel-core are the two listed above, and the `route_controller.rs` one is the
*split-processing pipeline serving a top-level Aggregate step* (same
`AggregatorConfig`, same `submit_with_claim` path). So yes — that site shares
completion-predicate evaluation and MUST thread route/step meta; the Split EIP
itself needs nothing.

### Direct `AggregatorService::new` / `try_new` callers (fallback surface)

`camel-processor/benches/aggregator.rs` (:48, :110),
`camel-core/src/lifecycle/adapters/route_controller_tests.rs` (:2501), and the
in-crate test harness. None pass route provenance today. **Decision: keep the
legacy `ProcessorError(e.to_string())` fallback when no meta was set** —
a required constructor argument would churn unrelated crates for no benefit;
the builder keeps every existing call site compiling bit-identically.

### Compile-time `create_predicate` error arm

`compile_completion_predicates` maps a compile-time
`LanguageError` to `ProcessorError`. **Decision: keep it, documented.** The
compile arm runs inside `try_new`, before the builder could attach route
provenance; mapping it would require a constructor signature change (out of
scope per the order — the bd AC is about evaluation errors). Compile errors
also surface at route-deploy time where route context is already implicit in
the operator's deploy log, unlike per-exchange evaluation errors which need
the typed diagnostics to be actionable in `do_try`/`on_exception`.

### Spec canon

`openspec/specs/language-value-boundary/spec.md` pins the typed-diagnostics
model ("Evaluation errors carry typed diagnostics", "Predicate errors
propagate", "Evaluation failure metrics"). The aggregator completion
predicate IS covered by canon: the requirement "Boolean language conditions
use predicate evaluation" (~:1548) pins the strict-bool migration and its
"non-boolean predicate result errors" scenario explicitly names the missing
`EvalMeta` as a pre-existing variant gap "filed as a follow-up" — THIS change
is that follow-up (r_glm plan review ses_d6e14095cffeBfaxps0UYG31nl
corrected the initial ADD-only read). Disposition: the delta carries BOTH
`## MODIFIED Requirements` (the legacy requirement restated in full with
every scenario header preserved; the non-boolean scenario's THEN scoped to
typed-with-provenance vs legacy-ProcessorError-without) and
`## ADDED Requirements` (the new diagnostics requirement). `skip_specs` not
used. The spec gate concluded BLESSED (cap: initial + 3 re-blesses, consumed
on the ADD-only shape); this delta amendment is a plan-stage fix from the
r_glm plan review and is covered by the plan-bless, whose hash supersedes
the spec blessing.

## Fix design

camel-processor (`crates/camel-processor/src/aggregator.rs`):

1. `CompiledAggregatorConfig.completion_predicates: Arc<[(Arc<dyn Predicate>, String)]>`
   — pair each compiled predicate with its condition's `language`
   (`CompletionMode::Any` may mix languages), so the mapping can name the
   language per condition.
2. New pub struct `AggregatorRouteMeta { route_id: String, verb: String,
   step_index: usize }` + `pub fn with_eval_meta(mut self, route_id: impl
   Into<String>, verb: impl Into<String>, step_index: usize) -> Self` on
   `AggregatorService`, stored as `route_meta: Option<AggregatorRouteMeta>`
   (default `None`, set before clones like `with_queue_metrics`). The service
   composes the full `EvalMeta` per condition at evaluation time
   (`language` from the stored condition language, `step_id =
   format!("{verb}#{step_index}")`, `target: None`) — a single service-level
   `EvalMeta` would misattribute the language for multi-language `Any` modes.
3. `evaluate_completion_predicate(predicates, incoming, route_meta)`: on
   `LanguageError` → `Some(meta)` ⇒ `to_expression_failed(err, &EvalMeta{…})`;
   `None` ⇒ legacy `ProcessorError(e.to_string())`. Non-predicate paths and
   correlation-expression evaluation are untouched.

camel-core:

4. `splitting.rs` Aggregate arm: after `try_new`, unconditionally
   `svc = svc.with_eval_meta(ctx.route_id.unwrap_or("(unassigned)"), "aggregate",
   step_index)` — unconditional (with the documented fallback id) so the typed
   mapping exists even for id-less routes, mirroring `eval_meta()`.
5. `route_helpers.rs` `AggregateSplitInfo` += `pub(super) step_index: usize`;
   `route_compiler_ext.rs:587` sets `step_index: idx`;
   `route_controller.rs` ~:1234 calls
   `svc = svc.with_eval_meta(route_id, "aggregate", split.step_index)`.
6. `route_controller.rs` split forward loop, the `submit_with_claim` `Err`
   arm (~:1453-1461): `record_language_eval_failure(metrics, &route_id_for_metrics, &e)`
   when metrics are configured (see blessing round 1 fix 2). Embedded path
   unchanged (the step loop already records).

No new crate edges (camel-processor already depends on camel-language-api;
camel-core already depends on camel-processor). Hexagonal boundary test
surface unchanged.

## Test design

- camel-processor (in `aggregator.rs` tests):
  - service-level `completion_predicate_non_bool_is_error` **adapted** (intent
    kept): failing predicate through a service with
    `with_eval_meta("r1", "aggregate", 3)` ⇒ assert
    `ExpressionFailed { language: "simple", route_id: "r1",
    step_id: "aggregate#3", verb: "aggregate", class: TypeMismatch, .. }` by
    variant and fields; rendered error contains no body value.
  - sibling `completion_predicate_without_eval_meta_is_processor_error`
    (fallback): no meta ⇒ `ProcessorError` (legacy message-text assertion is
    the point here).
  - `completion_predicate_eval_error_propagates` adapted to the `None`-meta
    fallback; direct-call tests updated for the pair list.
  - class propagation: the non-bool Simple error carries `TypeMismatch`
    end-to-end (asserted on the variant).
- camel-core:
  - compile-through test in `splitting.rs`: compile `Aggregate` (failing
    predicate, `ctx.route_id = Some("r9")`, index 4) → run the compiled
    processor with a non-bool body ⇒ `ExpressionFailed` with route `r9`,
    step `aggregate#4`, verb `aggregate`.
  - `AggregateSplitInfo.step_index` equals the top-level ordinal of the
    aggregate step (struct-level wiring assertion).
  - controller-level runtime test `split_aggregate_predicate_failure_delivers_typed_reply_and_counts_once`
    (route_controller_tests.rs): route `direct:agg-in` →
    `[SetHeader(key), Aggregate (top-level, completion Any[PredicateExpr "${body}" simple, Timeout 2s]), To("mock:out")]`
    with an explicit route id — the LEADING SetHeader step is deliberate: the
    split detector enumerates the original steps, so the aggregate's ordinal
    is 1 and the test would catch a hard-coded zero; dispatch ONE envelope via
    the route's `channel_sender` with a RETAINED reply receiver; await the
    reply ⇒ `Err(ExpressionFailed)` asserting language / route_id / step_id
    `aggregate#1` / verb `aggregate` / class `TypeMismatch` by fields (not
    message text); a label-capturing collector (records `name:k=v`, unlike
    `RecordingCollector` which discards labels) asserts exactly ONE
    `language_eval_failures_total` call with all four labels
    (`language=simple`, `route=<route id>`, `verb=aggregate`,
    `class=type-mismatch`). The forward-loop fix records the metric BEFORE
    `send_reply_or_b_prime`, so awaiting the retained reply synchronizes the
    counter assertion. Envelope dispatch harness precedent:
    route_controller_tests.rs:6778-6794.
- Bench/test callers compile unchanged (fallback covers them).

## Blessing round 1 fixes (e_gpt ses_d6e21dcdfffeJUhemnosVTdEq2, BLESS-WITH-FIXES)

1. **Split-path exception semantics — narrowed, not implemented.** The split
   forward loop delivers `submit_with_claim` errors straight to the envelope
   reply path (`route_controller.rs` ~:1453-1461 → `send_reply_or_b_prime`,
   rc-e2r9 contract); the owning route's `do_try`/`on_exception` never runs
   there, and that is pre-existing split-path semantics — NOT introduced by
   this change. Routing the error through the owning route's error handler
   would require retryable-step machinery the split loop does not have (out of
   scope; silent widening forbidden by the order). The spec now scopes the
   route-exception guarantee to the embedded path and pins the split-path
   transport verbatim-delivery + no-handler-matching.
2. **Split-path metrics — counted once at the split submission-failure site.**
   The step loop's `record_language_eval_failure` (route_compiler.rs:662-665)
   never sees a split-path error, and the helper's own route-id guard
   (`tracer.rs:241-243`) would reject a foreign loop anyway. Fix: the split
   forward loop's `submit_with_claim` `Err` arm (route_controller.rs
   ~:1453-1461) calls
   `record_language_eval_failure(metrics, &route_id_for_metrics, &e)` (guarded
   on metrics being configured) — exactly once, labeled with the owning route
   id; the helper's `ExpressionFailed`-only + route-id-equality guards make the
   b′/reply-drop paths and upstream loops double-count-free. Verified by a
   controller-level runtime test that dispatches ONE envelope with a RETAINED
   reply receiver and asserts BOTH the exact `ExpressionFailed` fields on the
   reply AND exactly one counter call with all four labels via a
   label-capturing collector (the existing `RecordingCollector` discards
   labels, so the test brings its own; the `AggregateSplitInfo` index
   assertion alone cannot prove emission).
3. **Fallback contract — redaction scoped to the typed path.** The delta's
   redaction guarantee now applies to the MAPPED `ExpressionFailed` only; the
   no-provenance fallback keeps the legacy `ProcessorError` message shape
   unchanged (a free-form payload may carry text as it historically did —
   preserving legacy behavior beats a retroactive redaction promise on a path
   this change does not own). The fallback scenario's GIVEN now names a
   non-boolean result (not every evaluation error is a type mismatch).

## Risks

- `ExpressionFailed` now reaches `do_try`/`on_exception` matchers that match
  `ProcessorError` for aggregator predicate failures — that is the intended
  behavior change (canon-aligned); `error-handler`/`error-taxonomy` canon
  treats evaluation errors as route exceptions.
- Metrics: `language_eval_failures_total` increments exactly once per
  top-level `ExpressionFailed` surfaced by the route step loop — aggregator
  predicate failures become countable (canon-aligned).
