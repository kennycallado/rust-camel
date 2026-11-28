# Design: camel-error-cleanup-context

## Approach

Slice 1 of the split adjudicated by `@experts/e_opus` (2026-11-28, session
`ses_dddbc5050ffegS0qDXsuWSgm8X`, ruling B). The full adjudication is preserved
at `.opencode/fleet/inbox/reference/sql-cleanup-context-2026-11-28/`. The ruling
says, verbatim in the parts this change implements:

> **Ruling: B.** The fix is a typed cleanup-context carry delta in `camel-api`.
> ... The carry goes on `CamelError`, not `TransactionError`. The cleanup
> payload reuses the existing `TransactionError::RollbackUncertain` /
> `CommitUncertain` and `TransactionOutcome::Detached` ... No new
> `TransactionError` variant is needed. The 604d row `Err(p).with_cleanup(u)`
> then compiles as written instead of being aspirational.
>
> The shape, in `crates/camel-api/src/error.rs` (a new variant on
> `#[non_exhaustive] CamelError`):
> ```rust
> #[error("{primary} (cleanup: {cleanup})")]
> WithCleanup {
>     #[source] primary: Box<CamelError>,
>     cleanup: TransactionError,
>     outcome: TransactionOutcome,
> },
> ```
> - Helper `fn with_cleanup(self, cleanup: TransactionError, outcome:
>   TransactionOutcome) -> CamelError`.
> - Accessors `primary(&self) -> &CamelError` and `cleanup(&self) ->
>   Option<(&TransactionError, TransactionOutcome)>`.
> - Classification rule: the manual `Clone`, ... and error-handler/
>   `onException` matching all **delegate to `primary`**. A `Timeout` must
>   still be routed as a `Timeout`. This is what keeps the ripple small.
> - `PipelineOutcome` is not changed.

Errata incorporated (same source, F1/F4/F4b/F6/F9): the `Clone` is
field-by-field and does NOT delegate (a delegating clone drops the cleanup
context); the classification pair is `classify()` / `variant_name()`; no
`kind()`/`name()` methods are added; no `PipelineOutcome::failed()` accessor;
the DSL `on_exceptions` matcher is structural and routes through `primary()`
with `WithCleanup` as a transparent wrapper, not a matchable kind; and the HTTP
delegation test uses a wrapped `Unauthenticated` (a bare Timeout already maps
to 500, so it cannot prove delegation).

## Shape and semantics

- `CamelError::WithCleanup { primary: Box<CamelError>, cleanup:
  TransactionError, outcome: TransactionOutcome }` with
  `#[error("{primary} (cleanup: {cleanup})")]` and `#[source]` on the primary.
- `with_cleanup` consumes the primary and boxes it. `primary()` returns the
  **innermost non-`WithCleanup`** error (a loop; self for any bare variant), so
  a structural consumer that calls it once can never land on another wrapper.
  `cleanup()` returns `Some((&cleanup, outcome))` for the carry's own
  (outermost) pair only; the single-carry contract is what slice 2 constructs
  per outcome, and a nested construction remains visible through Display and
  `source()` (the inner carry is the primary's source), never silently
  discarded.
- `classify()` and `variant_name()` delegate to `primary()`; the loop makes
  nested carries classify through to the innermost bare error.
- `Clone` clones the three fields explicitly; the cleanup context survives
  clone/redelivery/DLQ paths.
- No new `TransactionError` variant; no `PipelineOutcome` change; the ADR-0024
  §3.5 reply-channel adapter is untouched.

## Consumer audit (site → decision)

| Site | Decision |
| --- | --- |
| `crates/camel-api/src/error.rs` — `classify`, `variant_name`, `Clone`, variant table test | **rewrite**: new arms; classify/variant_name delegate; Clone field-by-field; `variant_name_covers_all_variants` row expects the delegated name and count grows 29 → 30 |
| `crates/camel-api/src/exchange.rs` — `Exchange::set_error` header projection (`CamelHttpResponseCode`/`CamelHttpResponseText`) | **rewrite**: match `error.primary()` so a carry over a failed HTTP call still sets the status headers; the `classify()` property line stays as-is |
| `crates/languages/camel-language-simple/src/evaluator.rs` — `business_code_value`, `business_kind_value`, `business_data_value` (`${exception.code}`/`.kind`/payload) | **rewrite**: match `primary()`; a wrapped business error must not evaluate to `Null` |
| `crates/languages/camel-language-simple/src/evaluator.rs` — `classify()`/`variant_name()` reads | **keep**: delegation makes them observe the primary |
| `crates/components/camel-mail/src/consumer.rs` — `variant_name()` reads | **keep**: delegation makes them observe the primary |
| `crates/components/camel-mail/src/consumer.rs` — `Err(CamelError::ChannelClosed) => RouteClosed` arm | **adapt**: classify the primary so a carry cannot mask a closed route |
| `crates/components/camel-redis/src/consumer.rs` — `Err(CamelError::ChannelClosed) => DeliveryOutcome::ChannelGone` | **adapt**: classify the primary so a carry cannot mask a gone handoff target |
| `crates/camel-processor/src/do_try.rs` — `CatchMatcher::matches` | **split**: `ByVariant` keeps (delegated `variant_name()`); `ByCode`/`ByBusinessKind` **rewrite** — they match `CamelError::Business` directly and must match the primary |
| `crates/camel-dsl/src/compile.rs` — `exception_kind_matches`; `ALL_CAMEL_ERROR_VARIANTS`; classification guard | **rewrite**: bind `let err = err.primary()` before the structural match; add `"WithCleanup"` as a transparent-wrapper set in the disjoint-union guard; counts 29 → 30 |
| `crates/components/camel-http/src/lib.rs` — `pipeline_error_to_reply` (by value) | **rewrite**: match on `e.primary()`; the variant fields are public, so a by-value site may destructure `WithCleanup { primary, .. }` — no new public accessor is invented |
| `crates/components/camel-component-grpc/src/consumer.rs` — `pipeline_error_to_status`, `src/server.rs` — `auth_error_to_status` | **rewrite**: same status-projection-through-primary rule |
| `crates/components/camel-ws/src/lib.rs` — `ws_upgrade_auth_error` | **rewrite**: same rule |
| `crates/camel-processor/src/error_handler.rs` — `match_policy`, `is_business`, business log helpers, `send_to_handler`'s terminal-ERROR suppression and business dispatch record | **rewrite**: policy predicates and every `Business` test observe `err.primary()`; a missed carry at `send_to_handler` would log `message`/`data` via Debug (lint-log-redaction) |
| `crates/camel-processor/src/circuit_breaker.rs` — `Ok(_) | Err(CamelError::Business { .. })` breaker-success arm | **rewrite**: test the primary; a wrapped business error must stay breaker-neutral |
| `crates/camel-processor/src/do_try_segment.rs` — `log_catch_business` | **adapt**: log the primary business payload |
| `crates/camel-core/src/shared/observability/adapters/tracer.rs` — breaker-neutral `Business`, `ExpressionFailed` span labels, `record_language_eval_failure` | **adapt**: unwrap to the primary before label extraction |
| `crates/camel-core/src/lifecycle/adapters/route_compiler.rs`, `route_helpers.rs` — `ConsumerStopping` graceful-stop checks | **adapt**: check the primary so a carry cannot defeat cancellation suppression |
| `crates/components/camel-direct/src/lib.rs` — `ConsumerStopping` error-log suppression | **adapt**: check the primary |
| `crates/components/camel-jms/src/consumer.rs` — `pipeline_channel_closed` | **adapt**: classify the primary so a carry cannot mask a closed pipeline |
| `crates/components/camel-rabbitmq/src/consumer.rs` — `RouteTransportLoss` nack decision | **adapt**: classify the primary; a missed carry must not nack with requeue=false and lose an at-least-once message |
| `crates/camel-core/src/lifecycle/application/commands.rs` — `Transaction(_) => e` kept intact | **keep**: construction-site passthrough of typed transaction errors; a carry is not constructed there |
| `crates/camel-core/src/lifecycle/application/runtime_bus.rs` — register-time error path | **keep**: register-time; no carry exists on that path |
| `crates/components/camel-component-api/src/network_retry.rs` — `is_retryable_camel_error` | **keep**: producer-side retry classification; never sees a segment outcome carry |
| `crates/components/camel-component-wasm/src/serde_bridge.rs` — `camel_error_to_wasm_error` | **keep**: the wasm bridge falls back to a stringified `ProcessorError`; slice 1 defines no wasm error mapping for the carry (documented limit, not a silent drop — Display names the cleanup) |
| `crates/camel-processor/src/choice.rs`, `filter.rs` — errors read from their own predicates | **keep**: these match errors raised locally by the predicate; a segment carry is not on that path |
| `crates/camel-cli/src/commands/test/scenario.rs` — auth path | **keep**: CLI scenario auth error mapping does not consume pipeline outcomes |
| `crates/camel-core/src/transacted_segment.rs` — precedence test helpers `tx_err` / `assert_failed_processor` | **keep in slice 1**: no carry is constructed yet; slice 2 (`rc-ngk4e`) routes them through `primary()` |
| `crates/components/camel-component-mcp/**` — `project_failure` business projection | **affected, deferred to mission 639 (owner)**: it matches `Business` directly, but this change must not edit the MCP crate; recorded so the master can enforce the follow-up |
| `crates/services/camel-otel` | **keep**: constructs `Config` errors only; labels flow through `classify()` |

Size check: the audit touches the runtime/handler layer (`camel-core`,
`camel-processor`, `camel-dsl`), the component-execution layer (`camel-http`,
`camel-grpc`, `camel-ws`, `camel-direct`, `camel-jms`, `camel-rabbitmq`) and —
via the internal `${exception.code}`/`.kind`/payload read path only — the
Languages layer (`camel-language-simple`). That is three layers beyond
`camel-api` by a strict count, one over the stated bound. The mission keeps it
in slice 1 because the Languages touch is an internal read path (no public
Languages surface, no new language feature); deferring it would leave
`${exception.code}` returning `Null` while slice 2 starts building carries — a
regression, not a smaller change. Recorded for the master's park review.

## Affected crates

- `camel-api`: variant, helper, accessors, delegating classification, clone,
  variant-table test, `set_error` header projection.
- `camel-dsl`: structural matcher through the primary; variant table 29 → 30.
- `camel-processor`: policy and doTry business matching, business-seam
  classification, breaker-neutrality, and catch logging through the primary.
- `camel-component-http`, `camel-component-grpc`, `camel-component-ws`:
  status projection through the primary.
- `camel-core`: tracer labels and cancellation checks through the primary.
- `camel-direct`, `camel-jms`, `camel-rabbitmq`, `camel-redis`, `camel-mail`:
  stop/transport classification through the primary.
- `camel-language-simple`: internal `${exception.*}` business reads through the
  primary.
- Tests: `camel-api`, `camel-dsl`, `camel-processor`, `camel-component-http`,
  `camel-component-grpc`, `camel-component-ws`, `camel-language-simple`,
  `camel-component-direct`, `camel-component-jms`,
  `camel-component-rabbitmq`, `camel-component-redis`, `camel-component-mail`,
  `camel-core` (plus the `camel-core` hexagonal-boundary lane and the
  `camel-test` sql deadline lane).

## Architecture boundaries

The carry is defined at the `camel-api` port/error surface and consumed by the
Runtime (`camel-core`), DSL (`camel-dsl`) and Components layers as a transparent
wrapper. The `on_exceptions` kind vocabulary and route semantics are unchanged;
HTTP/gRPC/WS status mapping and reply bodies are unchanged for bare errors. The
Languages layer contributes no public-surface change: only the internal
`${exception.code}`/`.kind`/payload read path now observes the primary. No
Services or Functions surface changes. `camel-component-sql` and the segment are
slice 2 and are not touched.

## Alternatives considered

- **Delegating `Clone`** (ruling's shorthand): rejected by erratum F1 — it would
  return a bare primary and silently drop cleanup context on clone paths.
- **Extending `TransactionError`**: forbidden by 604d.
- **Growing the change to include the segment carry**: forbidden by the mission
  sizing rule; it is slice 2 (`rc-ngk4e`), gated on this change.
