# Metrics

rust-camel records route and exchange metrics through the
`MetricsCollector` trait. `PrometheusMetrics` is the production
implementation. You can supply your own.

## Metric families

The Prometheus exporter adds the `camel_` prefix to every collector name.
The collector surface records the names without the prefix.

| Metric | Type | Labels | Values | Disableable |
|---|---|---|---|---|
| `camel_language_eval_failures_total` | counter | `language`, `route`, `verb`, `class` | `language` is the expression language; `route` is the route id; `verb` is the DSL step verb; `class` is the typed `ExpressionErrorClass` name (`runtime`, `arithmetic`, `type-mismatch`, `function-not-found`, `limit`, `timeout`, `conversion`, `parse`). | No |
| `camel_errors_total` | counter | `route`, `error_type` | `route` is the route id; `error_type` is the closed error class. | No |
| `camel_component_operations_total` | counter | `component`, `operation`, `outcome` | `component` is the component identity; `operation` is the component operation name; `outcome` is `success` or `failure`. | Yes (`components`, `component_overrides`; success/failure series only — errors are never gated) |

Label values come from operator-authored route configuration, from the
typed error class, and from closed code-owned vocabularies. Exchange
data is never a label value. The cause text, the conversion detail, the
position, the body, the headers, the properties, the request URL, and
the host are not label values.

`camel_language_eval_failures_total` increments once per top-level
evaluation failure that the route step loop surfaces. A failure that a
route error handler recovers still counts, because the evaluation failed.
Retries inside the handler do not increment the counter again. An
`ExpressionFailed` nested inside another error's cause chain is not
counted, and neither is one raised by the handler itself.

The language counter is not gated by a metric-family lever. It matches the
non-disableable error family.

## Component operations

Components opt in to the `camel_component_operations_total` family. The
family is off by default. Each component records a small, closed set of
operations:

| Component | Operations |
|---|---|
| kafka | `consume`, `produce` |
| redis | `command` (producer only) |
| http | `request` (producer), `consume` (consumer) |

Component-specific pages list the operations of other components. A
failure also increments `camel_errors_total` as
`e:{component}:{operation}`. The error family is never gated, so a
switched-off component still reports failures.

### HTTP consumer completion

The HTTP consumer records `http:consume` once per handled request on a
`from: http:` route. The outcome is decided at response completion or
abort, not when the exchange enters the route channel:

- The outcome is `success` when the reply is not classified as failed
  and the response body is exhausted under the HTTP body contract. A
  body that is already end-of-stream, or a response whose body the
  protocol suppresses (`HEAD`, `204`, `304`, `1xx`), counts as exhausted.
- The outcome is `failure` when the consumer classifies the reply as
  failed (pipeline error, authentication denial, cancellation reply,
  unconsumable response body), the body returns an error, the body is
  dropped before exhaustion, the reply headers cannot build a valid
  response, the dispatcher replaces an oversized response, or the
  request never completes a route round-trip (request body over the
  limit, in-flight limit reached, closed route or reply channel, handler
  cancellation including the dispatch timeout).
- A classified failed reply keeps its failure through body
  finalization. Exhausting or dropping its error-rendering body does not
  turn it into a success.
- A status code selected by the route, including 4xx and 5xx, is not a
  failure by itself. The route completed and produced a well-formed
  response.
- A transport write error after the body is exhausted is outside this
  metric. Static mounts served by the `http-static` endpoint are outside
  it too.

### Per-component overrides

`[observability.metrics] components` sets the default for every
component. `[observability.metrics.component_overrides]` changes it for
named components:

```toml
[observability.metrics]
enabled = true
components = false

[observability.metrics.component_overrides]
http = true
kafka = false
```

The effective switch for a component is:

```text
enabled && component_overrides.get(component).unwrap_or(components)
```

An absent override inherits `components`. An explicit override wins over
`components` in both directions. `enabled = false` suppresses every
component series regardless of overrides. An override for a component
that is not registered has no effect. Override keys must be non-empty
ASCII identities matching `[a-z0-9][a-z0-9_-]*`; an invalid key fails
configuration load. Profiles and includes merge the table key by key, so
a profile overrides only the components it names.

## User-defined instruments

A route author declares a counter with `inc` or a bounded histogram with
`record` in a `metric` step. A step carries one instrument or both. Labels
are literals or projections. A projection reads one exchange header or
property and maps the value through a declared value set. A value outside
that set becomes `other`. An unbounded expression such as
`simple: "${header.channel}"` fails at load with
`MetricStepError::LabelNotClosed`.

```yaml
steps:
  - metric:
      inc:
        name: orders_total
        labels:
          outcome: success
          channel:
            header: order.channel
            values: [web, mobile]
      record:
        name: order_value_usd
        buckets: [0.5, 5, 50, 500, 5000, 50000, 500000, 1000000]
        value:
          header: order.value
          max: 1000000
        labels:
          channel:
            header: order.channel
            values: [web, mobile]
```

`outcome` is a literal label. `channel` is a projection. The mapping is
fixed at load:

| Declaration | Exchange value | Emitted label |
|---|---|---|
| literal `success` | not read | `success` |
| projection, `values: [web, mobile]` | `web` | `web` |
| projection, `values: [web, mobile]` | `partner` | `other` |
| projection, `values: [web, mobile]` | header is missing | `other` |
| projection, `values: [web, mobile]` | header value is not a scalar | `other` |

Label values are strings. Quote numeric values in `values` (for example
`values: ["200"]`). A numeric header `200` matches the declared `"200"`.

The closed set is a security boundary, not a style rule:

> A label value derived from exchange data (header, body, property, correlation key) creates a new time series per distinct value in backends such as Prometheus and OTel; the series registry grows without eviction, so an adversary who controls exchanges can inflate cardinality toward OOM. The `MetricsCollector::record_counter` and `record_histogram` contract (`camel-api`) and its implementations MUST receive only closed-set or otherwise bounded label values; a raw exchange-derived value is never an admissible label.

Source: [ADR-0032](../adr/0032-exchange-data-trust-boundary.md), amendment
`FC-METRICS-CARDINALITY`.

Prometheus exporter caveats:

- The exporter prepends `camel_` unless the name already starts with it.
  `orders_total` becomes `camel_orders_total`.
- The first observation of a name freezes its label keys. A later
  observation with different keys is dropped with a log.
- One name cannot be a counter in one step and a histogram in another. The
  registry rejects the second registration and tombstones the name.

### Context-declared instruments

`[observability.metrics.instruments]` declares a user instrument once for the
whole context: name, kind, unit, label value sets, and optional histogram
boundaries. A `metric` step whose instrument name matches a declaration is a
reference: it binds the labels to exchange sources and inherits everything
else.

```toml
[observability.metrics]

[[observability.metrics.instruments]]
name = "app_orders"
kind = "counter"
unit = "1"
labels = [
  { name = "channel", values = ["web", "mobile"] },
  { name = "region", values = ["eu", "us"] },
]

[[observability.metrics.instruments]]
name = "app_order_value"
kind = "histogram"
unit = "bytes"
buckets = [1024, 10240, 102400, 1048576]
labels = [{ name = "channel", values = ["web", "mobile"] }]
```

The declaration lives in the `app_` namespace (`^app_[a-z][a-z0-9_]{0,58}$`),
an instrument declares at most five labels, a label declares at most 32
values, and `route` is reserved. The full grammar and every validation rule
are in [Camel.toml schema](../configuration/schema.md). A rejected
declaration fails the configuration load before a context exists; a name
outside the grammar, a generated `_seconds`/`_bytes`/`_total` suffix, and a
duplicate name are all load errors.

#### Referencing the declaration

A step that names a declared instrument binds each declared label and never
restates the declaration. Omit `values` on a projected label to inherit the
declared value set, and omit `buckets` on a histogram to inherit the declared
boundaries:

```yaml
routes:
  - id: checkout
    from: direct:checkout
    steps:
      - metric:
          inc:
            name: app_orders
            labels:
              channel:
                header: order.channel
              region: eu
          record:
            name: app_order_value
            value:
              header: order.value
              max: 1048576
            labels:
              channel:
                header: order.channel
```

- The step binds exactly the declared label names. A missing binding fails
  with `MetricStepError::MissingLabel`, an extra one with
  `MetricStepError::UndeclaredLabel`.
- A literal label value must be in the declared set (`region: eu` above).
  Otherwise the route fails with `MetricStepError::ValueNotInDeclaredSet`.
- An explicit `values` list or histogram `buckets` list on a declared name
  fails with `MetricStepError::InstrumentRedeclared`. A kind that differs from
  the declaration fails with `MetricStepError::RedeclarationKindMismatch`. A
  projection without `values` on a name with no declaration fails with
  `MetricStepError::InstrumentNotDeclared`.
- An inline step name must not be `camel_` plus a declared name, because OTel
  normalizes both onto the same instrument and the inline step would shadow the
  declaration; such a step fails with `MetricStepError::InstrumentRedeclared`.
- The `route` label is appended with the compiling route id and cannot be
  declared in the configuration. A reference compiled outside a route fails
  with `MetricStepError::RouteLabelMissing`.
- A projection whose value is outside the declared set, a missing header, or a
  non-scalar value emits `other`, exactly as for an inline declaration. The
  runtime mapping can emit only a declared value or `other`; no exchange
  string reaches the collector.

A reference resolves at route load through the context metrics handle, so a
context with no metrics backend still loads and runs the route. The
configuration registers every instrument before routes are added; a collector
registered later receives the declarations once as a replay.

#### Backend naming

Both backends bind the declared labels plus `route` and receive the same
declaration. Prometheus derives the family name from the declared name, unit,
and kind:

| Kind | Unit | Prometheus family |
|---|---|---|
| counter | `1` | `camel_<name>_total` |
| counter | `seconds` | `camel_<name>_seconds_total` |
| counter | `bytes` | `camel_<name>_bytes_total` |
| histogram | `1` | `camel_<name>` |
| histogram | `seconds` | `camel_<name>_seconds` |
| histogram | `bytes` | `camel_<name>_bytes` |

A declared family is registered when the context is configured, before any
observation, with the declared label keys plus `route`, sorted. The
`max_dynamic_collectors` cap covers dynamically created names only, so a
declared family is never dropped by the cap. Declared boundaries feed the
histogram at creation, not at the first observation.

OTel keeps the normalized dotted name (a declared `app_order_value` becomes
`camel.app.order.value`), records the unit as instrument metadata (`s`, `By`,
or `1`), and applies the declared histogram boundaries through the meter
provider view.

Two timing caveats remain:

- OTel fixes an instrument's unit when the instrument is created and seals the
  histogram view when the provider starts. A declaration that arrives after
  the instrument exists cannot change its unit and warns once. Boundaries
  declared after the provider is built warn once, and observations keep the
  provider aggregation.
- A step-level inline `buckets` list keeps the older no-replay rule: the list
  must reach the collector before the provider starts, and it is not replayed
  to a collector registered after the route. A context declaration is
  replayed; an inline one is not.

### Histogram buckets

The Prometheus default boundaries are `0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1, 2.5, 5, 10`.
With the Prometheus default, an observation above `10` lands only in `+Inf`.
Such a histogram cannot answer a size or latency question about a value above
`10`: every larger observation shares one count. The OpenTelemetry collector
keeps its provider's default aggregation unless the route declares buckets
before the context starts.

The example above sets `record.buckets`. The declared list replaces the
default list for that histogram. A context-declared histogram takes its list
from the declaration, and the referencing step must not repeat it.

The list must obey these rules. An invalid list fails load with a named
`MetricStepError`:

- The list holds at most 20 boundaries. A longer list fails with
  `MetricStepError::TooManyBuckets`.
- Every boundary is finite and greater than zero. A bad value fails with
  `MetricStepError::InvalidBucket`.
- Boundaries are strictly increasing. A repeated or descending value fails
  with `MetricStepError::BucketsNotIncreasing`.
- The list is not empty. An explicit empty list fails with
  `MetricStepError::EmptyBucketList`.

Backend timing differs:

- Prometheus creates an inline histogram's family at the first observation,
  with the declared list. A context-declared histogram is registered when the
  context is configured.
- OpenTelemetry applies a list that is declared before the context starts,
  through a provider view. A context declaration is made before the context
  starts, so it always applies. A list declared after the provider is built
  logs one warning, and observations keep the provider aggregation.

Register the collector before you add a route that declares its own `buckets`:
a step-level inline declaration is not replayed to a collector that is
registered later. Context declarations are replayed.

## Custom metrics collector

Implement `MetricsCollector` to receive route-level metrics. The
runtime calls your methods as exchanges flow, errors fire, and circuit
breakers change state. The trait covers exchange duration, error and
exchange counts, queue depth, and circuit-breaker transitions.

```rust,ignore
{{#include ../../../examples/metrics-demo/src/main.rs:metrics-collector-impl}}
```

Register the collector with `CamelContext::builder().metrics(...)`:

```rust,ignore
{{#include ../../../examples/metrics-demo/src/main.rs:metrics-context-builder}}
```

> **Note:** YAML routes cannot declare services. Wire a custom collector
> through the Rust API. The `[observability.prometheus]` block configures
> the built-in Prometheus service.

<details>
<summary>YAML equivalent for the route</summary>

```yaml
routes:
  - id: metrics-demo
    from: timer:metrics?period=500&repeatCount=10
    steps:
      # The Rust route measures elapsed time and sets the body in an
      # inline process() closure. Move that logic into a bean step.
      - set_body:
          value:
            message: processed
      - to: log:output?showBody=true&showCorrelationId=true
```

</details>

**Reference**: [MetricsCollector contract](https://github.com/kennycallado/rust-camel/blob/main/crates/services/CONTEXT.md)

## Prometheus integration

`PrometheusService` is a `Lifecycle` implementation. It owns a
`PrometheusMetrics` collector and an HTTP server, exposes metrics at
`/metrics`, and merges the health routes from `camel-health`.

```rust,ignore
{{#include ../../../examples/prometheus-demo/src/main.rs:prometheus-service-setup}}
```

> **Note:** YAML routes cannot declare services. Wire `PrometheusService`
> through the Rust API or the `[observability.prometheus]` block in
> `Camel.toml`.

The server exposes these endpoints:

| Endpoint | Purpose |
|----------|---------|
| `/metrics` | Prometheus scrape |
| `/healthz` | liveness probe (200 while alive) |
| `/readyz` | readiness probe (200 healthy, 503 not) |
| `/health` | detailed JSON health report |

### Exposure posture

Diagnostic endpoints follow the Prometheus scrape convention: unauthenticated by default, with TLS and auth as opt-in hooks. The service binds exactly the address the caller supplies; there is no loopback default. Binding to any non-loopback address emits a startup warning.

See [ADR-0052](../adr/0052-diagnostic-endpoint-exposure-posture.md) for the full posture.

### Cardinality contract

Metric label values must come from a closed or bounded set. Never pass raw Exchange body, header, property, or correlation-key data as a label value. Each distinct label combination creates a new Prometheus series. Dynamic collector names are capped at 1024 by default. `max_dynamic_collectors` raises or lowers the cap. Observations beyond the cap are dropped with a log. Label combinations per collector remain unbounded.

See [ADR-0032](../adr/0032-exchange-data-trust-boundary.md) for the exchange-data trust boundary.

**Reference**: [camel-prometheus crate](https://github.com/kennycallado/rust-camel/blob/main/crates/services/camel-prometheus/CONTEXT.md)
