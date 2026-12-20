# Error handling

Errors in rust-camel split into two mechanisms. **Disposition** decides what
happens to an exchange after a catch matches it. The **route-level error
handler** is the safety net that retries failed steps and routes exhausted
exchanges to a dead-letter endpoint. The two compose. They do not overlap.
Block-level `do_try` adds a third, local scope for a small group of steps.

## Error model

Every failure in the data plane is a `CamelError`. The enum lives in
`crates/camel-api/src/error.rs`. The table lists the variants routes meet most often; the enum is `#[non_exhaustive]` and carries more.

| Variant | Cause |
|---|---|
| `ProcessorError(String)` | A pipeline step failed. |
| `ProcessorErrorWithSource(String, ..)` | A step failed and the source error chain is kept. |
| `Io(String)` | An I/O operation failed. |
| `RouteError(String)` | A route lifecycle error. |
| `CircuitOpen(String)` | A circuit breaker rejected the exchange. |
| `Business { .. }` | A route raised a business fault (the `throw` step; see [ADR-0097](../adr/0097-business-error-envelope.md)). |
| `HttpOperationFailed { .. }` | An HTTP call returned an error status. |
| `ValidationError(String)` | Exchange validation failed. |
| `Unauthorized(String)` | Authorization denied the exchange. |
| `TypeConversionFailed` | A body conversion between types failed. |
| `ConfigValidation(ConfigValidationError)` | Route or context configuration is invalid. |
| `ConsumerStopping` | Route infrastructure is shutting down: the producer channel or semaphore is closing, an inline-dispatch consumer is stopping, or the pipeline was cancelled. This is a control signal, not a processing failure. |

`CamelError` is `#[non_exhaustive]`. New variants can arrive in any release
without a breaking change. Match with a `_` arm in downstream code. See
`crates/camel-api/CONTEXT.md`.

HTTP producer failures are typed. With `throwExceptionOnFailure=true` (the
default) and a status outside `okStatusCodeRange` (default `200-299`), the
`camel-http` producer raises `CamelError::HttpOperationFailed` carrying
`method`, `url`, `status_code`, `status_text`, and `response_body`. Recording
the error sets the `CamelHttpResponseCode` header (numeric) and the
`CamelHttpResponseText` header (string status text), so error handling reads
the typed value — never parse the status from the error message. See
[Exchange and Message](exchange-message.md) for the header contract.
`on_exceptions` status matching reads the typed `status_code`, never the
message, consistent with the cleanup-carry rule.

`Stop` is not a `CamelError`. A `stop` step ends the route as successful
control flow. The pipeline reports it as `PipelineOutcome::Stopped`, never as
`Err` ([ADR-0024](../adr/0024-pipeline-outcome-replaces-camel-error-stopped.md)).

## How errors propagate

A pipeline runs its compiled steps in sequence. See
[routes and pipelines](routes-pipelines.md). Each step returns
`Result<Exchange, CamelError>` to the executor. On `Err`, the executor calls
the route error handler before the loop continues.

The handler returns a disposition. The executor translates that disposition
into a `PipelineOutcome`. The full outcome algebra, and the adapter that maps
it back to `Result` at the Tower boundary, live on the
[routes and pipelines](routes-pipelines.md) page. This page covers only the
error path.

## Error disposition

Disposition is the per-catch decision. After a catch clause matches an error,
the handler picks one of three dispositions. The `ExceptionDisposition` enum
in `crates/camel-api/src/error_handler.rs` defines them.

| Disposition | Effect on the exchange | Effect on the pipeline |
|---|---|---|
| `Propagate` | Keep the error. | Abort. The outcome is `Failed`. |
| `Handled` | Clear the error. | Stop. The outcome is `Completed`. |
| `Continued` | Clear the error. | Advance to the next step. |

Disposition runs inside the pipeline loop. It is not the retry policy and it
is not the dead-letter channel. Those belong to the route-level error handler,
which runs first. When the handler exhausts its retries and (optionally) sends
the exchange to the dead-letter channel, it then applies the disposition. See
[ADR-0019](../adr/0019-error-disposition-pipeline-recovery.md).

The default disposition for a route-level `onException` clause is `Propagate`.
The default for a `do_try` catch clause is `Handled`.

## Business errors

The `throw` step raises `CamelError::Business`. The error handler classifies
it with `is_business` and never redelivers it. A clause-level or route-level
`retry` block produces zero redeliveries for a business error: the step runs
once, and no `CamelRedelivered` header is set. This is intentional, not a
defect.

The matched disposition still applies. A clause-level `handled_by` still
delegates. The clause's inline `steps` run for `Handled` and `Continued`
dispositions and are skipped by `Propagate`. `steps` and `handled_by` are
mutually exclusive on one clause.

The intent sources are the "business error observability and failure policy"
requirement in `openspec/specs/error-handler/spec.md` and
[ADR-0097](../adr/0097-business-error-envelope.md). Simple lookups read the
payload: `exception.kind` renders `business`, and `exception.code` and
`exception.business_kind` carry the business payload. See
[Simple](../languages/simple.md).

## Divergence from Apache Camel

When a `Handled` or step-level `Continued` disposition clears the error, this
runtime also clears `CamelExceptionCaught`. At a route boundary `Continued` maps
to `Propagate` and keeps the error. Java Camel keeps `EXCEPTION_CAUGHT` on the
exchange after a handled catch. To keep the caught exception, copy it inside the
catch body, for example into a user property. See
[ADR-0025](../adr/0025-outcome-aware-structural-eips.md).

`CamelExceptionHandled` is a Camel-compatibility marker; no core logic reads
it. Only a `Handled` disposition can set it, and only where it runs
`on_exception` steps through `handle_error()`: the `doTry` block and the
route-level `Handled` paths that execute `on_exception` steps. A `Handled` arm
that dispatches to the dead-letter channel clears the error without setting the
marker. `Continued` never sets it. An outer `Continued` does not remove a marker
that a nested `Handled` block set. See
[ADR-0025](../adr/0025-outcome-aware-structural-eips.md).

## Route-level error handler

The route-level `error_handler` wraps every step in a route. It is the safety
net. It does three jobs, in this order:

1. **Retry** the failed step with a redelivery policy.
2. **Route** the exchange to a dead-letter endpoint or a custom `handled_by`
   endpoint.
3. **Apply** the disposition from the matched `onException` clause.

Configure it with `ErrorHandlerConfig`. A global handler on `CamelContext`
covers routes that have no per-route handler.

### Dead Letter Channel

```rust,ignore
{{#include ../../../examples/error-handling/src/main.rs:basic-dlc}}
```

<details>
<summary>YAML equivalent</summary>

```yaml
routes:
  - id: "basic-dlc"
    from: "timer:route1?period=2000&repeatCount=1"
    error_handler:
      dead_letter_channel: "log:route1-dlc?showHeaders=true&showBody=true&showCorrelationId=true"
    steps:
      - set_header:
          key: "example"
          value: "basic-dlc"
      # The always_fail Rust closure maps to a registered bean in YAML.
      - bean:
          name: "always-fail"
          method: "process"
```

</details>

When a step fails and retries are absent or exhausted, the handler sends the
exchange to the DLC endpoint. The exchange keeps its error state and its
original message. The DLC is a fallback sink. It does not by itself stop the
route. The disposition still decides whether the pipeline aborts, stops, or
advances.

### Retry with backoff

```rust,ignore
{{#include ../../../examples/error-handling/src/main.rs:retry-backoff}}
```

<details>
<summary>YAML equivalent</summary>

```yaml
routes:
  - id: "retry-backoff"
    from: "timer:route2?period=2000&repeatCount=1"
    error_handler:
      dead_letter_channel: "log:route2-dlc?showHeaders=true&showBody=true&showCorrelationId=true"
      on_exceptions:
        - retry:
            max_attempts: 3
            initial_delay_ms: 50
            multiplier: 2.0
            max_delay_ms: 1000
    steps:
      - set_header:
          key: "example"
          value: "retry-backoff"
      # The fail_n_times Rust closure maps to a registered bean in YAML.
      - bean:
          name: "fail-twice-then-succeed"
          method: "process"
```

</details>

The `RedeliveryPolicy` drives the retry loop:

- `initial_delay` sets the wait before the first retry.
- `multiplier` scales the wait after each attempt.
- `max_delay` caps the wait.
- `jitter_factor` randomizes the wait to avoid thundering-herd retries.

Defaults are a 100 ms initial delay, a 2x multiplier, a 10 s cap, and no
jitter. See `crates/camel-api/src/error_handler.rs`. A retry that recovers the
exchange clears the error and the pipeline advances. A retry that exhausts
falls through to the DLC and then to the disposition. When the matched
clause sets `handled_by`, the exchange goes to that delegate endpoint
after retries exhaust instead of the DLC.

### OnException clauses

`onException` matches errors by variant or predicate. The first matching
clause wins. Each clause can carry its own retry, its own `handled_by`
endpoint, and its own disposition. Put broad clauses before specific clauses.
A broad clause first shadows the rest.

`handled_by` is a clause-level field, beside `kind`, `message_contains`,
`status_range`, `handled`, `continued`, `retry`, and `steps`. `status_range`
is an inclusive `"LO-HI"` string or a single status such as `"503"` (bounds
100-599; invalid ranges are rejected at load). It matches only
`HttpOperationFailed` by the typed `status_code` of the primary error, with a
cleanup-context carry transparent, and ANDs with the other clause fields.
`handled_by` delegates the failed
exchange to another endpoint. Retry and delegation compose: the failing
step is retried first, and the delegate runs once retries are exhausted.
With no `retry` block in the clause and no route-level `retry` block, the
step runs once and then delegates; no `CamelRedelivered` header is set.
When the route declares a `retry` block, a clause without its own inherits
it, and an error that matches no clause is retried by the route policy.

`handled_by` without `handled` or `continued` is a tap. The delegate
receives the failed exchange as a side effect, and the original error
propagates.

Three layouts are load errors:

- `handled_by` inside the `retry` block. The retry model rejects unknown
  fields, so the legacy `retry: {handled_by: ...}` layout fails to load.
  `dead_letter_channel` is the catch-all delegate at the route level.
- `steps` and `handled_by` on one clause. Loading fails with the typed
  `ConfigValidationError::OnExceptionStepsHandledByConflict`.
- A `to:` step inside a clause's inline `steps`, including nested inside
  another step. Loading fails with an error that names the step and points
  at `handled_by`. Route the exchange to another endpoint with the
  clause-level `handled_by` field instead.

### Catch-all clause (kind: "*")

The `kind: "*"` clause matches every error kind. Declare it last because
evaluation is first-match-wins. A specific clause declared before it keeps
precedence. Combining `kind: "*"` with `message_contains` narrows the clause
by message. Both conditions must hold.

The pattern `kind: "*"` with `handled: true` and a clause-level
`handled_by` gives the handler route full ownership of the HTTP response.
The handler sets the status through the `CamelHttpResponseCode` header, the
body, and custom headers. Custom headers must be string-valued.

```yaml
routes:
  - id: "catch-all"
    from: "direct:catch-all"
    error_handler:
      on_exceptions:
        - kind: "*"
          handled: true
          handled_by: "direct:shaper"
          retry:
            max_attempts: 1
    steps:
      - bean:
          name: "validate"
          method: "process"
  - id: "shaper"
    from: "direct:shaper"
    steps:
      - set_body:
          value: "shaped"
      - set_header:
          key: "X-Custom"
          value: "yes"
      - set_header:
          key: "CamelHttpResponseCode"
          value: "422"
```

Triage HTTP failures with `status_range` clauses first. The first matching
clause wins. The example handles client-fault responses in place and
delegates server-fault responses to a cleanup route: the 5xx clause is a
tap, so `server-fault` runs and the original error then propagates — set
`handled: true` on that clause to absorb it instead. The clause matches the
typed `status_code` of `HttpOperationFailed`; it never reads the message.

```yaml
{{#include ../../../examples/error-handling/routes.yaml:http-status-predicate}}
```

The classifier delegate route with a `choice` over `CamelHttpResponseCode`
remains the legacy alternative for outcomes the predicate cannot express (it
sees only the typed status, not the body). The `choice` lives inside the
delegate route's `steps`, never beside `handled_by` in the same clause. The
upper bound keeps 600+ out of the 5xx branch. Read the numeric
`CamelHttpResponseCode` header, never the rendered error message.

The `do_try` catch wildcard (`exception: ["*"]`) is the segment-scoped
equivalent. It applies within a `do_try` block instead of the whole route.

### Unmatchable startup error kinds

Startup fail-fast errors abort route compilation or creation. They never reach
the route error handler, so their `CamelError` variants are rejected as unknown
`on_exceptions` kinds: `EndpointUri` (endpoint-URI construction or merge at
YAML parse and route assembly) and `ConfigValidation` are the built-in
examples. `TemplateReload` is likewise unmatchable (audited): no built-in
route error handler receives it as `TemplateReload` — the surviving raise
sites are control-plane (endpoint creation, the route-start lifecycle build,
the reload lifecycle command), while the exchange-time paths that construct it
(dynamic endpoint creation, WASM host calls) discard or translate it, and the
per-exchange render path surfaces `CamelError::ProcessorError`.

`InvalidUri` is the deliberate exception that stays matchable. Besides
URI/parameter parsing at endpoint build (startup), the Redis component raises
it at exchange-processing time when a producer-side endpoint uses the
consumer-only `command=XREADGROUP`. The clause catches that rejection at
runtime. The public `Processor` contract permits any producer to surface
`CamelError` variants at exchange time, so runtime sources are not limited to
this example.

### Global error handler

Set a default handler on `CamelContext`. Routes without a per-route handler
use it.

```rust,ignore
ctx.set_error_handler(ErrorHandlerConfig::dead_letter_channel(
    "log:global-dlc",
))
.await;
```

This is Rust API only. YAML routes compile to the same RouteDefinition but cannot express registration logic. A global handler has no YAML field. Set it on `CamelContext` in Rust.

### Continued disposition in practice

The `continued` example shows the two mechanisms composing. The `onException`
clause sets the disposition. The error handler clears the error and the
pipeline advances to the next step. The DLC still receives the exchange for
auditing.

```rust,ignore
{{#include ../../../examples/error-handling/src/main.rs:continued-disposition}}
```

<details>
<summary>YAML equivalent</summary>

```yaml
routes:
  - id: "continued-disposition"
    from: "timer:route10?period=2000&repeatCount=1"
    error_handler:
      dead_letter_channel: "log:route10-dlc?showHeaders=true&showBody=true&showCorrelationId=true"
      on_exceptions:
        - kind: "ProcessorError"
          continued: true
          retry:
            max_attempts: 1
    steps:
      - set_header:
          key: "example"
          value: "continued-disposition"
      # The always_fail Rust closure maps to a registered bean in YAML.
      - bean:
          name: "always-fail"
          method: "process"
      - to: "log:route10-continued?showHeaders=true&showBody=true&showCorrelationId=true"
```

</details>

Use `Continued` when a step is non-critical and the route should keep moving
after it fails.

## doTry blocks

`do_try` is a local error-handling scope. It wraps a group of steps in a try
block with catch clauses and an optional finally clause. A handled catch does
not trigger the route-level error handler. The block stays a local island.
Unhandled errors bubble up to the route.

A catch body can fail too. When it fails, the catch error is the main error in
every disposition. Route-level kind matching and HTTP status mapping use the
catch error, so exception translation works. The original error is not lost
from logs and traces.
The `warn` record ("do_try catch block failed; catch error supersedes
original") carries `original_error` and `catch_error`, and an active span
records both errors. A failing `handled_by` delegate is different: it
propagates the original error as the main error, because the delegate is
infrastructure, not route code.

```rust,ignore
{{#include ../../../examples/do-try/src/main.rs:do-try-route}}
```

<details>
<summary>YAML equivalent</summary>

```yaml
routes:
  - id: "catch-by-variant"
    from: "direct:catch-by-variant"
    steps:
      - do_try:
          steps:
            # The always_fail Rust closure maps to a registered bean in YAML.
            - bean:
                name: "always-fail"
                method: "process"
          catch:
            - exception:
                - "ProcessorError"
              disposition: "handled"
              steps:
                - bean:
                    name: "log-marker"
                    method: "process"
```

</details>

See the [Do Try pattern page](../eip/do-try.md) for catch-by-variant,
catch-by-predicate, and finally clauses. The processor contract is in
`crates/camel-processor/CONTEXT.md`.

## doTry vs route-level error_handler

| Situation | Use |
|---|---|
| One step may fail and you want to repair it locally. | `do_try` with a catch clause. |
| All steps in the route share one error policy. | Route-level `error_handler`. |
| You need cleanup that runs on success and failure. | `do_try` with a `finally` clause. |
| You want to retry a failed step. | Route-level `error_handler` with `retry`. |
| You want to advance after a non-critical step fails. | Route-level `error_handler` with `Continued`. |

## Step lifecycle and drain

Stateful steps (aggregators, idempotent repositories, resequencers) own
background work that outlives a single `process()` call. They implement the
`StepLifecycle` trait.

When a route stops, the runtime drains stateful steps in this order:

1. Cancel consumer intake.
2. Force-complete aggregator buckets.
3. Cancel the pipeline token.
4. Join the consumer and pipeline tasks.
5. Call `shutdown(RouteStop)` on each stateful step.
6. Reset the cancellation tokens.

Shutdown errors are best-effort. A failing step does not block the rest from
draining. See [ADR-0022](../adr/0022-steplifecycle-trait-and-drain.md).

## Consumer failure supervision

A consumer that cannot continue returns an error from its task. The
RuntimeBus records the route as failed. An optional supervision policy then
restarts the whole route with backoff. Consumers retry transient external
failures inside their normal receive loop. They do not restart their own task
after a task-level failure. That decision belongs to the route control plane.
See [ADR-0007](../adr/0007-route-supervised-consumer-failure.md).

A supervision task in the runtime watches crashed routes and restarts them.
Enable it with `SupervisionConfig` on the context builder:

```rust,ignore
let ctx = CamelContext::builder()
    .supervision(SupervisionConfig {
        max_attempts: None,
        initial_delay: Duration::from_millis(500),
        backoff_multiplier: 2.0,
        max_delay: Duration::from_secs(4),
    })
    .build()
    .await?;
```

Supervision is a `CamelContext` concern, not a route field. Route YAML has
no supervision key. A route document that declares one fails to parse.

Configure supervision in `Camel.toml` with the `[supervision]` table:
`max_attempts`, `initial_delay_ms`, `backoff_multiplier`, and
`max_delay_ms`. See [Camel.toml schema](../configuration/schema.md). Or
configure it in code with `CamelContext::builder().supervision(config)`.
See [ADR-0007](../adr/0007-route-supervised-consumer-failure.md).

See `examples/auto-restart/` for a complete example.

## Examples

- `examples/error-handling/` covers the dead-letter channel, retry,
  `onException`, the continued disposition, the global handler, and the
  shorthand builder API.
- `examples/do-try/` covers catch by variant, catch by predicate, and finally
  cleanup.
- `examples/auto-restart/` covers supervised route restart with
  exponential backoff.
