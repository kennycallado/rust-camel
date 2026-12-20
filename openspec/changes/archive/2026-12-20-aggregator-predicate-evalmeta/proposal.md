# Proposal: aggregator-predicate-evalmeta

## Why

Mission 359 (rc-veg9m) migrated the aggregator completion path to
`create_predicate().matches()`. That migration left the error mapping
behind: `evaluate_completion_predicate` (`crates/camel-processor/src/aggregator.rs`)
maps a predicate failure to `CamelError::ProcessorError(e.to_string())`
because the aggregator has no `EvalMeta` and never calls
`to_expression_failed`. Every other language-evaluation surface (route step
compilers) surfaces typed `CamelError::ExpressionFailed` diagnostics —
language, route id, `{verb}#{index}` step id, class — per the
`language-value-boundary` canon. An aggregator completion-predicate
evaluation error is today a bare `ProcessorError` string with no class,
route, step, or verb metadata, so `do_try`/`on_exception` cannot match it by
variant and `language_eval_failures_total` never counts it.

bd: **rc-dhppc** (dependency rc-veg9m closed).

## What Changes

- camel-processor: `AggregatorService` gains a `with_eval_meta(route_id, verb, step_index)`
  builder (mirrors `with_queue_metrics`); per-condition language is stored with
  each compiled predicate; evaluation failures map through
  `camel_language_api::to_expression_failed` when route provenance is set.
  Direct `new`/`try_new` callers (benches/tests) keep compiling unchanged and
  keep the legacy `ProcessorError` fallback.
- camel-core: both construction sites thread route provenance — the embedded
  `Aggregate` arm in `step_compilers/splitting.rs` (verb `aggregate`, the
  compile-loop `step_index`, route id with the `(unassigned)` fallback) and the
  split-processing pipeline construction in `route_controller.rs` (route id
  param, `step_index` threaded through `AggregateSplitInfo`).
- Spec: ADD requirement (aggregator diagnostics) + MODIFY of the legacy
  "Boolean language conditions use predicate evaluation" requirement in the
  `language-value-boundary` capability (its non-boolean scenario is scoped:
  typed `ExpressionFailed` with provenance, legacy `ProcessorError` without;
  every scenario header preserved).
- Out of scope: the compile-time `create_predicate` error arm stays
  `ProcessorError` (documented in design.md); Split EIP aggregation strategies
  (they do not construct `AggregatorService`); non-predicate completion
  failure paths (Size/Timeout/Predicate closure); bucket/dedup/ordering
  semantics; no new exchange data in error messages (redaction rules apply).

## Acceptance criteria

- An aggregator `PredicateExpr` evaluation error surfaces as
  `CamelError::ExpressionFailed` with route id / `aggregate#{index}` step id /
  verb `aggregate` / condition language / `ExpressionErrorClass`, asserted by
  variant and fields, not message text.
- A language error with a class (type-mismatch / non-bool) propagates its
  class; no key or exchange-data leak in any rendered detail.
- Fallback proven: without route provenance the failure stays `ProcessorError`.
- camel-core wiring proven: the compiler threads route id + step index
  (compile-through processor test; `AggregateSplitInfo` index assertion).
- Affected crates: camel-processor, camel-core (only these two).

## Risk budget

Low: additive builder + error mapping. Acceptable: adapting the
`completion_predicate_non_bool_is_error` test to the typed variant (intent
preserved). Out of bounds: changing constructor signatures, touching other
crates, widening the compile-time error arm without an explicit order.
