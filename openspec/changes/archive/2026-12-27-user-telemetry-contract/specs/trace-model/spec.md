# trace-model — delta

## ADDED Requirements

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

## MODIFIED Requirements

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
