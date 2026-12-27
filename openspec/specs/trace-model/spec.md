# trace-model Specification

## Purpose
The distributed trace model. A route execution opens a root span, structural
segments emit nested step spans, splitter fragments nest under the splitter
step, the sampler is parent-based, and failed spans record an exception event.
## Requirements
### Requirement: Route execution opens a route root span

Every traced route execution SHALL open a root span named `{route_id}` at pipeline entry, before the first step starts.

- When the incoming exchange carries no valid span context, the root span starts a new trace.
- When the incoming exchange carries a valid span context (for example a `direct:` sub-route invocation), the root span SHALL be a child of that context.
- The root span SHALL end after the last step completes, with a status reflecting the pipeline result.
- The exchange context SHALL be restored to the entry context when the pipeline returns an exchange (success outcomes).

#### Scenario: Fresh route entry starts a new trace

- **Given** a route `effisNorm` with tracing enabled and an exchange whose `otel_context` has no valid span
- **When** the pipeline processes the exchange
- **Then** a span named `effisNorm` exists with no parent, and every step span of the execution is its descendant

#### Scenario: Nested entry via direct sub-route

- **Given** a `direct:sub` route invoked from a step of a caller route with a live active span
- **When** the sub-route pipeline processes the exchange
- **Then** the sub-route root span is a child of the caller's step span, in the same trace

#### Scenario: Entry context restored on pipeline exit

- **Given** an exchange entering a pipeline with a valid entry context
- **When** the pipeline completes
- **Then** the returned exchange carries the entry context, not the route root span

#### Scenario: Empty traced route still opens a root span

- **Given** a traced route compiled with zero steps
- **When** the pipeline processes an exchange
- **Then** a root span named `{route_id}` is recorded with a success status, and the entry context is restored

### Requirement: Structural segments emit step spans

Each `CompiledStep::Segment` step (split, streaming split, multicast) SHALL emit a step span with the same shape as a process step span, opened by `run_steps` when tracing is enabled.

- The segment span SHALL be a child of the route root span.
- The exchange context SHALL carry the segment span for the duration of the segment execution, and be restored to the route root context afterwards on outcomes that carry an exchange (`Completed`/`Stopped`). This applies to every segment attempt, including error-handler retries invoked through `RetryableStep::invoke`.
- On `PipelineOutcome::Failed`, the segment span SHALL set error status and record the `exception` event.

#### Scenario: Splitter segment nests fragment processing under its span

- **Given** a traced route whose split step compiles as a segment that produces fragments driving sub-routes
- **When** the segment runs
- **Then** a step span exists for the segment as a child of the route root, and each fragment's sub-route root span is a child of the segment step span

#### Scenario: Segment restores root context after completion

- **Given** a traced route with a segment step followed by another step
- **When** the segment completes and the next step starts
- **Then** the next step's parent is the route root span

#### Scenario: Retried segment attempt keeps fragment containment

- **Given** a traced segment that fails on its first attempt and the route error handler retries it through `RetryableStep::invoke`
- **When** the retry attempt runs fragment sub-routes
- **Then** each retry fragment's sub-route root span is a child of the retry attempt's segment span, never of the route root

### Requirement: Step spans nest under the route root

Each step span SHALL be a child of the route root span, not of the previous step span.

- The step span SHALL be the active context for the duration of its inner processor call, so split fragments and synchronous sub-route invocations nest under the step.
- After the inner processor call returns an exchange (success outcomes), the exchange context SHALL be restored to the route root context before the next step runs. An error return carries no exchange; the step span closes with the error status.

#### Scenario: Steps are siblings under the root

- **Given** a traced route with steps 0..2
- **When** the pipeline processes an exchange
- **Then** all three step spans have the route root span as parent, and each starts within the root span's time window

#### Scenario: Step context restored for the next step

- **Given** two consecutive traced steps in a route
- **When** step 0 completes and step 1 starts
- **Then** step 1's parent is the route root span, and step 1 starts after step 0 ends but before the root ends

### Requirement: Splitter fragments nest under the splitter step

Fragment exchanges created by a split SHALL inherit the live splitter step span context, so fragment processing spans are children of the splitter step span within one trace.

#### Scenario: Split fan-out stays in one trace

- **Given** a route whose splitter step produces N fragment exchanges, each driving a traced sub-route
- **When** all fragments complete
- **Then** every sub-route root span is a child of the splitter step span, and all spans share the triggering execution's trace

### Requirement: Sampler is parent-based

The configured sampler SHALL be wrapped in `Sampler::ParentBased`, so child spans
respect the parent sampling decision. Inside the parent-based root delegate, the
sampler SHALL first honour links (a parentless span built with links follows the
first link's sampled flag), then apply route exclusion: when the platform
configuration declares `exclude_routes` glob patterns under
`[observability.otel]`, a parentless root span whose creation attributes contain
a `route_id` matching any pattern (full match, case-sensitive) SHALL be dropped.
Non-matching roots and spans without a `route_id` attribute SHALL use the
configured root sampler unchanged. Each configured pattern SHALL compile as a
glob at configuration load; an invalid pattern SHALL fail the load with
`CamelError::Config` naming the pattern. An empty `exclude_routes` list SHALL
leave sampling behaviour identical to the unconfigured behaviour. Route
exclusion SHALL NOT change metrics recording.

#### Scenario: Unsampled parent records no child spans

- **Given** a sampler built with a ratio-based root and an exchange arriving with a valid but unsampled parent context
- **When** `should_sample` is evaluated for a child span of that parent
- **Then** the decision is `Drop`, deterministically, without any exporter or network

#### Scenario: Sampled parent keeps children

- **Given** an exchange arriving with a sampled parent context
- **When** `should_sample` is evaluated for a child span of that parent
- **Then** the decision is `RecordAndSample` regardless of the configured root ratio

#### Scenario: All configured sampler variants wrap parent-based

- **Given** each `OtelSampler` variant (`AlwaysOn`, `AlwaysOff`, `TraceIdRatioBased`)
- **When** `to_sdk_sampler` converts it
- **Then** the result is a parent-based sampler delegating to that root

#### Scenario: Excluded route root is dropped

- **Given** a sampler configured with `exclude_routes = ["skip-request*"]` and an always-on root
- **When** `should_sample` is evaluated for a parentless root whose creation attributes contain `route_id = "skip-request"`
- **Then** the decision is `Drop` and no exporter or network is involved

#### Scenario: Non-excluded route root keeps the root sampler decision

- **Given** a sampler configured with `exclude_routes = ["skip-request*"]` and an always-on root
- **When** `should_sample` is evaluated for a parentless root whose creation attributes contain `route_id = "orders-in"`
- **Then** the decision is `RecordAndSample`

#### Scenario: Sampled parent wins over exclusion

- **Given** a sampler whose `exclude_routes` matches the route and an exchange arriving with a sampled parent context
- **When** `should_sample` is evaluated for a child span of that route
- **Then** the decision is `RecordAndSample` (parent-based semantics are preserved)

#### Scenario: Linked root follows its origin's sampling decision

- **Given** a sampler whose `exclude_routes` matches the route and a parentless root built with a link to an unsampled origin span context
- **When** `should_sample` is evaluated for that linked root
- **Then** the decision is `Drop` (the link's sampled flag governs before exclusion is consulted)

#### Scenario: Invalid pattern fails configuration load

- **Given** a platform configuration declaring `[observability.otel] exclude_routes = ["[unclosed"]`
- **When** the configuration is loaded
- **Then** the load fails with `CamelError::Config` and the message names the invalid pattern

#### Scenario: Empty exclusion list preserves behaviour

- **Given** a platform configuration with `exclude_routes` absent or empty
- **When** roots are sampled for any route id
- **Then** every decision equals the decision of the configured root sampler alone

#### Scenario: Excluded route still records metrics

- **Given** an excluded route executing exchanges with a metrics collector attached
- **When** the exchanges complete
- **Then** exchange-count and duration metrics for that route are recorded exactly as for a non-excluded route

### Requirement: Failed spans record the exception event

A span whose processing fails SHALL record an event named `exception` with attributes `exception.type` and `exception.message`, in addition to setting the error status. The previous non-standard `error` event SHALL NOT be emitted.

#### Scenario: Error step emits exception event

- **Given** a traced step whose inner processor returns an error
- **When** the step span completes
- **Then** the span carries exactly one event named `exception` with a non-empty `exception.type` and `exception.message`, and its status is error

#### Scenario: Failed pipeline root records exception

- **Given** a traced route whose pipeline fails
- **When** the route root span completes
- **Then** the root span status is error and it records an event named `exception` with `exception.type` and `exception.message`

### Requirement: No duration attribute on spans

Spans SHALL NOT carry a `duration_ms` attribute; duration is derived from span timestamps.

#### Scenario: Step span omits duration_ms

- **Given** a traced step that completes
- **When** the exported span is inspected
- **Then** no attribute named `duration_ms` exists, while the `camel_tracer` log field `duration_ms` is still recorded

#### Scenario: Root span omits duration_ms with route attributes

- **Given** a traced route declaring valid `trace.attributes`
- **When** the exported root span is inspected
- **Then** no attribute named `duration_ms` exists on the root span, and the
  span keeps its start and end timestamps as the sole duration source

### Requirement: Step span names identify the DSL step

Step and segment spans SHALL be named `{route_id}:{label}`, where `label` is
derived at compile time from the originating `BuilderStep`: the kebab-case EIP
name for structural steps (`log`, `filter`, `split`, …) or the endpoint
component scheme for endpoint steps (`to:http`, `to:direct`, …). When no
label is derivable (anonymous processors), the name SHALL fall back to
`{route_id}:step-{index}`. Labels SHALL NOT include full URIs, headers, or
exchange payload data.

#### Scenario: Endpoint step is named by component scheme

- **GIVEN** a traced route with a `.to("direct:tree-sub")` step at index 1
- **WHEN** the pipeline processes an exchange
- **THEN** that step's span is named `{route_id}:to:direct`

#### Scenario: Structural step is named by EIP

- **GIVEN** a traced route with a splitter step
- **WHEN** the segment span opens
- **THEN** the segment span is named `{route_id}:split`

#### Scenario: Anonymous processor falls back to positional name

- **GIVEN** a traced route whose step 0 is an opaque `.process(closure)`
- **WHEN** the pipeline processes an exchange
- **THEN** step 0's span is named `{route_id}:step-0`

### Requirement: step_id attribute removed from step spans

Step and segment spans SHALL NOT carry a `step_id` attribute. The `step_index`
attribute SHALL remain as the positional attribute; the span name carries the
step identity.

#### Scenario: Attribute set excludes step_id

- **GIVEN** a traced step span
- **WHEN** its attributes are inspected
- **THEN** `step_index` is present and `step_id` is absent

### Requirement: Step span kind reflects endpoint semantics

`.to(...)` process step spans SHALL carry an OTel `SpanKind` derived at
compile time from the authored endpoint URI scheme: outbound messaging
schemes (kafka, jms, activemq, artemis, mqtt) SHALL map to
`SpanKind::Producer`; outbound request/response and database schemes
(http, https, grpc, grpcs, ws, redis, opensearch, sql, surrealdb, cxf,
llm, mcp) SHALL map to `SpanKind::Client`; local execution schemes
(direct, seda, timer, and other non-endpoint schemes) and scheme-less
URIs SHALL map to `SpanKind::Internal`. All non-`.to` process steps (EIPs)
SHALL map to `SpanKind::Internal`. Scheme comparison SHALL be
case-insensitive. Route root spans and segment spans SHALL remain
`SpanKind::Internal`.

#### Scenario: HTTP outbound step opens a Client span

- **GIVEN** a traced route with a `.to("http://api.example/x")` step
- **WHEN** the pipeline processes an exchange
- **THEN** that step's span has `SpanKind::Client`

#### Scenario: Kafka outbound step opens a Producer span

- **GIVEN** a traced route with a `.to("kafka:orders")` step
- **WHEN** the pipeline processes an exchange
- **THEN** that step's span has `SpanKind::Producer`

#### Scenario: In-memory step stays Internal

- **GIVEN** a traced route with a `.to("direct:tree-sub")` step and an EIP
  (filter) step
- **WHEN** the pipeline processes an exchange
- **THEN** both step spans have `SpanKind::Internal`

#### Scenario: Root and segment spans stay Internal

- **GIVEN** a traced route whose entry is a remote consumer and whose body
  contains a splitter segment
- **WHEN** the pipeline processes an exchange
- **THEN** the route root span and the segment span both have
  `SpanKind::Internal`

### Requirement: Route-level trace attributes enrich the root span

A route MAY declare a route-level `trace.attributes` map of static
operator-configuration entries. The engine SHALL attach those entries to the
route root span at root-span close, after the pipeline outcome is known and
before the span ends, for every execution that reaches close: `Completed`,
`Stopped`, and `Failed` outcomes. When the executing future is dropped
(cancellation) or the pipeline panics, the span guard still ends the span;
attribute attachment on that path is best-effort and SHALL NOT panic or leak
the span. The root span SHALL keep the name `{route_id}` and the three engine
creation attributes. The `trace` block SHALL accept only `attributes`, so a
user span name, a scope step, and span events are not expressible.

- Attribute keys SHALL be namespaced: two or more dot-separated lowercase
  ASCII segments matching `[a-z][a-z0-9_-]*`, at most 64 characters. Values
  SHALL be static string, boolean, or numeric literals; a string value SHALL
  be at most 256 characters. A route SHALL declare at most 16 entries.
- The loader expands environment placeholders (`${env:}`) before typed route
  validation, so a resolved value is trusted operator configuration (ADR-0032).
  A string value SHALL NOT carry exchange-data expression syntax: a value
  that contains `${` or `#{` after loader substitution SHALL fail route load.
- The engine-reserved keys `messaging.system`, `route_id`, `correlation_id`,
  `step_index`, `duration_ms`, `camel.expression.class`,
  `camel.expression.position`, and any key starting with `exception.` SHALL be
  rejected at route load.
- Exchange data SHALL NOT supply a value for a user-declared
  `trace.attributes` entry. Exchange headers, properties, and body SHALL never
  appear as user-declared root-span attributes. The engine-owned creation
  attributes keep their existing contract: `correlation_id` is still read
  from the exchange and capped by the runtime, and this prohibition does not
  apply to engine-owned attributes.
- The attributes are write-only: no step, expression, header, property, body,
  metric label, or routing decision SHALL read them, and declaring them SHALL
  NOT change any non-span output.
- Because the attributes attach at close and not at span creation, the
  parent-based sampler and `exclude_routes` SHALL see the same creation
  attributes as before. A parentless, unlinked root whose route id matches an
  `exclude_routes` pattern SHALL still be dropped. A sampled inbound parent or
  sampled first link SHALL keep the parent-based `RecordAndSample` decision
  and export its spans as before, with or without `trace.attributes`.
- With `tracer.enabled = false`, the declaration SHALL be inert: the route
  loads and processes exchanges and opens no span.
- An invalid declaration SHALL fail route load and SHALL NOT install the
  route, on one of two surfaces:
  - Block-shape errors (an unknown `trace` key such as `name`, `scope`, or
    `events`, a non-map `attributes` value, or a non-scalar attribute value
    such as a list or map) use the existing serde shape surface,
    `CamelError::RouteError`, whose message names the route and the path
    (`trace.<key>`, `trace.attributes`, or `trace.attributes.<key>`).
  - Semantic attribute errors use a typed `CamelError::TraceAttribute`
    variant wrapping `TraceAttributeError`: `InvalidKey { route_id, key }`
    for the namespacing grammar or a key over 64 characters (path
    `trace.attributes.<key>`), `ReservedKey { route_id, key }` for an engine
    key (path `trace.attributes.<key>`), `ExpressionValue { route_id, key }`
    for residual `${` or `#{` (path `trace.attributes.<key>`), `ValueTooLong
    { route_id, key, len, max }` (path `trace.attributes.<key>`), and
    `TooManyAttributes { route_id, count, max }` (path `trace.attributes`).
  - Reserved-key detection SHALL run before the key-grammar check, so
    `route_id`, `correlation_id`, `step_index`, and `duration_ms` report
    `ReservedKey` rather than `InvalidKey` even though they contain no dot.

#### Scenario: Configured attributes appear on the root span at close

- **Given** a traced route with `trace.attributes` declaring
  `app.tenant = "checkout"` and `app.tier_count = 3`
- **When** the pipeline processes an exchange to a `Completed` outcome
- **Then** the exported root span named `{route_id}` carries both attributes,
  they are attached before the span ends, and the step spans carry neither
  attribute

#### Scenario: Stopped outcome keeps configured attributes

- **Given** a traced route with `trace.attributes` whose pipeline stops
  intentionally through a `Stop` EIP
- **When** the pipeline returns `Stopped`
- **Then** the root span carries the configured attributes and a success
  status

#### Scenario: Failed pipeline still records configured attributes

- **Given** a traced route with `trace.attributes` whose pipeline returns an
  error
- **When** the root span completes
- **Then** the root span carries the configured attributes in addition to its
  error status and the `exception` event

#### Scenario: Cancelled or panicking execution ends the span

- **Given** a traced route with `trace.attributes` whose executing future is
  dropped mid-flight (cancellation) or panics inside a step
- **When** the execution ends without returning a pipeline outcome
- **Then** the span guard ends the span, no span leaks, and attribute
  attachment on that path does not panic

#### Scenario: Root span name and step spans are unchanged

- **Given** a route with `trace.attributes` declaring `app.tenant = "checkout"`
- **When** the route loads and the pipeline processes an exchange
- **Then** the root span is named `{route_id}` and every step span is named
  `{route_id}:{label}` or `{route_id}:step-{index}` as before, and a `trace`
  block carrying a `name`, `scope`, or `events` key fails route load through
  `CamelError::RouteError` with a message naming the route and `trace.<key>`,
  and no route is installed

#### Scenario: Attributes do not change behaviour

- **Given** two identical routes, one with `trace.attributes` and one without
- **When** both process a fixed exchange corpus that sets headers, properties,
  and body values equal to the declared attribute values under a fixed clock
- **Then** both routes produce identical headers, properties, body, routing
  decisions, and metric names, labels, and values (excluding real-time
  timestamps), and the declared attribute keys never appear as headers,
  properties, or labels

#### Scenario: Excluded route exports no span with attributes

- **Given** a sampler with `exclude_routes = ["skip-request*"]` and a
  parentless, unlinked exchange for route `skip-request-sync` declaring
  `trace.attributes`
- **When** the route processes the exchange
- **Then** the sampler sees the same creation attributes as before and
  exports no span for the route

#### Scenario: Sampled parent wins over exclusion with attributes

- **Given** a sampler with `exclude_routes` matching the route, a route
  `skip-request-sync` declaring `trace.attributes`, and an exchange arriving
  with a sampled parent context
- **When** the route processes the exchange
- **Then** the parent-based decision stays `RecordAndSample` and the exported
  spans include the configured attributes

#### Scenario: Duration key and expression syntax are rejected

- **Given** a route `r` declaring `trace.attributes` with the key
  `duration_ms`, and a route `r2` whose entry `app.tier` has the value
  `#{header.tier}` that remains after loader substitution
- **When** each route loads
- **Then** the first fails with `TraceAttributeError::ReservedKey { route_id:
  "r", key: "duration_ms" }` (reserved detection wins over the grammar
  check), the second fails with `TraceAttributeError::ExpressionValue
  { route_id: "r2", key: "app.tier" }` at path `trace.attributes.app.tier`,
  no route is installed for either, and duration stays a function of span
  timestamps

#### Scenario: Environment placeholder resolves as trusted configuration

- **Given** a route declaring `trace.attributes` with the value
  `${env:APP_TIER}` and the variable set to `gold`
- **When** the route loads and processes an exchange carrying a header
  `APP_TIER = "evil"`
- **Then** the root span carries `gold` and never `evil`

#### Scenario: Invalid attribute keys are rejected at load

- **Given** route declarations whose attribute keys are `tenant` (no
  namespace), `App.Tenant` (uppercase), a 65-character key, `route_id`,
  `camel.expression.class`, `camel.expression.position`, `exception.note`
  (engine keys), a route with 17 attributes, and a string value of 257
  characters
- **When** each route loads
- **Then** the key grammar and length failures return
  `TraceAttributeError::InvalidKey { route_id, key }`, the engine keys
  (including `camel.expression.class` and `camel.expression.position`) return
  `TraceAttributeError::ReservedKey { route_id, key }`, the 17-attribute route
  returns `TraceAttributeError::TooManyAttributes { route_id, count: 17, max:
  16 }` with the `trace.attributes` path, the 257-character value returns
  `TraceAttributeError::ValueTooLong { route_id, key, len: 257, max: 256 }`,
  each entry error names the `trace.attributes.<key>` path, the count error
  names `trace.attributes` only, and no route is installed

#### Scenario: Malformed attribute shapes fail as shape errors

- **Given** a route declaring `trace.attributes` as a non-map value and a
  second route whose entry `app.tier` is a list value
- **When** each route loads
- **Then** both fail through `CamelError::RouteError` with a message naming
  the route and the path `trace.attributes` or `trace.attributes.app.tier`
  respectively, and no route is installed

#### Scenario: Tracing off keeps attributes inert

- **Given** a route with valid `trace.attributes` and
  `[observability.tracer] enabled = false`
- **When** the route loads and processes an exchange
- **Then** the route loads and processes normally and no span is created

