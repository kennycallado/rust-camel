# Design: carry-primary-hooks

## Approach

Two production fixes and one audit. The carry (`CamelError::WithCleanup`) is
already traffic through the pipeline; the hooks below are the only remaining
*reachable* places that inspect the outer shape. Every other shape match in the
workspace is either already primary-routed, or the error it inspects cannot be
a carry because it is constructed after (or outside) the only carry point —
`SqlSegment::finalize`, which wraps the body error with
`with_cleanup(cleanup, outcome)`.

### 1. `DefaultRouteErrorHandler::retry_step` (bd `rc-ddw4c`)

`retry_step` currently synthesises a bare `CamelError::ConsumerStopping` at
three dispatch-cancelled hooks (`:386`, `:399`, `:460`). A carry over a
technical primary (neither business nor a graceful stop — for example
`ProcessorError`) reaches them: the route-compiler post-invoke short-circuit
deliberately does not fire for a non-graceful primary, and `is_business` does
not catch it either. The hook then returns a bare stop, losing that primary
and the cleanup context. (A carry over a **business** primary never reaches a
hook — `is_business` returns first — so the hook fix is about technical
primaries; the business form matters only to the retry decision below.)
Separately, a carried graceful stop with no live dispatch marker
(`dispatch_cancelled() == false`) enters the backoff loop and is redelivered,
both as the initial error and as a failed attempt's error.

The fix, all inside `retry_step` and its module-private helpers:

- `fn is_graceful_stop(error: &CamelError) -> bool` — `matches!(error.primary(),
  CamelError::ConsumerStopping)`. Module-private; `camel-processor` cannot
  depend on `camel-core`'s copy (dependency direction), and the helper text
  mirrors it exactly.
- `fn is_carry_graceful_stop(error: &CamelError) -> bool` —
  `matches!(error, CamelError::WithCleanup { .. }) && is_graceful_stop(error)`.
  The scope guard is deliberate: "no behaviour change for a bare error" — a
  bare `ConsumerStopping` keeps its pre-existing path.
- Before policy resolution, **after** `is_business`: a carry satisfying
  `is_carry_graceful_stop(incoming)` returns `RetryOutcome::Exhausted` with
  the **original error** and the **incoming policy id**. The carry is returned
  intact (primary, cleanup, outcome), so it is never redelivered and no fresh
  stop is constructed: the route-compiler exhaustion branch either
  short-circuits on it (dispatch cancelled) or passes the intact carry to the
  disposition handler.
- In the `PipelineOutcome::Failed(retry_err)` arm, next to
  `is_business(&retry_err)`: `is_carry_graceful_stop(retry_err)` returns
  `Exhausted { exchange: original, error: retry_err, policy }`. Without this,
  a graceful carry produced by a *retry attempt* is redelivered while attempts
  remain.
- At the three dispatch hooks, replace the synthesised error with
  `dispatch_cancel_error(incoming)`: a `WithCleanup` input is returned intact;
  a bare input still yields `CamelError::ConsumerStopping` exactly as today.
  At `:460` the incoming error is the failed attempt's `retry_err`; that is
  the carry whose primary/cleanup are the latest truth.
- A carry whose primary is **not** a graceful stop keeps the ordinary path:
  `is_business` already stops a business primary with zero redeliveries, and
  any other primary retries as before. The new branches do not intercept it.

The business and graceful branches are mutually exclusive (one primary cannot
be both), so their relative order is not observable; the scope guard is what
keeps bare behaviour exact. Test 2 checks that a carried business error comes
back as the same carry through the retry decision: the declarative engine
never redelivers a business error (existing policy), and the graceful branch
must not swallow it.

### 2. `project_failure` (bd `rc-6vsyd`)

`crates/components/camel-component-mcp/src/consumer.rs::project_failure`
matches `CamelError::Business { .. }` on the outer error. Change the scrutinee
to `error.primary()`; the two arms and the shared `business_envelope` helper
stay byte-identical. A bare error takes the same arm as before (its primary is
itself). `message`/`data` stay log-only — the envelope is still built by
`camel_api::error_projection::business_envelope` (no component-local copy).
Materialisation failures (which cannot be carries) take the same generic arm
as today.

### 3. Audit (the deliverable)

`rg 'CamelError::' crates/` minus tests was the starting list; every
`matches!`, `if let`, and `match` arm that inspects a `CamelError` value by
shape was collected (multi-line arms included; `#[cfg(test)]` modules and
`tests/`/`*_test.rs` files excluded). Classifications that delegate
(`classify()`, `variant_name()`, `primary()`) are carry-safe by the
`error-taxonomy` contract and are listed only where they are the mechanism.
The carry point is singular: `SqlSegment::finalize` in
`crates/camel-core/src/transacted_segment.rs`. A site is "reachable" only if a
pipeline error can arrive there *after* a transacted block finalised.

| # | Site | Shape | Ruling |
|---|---|---|---|
| 1 | `camel-api` `Exchange::set_error` (`exchange.rs:257`) | `if let ... = error.primary()` | carry-aware |
| 2 | `camel-api` `CamelError::classify` / `variant_name` (`error.rs:647`, `:695`) | `WithCleanup` → `primary()` | carry-aware by construction |
| 3 | `camel-api` `error_projection::business_envelope` | takes `code`/`kind`, matches nothing | N/A |
| 4 | `camel-core` `is_graceful_stop` (`lifecycle/adapters/route_helpers.rs:337`) | `error.primary()` | carry-aware |
| 5 | `camel-core` `send_reply_or_b_prime` (`lifecycle/adapters/route_helpers.rs:361`) | suppresses via `is_graceful_stop` | carry-aware |
| 6 | `camel-core` `record_language_eval_failure` (`tracer.rs:205`) | `e.primary()` | carry-aware |
| 7 | `camel-core` span exception annotation (`tracer.rs:458`, `:550`) | `e.primary()` before the `ExpressionFailed` arm | carry-aware |
| 8 | `camel-core` `run_steps` post-invoke / exhaustion (`lifecycle/adapters/route_compiler.rs:648`, `:704`) | `is_cancelled_failure` / `is_graceful_stop`, original outcome returned | carry-aware (`a173ce5d9`) |
| 9 | `camel-core` `finish_span_outcome` (`lifecycle/adapters/route_compiler.rs:865`) | passes `Failed(e)` through; `record_exception` reads `classify()`/`primary()` | carry-aware |
| 10 | `camel-core` `SpawnedSegmentStep` circuit-breaker gate (`lifecycle/adapters/route_compiler.rs:~1051`) | `cb.after_result` → `circuit_breaker.rs:283/:550` matches `e.primary()` | carry-aware |
| 11 | `camel-core` `transacted_segment` classification (`transacted_segment.rs:836`, `:872`, `:1114`, `:1161`) | `e.primary()` | carry-aware — this is the carry constructor |
| 12 | `camel-processor` `do_try::CatchMatcher::matches` (`do_try.rs:32`) | `err.primary()` before every matcher | carry-aware |
| 13 | `camel-processor` `do_try::chain_predicate_error` (`do_try.rs:72`) | inspects the predicate error it just built (`ExpressionFailed`) | unreachable — predicate error is constructed locally; the pipeline error is only chained as `cause` |
| 14 | `camel-processor` `do_try_segment` business projection (`do_try_segment.rs:22`) | `error.primary()` | carry-aware |
| 15 | `camel-core` `function_step` span status (`function_step.rs:74`–`:95`) | matches its own `FunctionInvocationError`-derived `ProcessorError` | unreachable — constructed by the invocation adapter; no transacted block between |
| 16 | `camel-core` `runtime_bus::register_route` (`runtime_bus.rs:362`) | `Transaction`/`RouteError` rewrap | unreachable — registration-time; no pipeline outcome |
| 17 | `camel-core` `canonical_to_route_definition` (`commands.rs:1067`) | `CamelError::Transaction(_)` passthrough | unreachable — compile-time |
| 18 | `camel-core` `enrich_intercept_error` (`step_compilers/endpoints.rs:27`) | `ComponentNotFound` rewrap | unreachable — compile-time |
| 19 | `camel-core` `hot_reload::drain` (`drain.rs:33`) | controller `RouteError` | unreachable — controller API, not a pipeline outcome |
| 20 | `camel-processor` `is_business` (`error_handler.rs:20`) | `error.primary()` | carry-aware |
| 21 | `camel-processor` `log_business_handled` / `_propagated` / delegate log (`error_handler.rs:31`, `:39`, `:78`) | `error.primary()` | carry-aware |
| 22 | `camel-processor` `match_policy` (`error_handler.rs:327`, `:818`) | `(p.matches)(err.primary())` | carry-aware |
| 23 | `camel-processor` `retry_step` dispatch hooks (`error_handler.rs:386`, `:399`, `:460`) and attempt arm (`:425`) | synthesise bare `ConsumerStopping`; the loop never inspects `retry_err` for a graceful primary | **FIXED** — preserve an incoming carry; a carried graceful stop (initial or from an attempt) is never redelivered |
| 24 | `camel-processor` `handle_step` / `handle_boundary` | no variant shape match (scan) | N/A |
| 25 | `camel-processor` `send_to_handler` (`error_handler.rs:976`) | `map(CamelError::primary)` | carry-aware |
| 26 | `camel-processor` `Marshal::call` request-borne mapping (`marshal.rs:159`) | `TypeConversionFailed` → `ValidationError` | unreachable — data formats construct the conversion error locally |
| 27 | `camel-processor` `cache_eip` capacity skip (`cache_eip.rs:257`, `:457`) | `repository.set` `Config` prefix | unreachable — cache-store error constructed by the repository |
| 28 | `camel-processor` `circuit_breaker` business neutrality (`circuit_breaker.rs:283`, `:550`) | `e.primary()` | carry-aware |
| 29 | `camel-component-mcp` `project_failure` (`consumer.rs:519`) | `Business` on the outer error | **FIXED** — `error.primary()` |
| 30 | `camel-component-grpc` `pipeline_error_to_status` (`consumer.rs:126`) | `e.primary()` | carry-aware |
| 31 | `camel-component-grpc` `apply_to` (`consumer.rs:57`) | kernel-auth `Unauthenticated` | unreachable — constructed before the pipeline runs |
| 32 | `camel-http` `pipeline_error_to_reply` (`lib.rs:3760`) | `e.primary()` | carry-aware |
| 33 | `camel-http` sse `classify_send_error` (`sse.rs:668`) | connect-phase send error | unreachable — client transport error, no block |
| 34 | `camel-ws` `ws_upgrade_auth_error` (`lib.rs:882`) | `e.primary()` | carry-aware |
| 35 | `camel-direct`/`jms`/`redis`/`mail`/`rabbitmq` channel-close helpers | `e.primary()` | carry-aware |
| 36 | `camel-component-api` `is_retryable_camel_error` (`network_retry.rs:391`) | bare variant matches | unreachable — only callers are `camel-master` reconcile/stop lifecycle errors; no transacted pipeline |
| 37 | `camel-redis` `is_transient_redis_error` (`transport_error.rs:482`–`:718`) | bare `Config`/`Io`/source walk | unreachable — redis driver errors |
| 38 | `camel-language-simple` business `code`/`kind` (`evaluator.rs:279`, `:289`) | `map(CamelError::primary)` | carry-aware |
| 39 | `camel-language-api` `is_expression_detail_cause` (`eval.rs:139`) | its own `ExpressionFailed` provenance | unreachable — input is the predicate error built by the mapper |
| 40 | `camel-component-wasm` `camel_error_to_wasm_error` (`serde_bridge.rs:234`) | variant→`WasmError` | unreachable — host→guest conversion errors; pipeline outcomes never cross into the guest |
| 41 | `camel-cli` scenario boot class (`test/scenario.rs:690`), intercept validation (`test/document.rs:876`) | boot/document-time classification | unreachable |
| 42 | `camel-dsl` `discovery`/`input_format`/`json`/`yaml`/`rest` | parse errors | unreachable — compile-time |
| 43 | `camel-integration-test` `boot_scenario` (`boot_scenario.rs:333`) | boot error rewrap | unreachable — boot-time |
| 44 | `camel-builder` `.on_exception` predicates | user predicate | carry-aware — invoked as `(p.matches)(err.primary())` by `match_policy` |
| 45 | `camel-core` `ready_with_backoff` (`lifecycle/adapters/route_helpers.rs:267`) | `pipeline.ready()` `CircuitOpen` | unreachable — readiness probe, not a pipeline call outcome; a carry is a `call` failure |
| 46 | `camel-core` route lookup (`context.rs:323`, `:787`) | `RouteError` "not found" | unreachable — control-plane lookup, no pipeline outcome |
| 47 | `camel-component-seda` `is_direct_startup_race` (`lib.rs:798`) | `EndpointCreationFailed` / `EndpointCreationFailedWithSource` on the outer error | **FIXED** — classify `err.primary()` and pass it to the marker walks (a carry's `source()` also exposes the primary, but the outer variant match failed before) |
| 48 | `camel-component-seda` `marker_in_source_chain` (`lib.rs:711`) | typed marker walk over the source chain | carry-safe through row 47 (it receives the primary; on a carry it previously returned `None` because the outer variant did not match). Its public callers `is_seda_terminal_config_error` / `is_no_active_consumers_gate` still inspect the outer shape; their only production callers pass creation-time causes (see row 53) or the primary from row 47, so no carry reaches them directly today |
| 49 | `camel-jms` `is_bridge_transport_error` (`component.rs:2229`) | `ProcessorError` prefix on a bridge-client error | unreachable — bridge transport/client errors created by the JMS producer/consumer; no transacted block between |
| 50 | `camel-cxf` private `is_bridge_transport_error` (`consumer.rs:188`) | same bridge-error class | unreachable — CXF consumer bridge error |
| 51 | `camel-dsl` `assert_error_variant` helper (`compile.rs:1146`) | `let err = err.primary();` before the variant map | carry-aware |
| 52 | `camel-component-grpc` `server.rs:483` | `e.primary()` before the `Unauthenticated`/`AuthProviderUnavailable` arms | carry-aware |
| 53 | `camel-cli` `is_deterministic_transport_failure` (`commands/job/mod.rs:1919`) | `InvalidUri` on an endpoint/producer creation cause | unreachable — the cause is built by `create_endpoint`/`create_producer`, never by a pipeline call |
| 54 | `camel-processor` `ErrorHandlerService::call` second retry loop (`error_handler.rs:823`–`:891`) | `is_business(&err)` / `is_business(&retry_err)` only; no graceful-carry check and no dispatch token | unreachable in the workspace — every constructor is a test (`camel-test` harness + `business_error_policy_test`); route pipelines use `DefaultRouteErrorHandler::retry_step`. Recorded so a future production user does not inherit the old redelivery shape |

No other match on a carry-capable error exists outside test code. The scan
included multi-line arms and `#[cfg(test)]` items were excluded by their
attribute (not by truncating the file at the first `cfg(test)` occurrence —
several crates carry `#[cfg(test)] use` lines early, which an earlier scan
pass had misread as a test-module boundary).

### Test 5 (`audit_table_has_no_unexplained_bare_match`)

Dropped as a test name. A Rust test that asserts the table is complete would
have to re-implement the source scan with a hard-coded site list — it would
assert its own list, not the workspace, and rot on every unrelated edit. The
order permits dropping the name when a doc-style test cannot assert something
real; the table above is the deliverable instead.

## Tests

| Test | Crate | Assertions |
|---|---|---|
| `retry_step_does_not_retry_a_carried_graceful_stop` | camel-processor | `dispatch_cancelled()` false, retry backoff configured; zero step invocations; `Exhausted` with policy `Some(PolicyId(0))`; error is `WithCleanup` with primary `ConsumerStopping`, cleanup `RollbackUncertain { datasource: "pg" }`, outcome `Detached` |
| `retry_step_does_not_redeliver_a_carried_graceful_stop_from_an_attempt` | camel-processor | `dispatch_cancelled()` false, backoff configured; the first attempt returns `WithCleanup { primary: ConsumerStopping, .. }`; exactly one invocation; `Exhausted` with that carry intact |
| `retry_step_still_retries_a_carried_business_error` | camel-processor | `dispatch_cancelled()` false, retry backoff configured; the carry over `Business` takes the ordinary business rule (zero redeliveries) and comes back as the same `WithCleanup` with `code`/`kind` intact and policy preserved — the graceful branch does not swallow it |
| `retry_step_graceful_rule_is_scoped_to_a_stop_carry` (extra) | camel-processor | carried `ProcessorError` with `Completed` double → one invocation, `Recovered`; bare `ConsumerStopping` with `Completed` double → one invocation, `Recovered`; direct helper checks pin `is_carry_graceful_stop` on carried-stop / carried-technical / bare |
| `retry_step_dispatch_hook_preserves_a_carried_technical_error` (extra) | camel-processor | `dispatch_cancelled()` on the first check; incoming `WithCleanup { primary: ProcessorError, .. }`; zero invocations; the original carry is returned, not a bare `ConsumerStopping` (today's bug) |
| `retry_step_dispatch_hook_preserves_a_carry_between_attempts` (extra) | camel-processor | cancelled on the second check (after the backoff sleep); zero invocations; the initial carry is returned intact |
| `retry_step_dispatch_hook_preserves_a_carry_after_an_attempt` (extra) | camel-processor | cancelled on the third check (after a failed attempt); one invocation; the attempt's carry is returned intact |
| `retry_step_dispatch_hook_still_synthesises_stop_for_a_bare_error` (extra) | camel-processor | cancelled on the first check; bare `ProcessorError` in → bare `ConsumerStopping` out (bare behaviour unchanged) |
| `mcp_projects_a_carried_business_error_as_the_business_envelope` | camel-component-mcp | `project_failure(carried_business)` == `business_envelope(code, kind)`; no `message`/`data` keys; not the internal body |
| `mcp_projects_a_bare_business_error_unchanged` | camel-component-mcp | `project_failure(bare_business)` == `business_envelope(code, kind)`; a carried non-business error still yields `INTERNAL_ERROR_BODY` |
| `is_direct_startup_race_sees_the_primary_of_a_carry` (audit fix) | camel-component-seda | bare `EndpointCreationFailed` → true; the same error inside `WithCleanup` → true; bare and carried `EndpointCreationFailedWithSource` whose gate marker sits beyond the bounded walk → true; a carried gate-marker rejection inside the walk stays false |

Both crates' retry/projection tests are in-crate unit tests
(`#[cfg(test)] mod tests`): the functions under test are private, and the
wire-level projection tests in
`crates/components/camel-component-mcp/tests/error_projection_test.rs` cannot
construct a carry without a SQL transaction (Docker lane, CI-owned). The seda
predicate is public but its unit tests live in the crate's existing test
module.

## Alternatives considered

- **Fix only the two named sites, no audit** — rejected: the order makes the
  audit the deliverable, and the defect class is "matches the outer shape".
- **Unconditional `is_graceful_stop` in `retry_step`** — rejected: it would
  change the bare `ConsumerStopping` path (a bare stop would stop being
  redelivered), violating "no behaviour change for a bare error". The scope
  guard restricts the rule to the carry.
- **Preserve only graceful carries at the hooks** — rejected: leaves bd
  `rc-ddw4c`'s technical-primary loss in place.
- **Key the graceful rule on the outer `WithCleanup` alone** — rejected: a
  carried business/technical error would be swallowed by the stop branch; the
  rule reads the primary and the guard is only there to keep bare behaviour. 
- **File the seda predicate as a follow-up instead of fixing it** — rejected:
  the callers classify real pipeline send results (CLI test runner, job,
  integration-test adapters), so the carry is reachable; the fix is one
  scrutinee change and a bare error keeps the same answer.
- **Fix `is_retryable_camel_error` defensively** — rejected: no carry can
  reach it; changing a public helper's contract without a reachable defect is
  out of scope.
- **A lint/xtask rule for "shape match on CamelError"** — rejected: the
  legitimate bare matches (constructors, compile-time, transport errors) are
  the majority; a lexical lint cannot distinguish them and would need a
  suppression list larger than the audit.

## Affected crates

- `camel-processor` — `error_handler.rs` (fix + tests).
- `camel-component-mcp` — `consumer.rs` (fix + tests).
- `camel-component-seda` — `lib.rs` (audit fix in `is_direct_startup_race` + one test).
- `openspec` — deltas for `error-taxonomy` and `mcp-component`.

No DSL, core, component-api, service, or language behaviour changes; no new
dependency; no public API; no schema, metric or label change.

## Architecture boundaries

`camel-processor` sits below `camel-core` (ADR-0024 error-handler layer); the
local graceful-stop helper avoids a reversed dependency. `camel-component-mcp`
stays a component: it consumes `camel-api` (the shared projection helper) and
touches no concrete core adapter (`lint-component-deps`). The change is
runtime-plane only; no control-plane command, journal entry, or route
definition shape changes.
