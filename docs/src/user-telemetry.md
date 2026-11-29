# User telemetry guide

This page answers how to get spans and metrics from a route or from Rust code,
and which limits apply today.

## I want a span per use case

Model each use case as a `direct:` route. The caller route keeps a
`to: direct:<name>` step. The use case lives in its own route.

```yaml
routes:
  - id: checkout
    from: direct:checkout
    steps:
      - to: direct:recalculate
  - id: recalculate
    from: direct:recalculate
    steps:
      - log: "recalculated"
      - metric:
          inc:
            name: recalculate_total
```

The two routes produce this span tree:

```text
checkout
└── checkout:to:direct
    └── recalculate
        ├── recalculate:log
        └── recalculate:metric
```

How the names and the tree work:

- The root span name is exactly the route `id`. YAML declares it as `id:`. The
  Rust builder calls it `route_id`. The root span has kind Internal and the
  attributes `messaging.system=camel`, `route_id`, and `correlation_id`.
- A step span is named `<route id>:<label>`, for example `checkout:to:direct`.
  The label is the step verb, plus the component scheme for an endpoint step.
  It is never the full URI. A step without a label is named
  `<route id>:step-<index>`. A verb with two words uses a hyphen, for example
  `set-header`.
- Each span records a start and an end timestamp. Each step gets a duration
  with no extra code.
- The dispatch nests the target route root under the dispatching step span, in
  one trace.
- Keep three keys apart. The span attribute is `route_id`. The built-in
  Prometheus metric label is `route`. The built-in OTel metric attribute is
  `route.id`. A `metric` step instrument gets no route label unless the author
  declares one.
- Spans need an active OTel service, described in the next section.
  `[observability.tracer] enabled = false` turns spans off even when OTel is
  on.

`openspec/specs/trace-model/spec.md` states the span contract. The test
`crates/camel-test/tests/otel_trace_tree_test.rs` proves the root name, the
`to:direct` name, the nesting, and the interval containment.
`crates/camel-core/src/lifecycle/application/route_definition.rs` gives the
`log` and `metric` labels.

## I want metrics from my own code

A bean handler reads the OTel context on the exchange. It then emits a span and
a counter.

```rust,ignore
use camel_api::{CamelError, Exchange};
use camel_bean::{bean_impl, handler};
use opentelemetry::trace::{SpanKind, TraceContextExt, Tracer};
use opentelemetry::KeyValue;

pub struct OrderService;

#[bean_impl]
impl OrderService {
    #[handler]
    pub async fn handle(&self, exchange: &mut Exchange) -> Result<(), CamelError> {
        let parent = exchange.otel_context.clone();
        let tracer = opentelemetry::global::tracer("order-service");

        let span = tracer
            .span_builder("enrich-order")
            .with_kind(SpanKind::Internal)
            .start_with_context(&tracer, &parent);
        let cx = parent.with_span(span);

        let counter = opentelemetry::global::meter("order-service")
            .u64_counter("orders_enriched")
            .build();
        counter.add(1, &[KeyValue::new("outcome", "success")]);

        cx.span().end();
        Ok(())
    }
}
```

The handler parameter must be named `exchange`.

- This works only when the Camel OTel service is active. On the CLI that is
  `camel run --otel`, and `--otel-endpoint` or `--service-name` imply it. In
  `Camel.toml`, set `[observability.otel] enabled = true`. In the Rust API, add
  `OtelService` with `with_lifecycle()`. Without it, `global::tracer` and
  `global::meter` return no-op providers and the data is dropped. See
  [camel-otel CONTEXT.md](https://github.com/kennycallado/rust-camel/blob/main/crates/services/camel-otel/CONTEXT.md),
  "Start before metric use".
- The Prometheus endpoint will not see these instruments. `PrometheusService`
  reads its own `prometheus` registry and never reads the OTel meter provider.
- The bean crate must depend on `opentelemetry = "0.33"`, the same release line
  as rust-camel. `exchange.otel_context` is that `Context` type, so the example
  above does not compile on another release line. Code that uses only the
  `global` API compiles, but it records into a separate global provider and
  exports nothing. `camel_otel::Context` re-exports the type.
- A bean instrument keeps the name it declares. `orders_enriched` is exported
  over OTLP as written, with no `camel.` prefix. Camel normalizes names only on
  the `MetricsCollector` path
  ([Metrics](services/metrics.md#user-defined-instruments)).

## I want declarative instruments

A `metric` step carries `inc` and/or `record`, at least one.

- The counter `by` is a literal, default 1. Exchange data never raises it.
- `record` reads one header under `value: { header, max }`. It clamps the value
  to `[0, max]`. It skips a missing, non-numeric, NaN, or infinite value.
- Labels are literals or one projection (`header` or `property`, exact key)
  with a non-empty `values` set. The set must not repeat a value and must not
  list `other`, because `other` is implicit. A missing key, a non-scalar
  value, or an undeclared value emits `other`. A `simple:` label fails load
  with `LabelNotClosed`.
- Names and label keys match `^[a-zA-Z_][a-zA-Z0-9_]*$`. The keys `le`,
  `quantile`, and `__*` are reserved.
- The step records through the `MetricsCollector` handle, so every active
  backend receives the instrument
  ([ADR-0066](adr/0066-metrics-collector-binding-and-lifetime.md), Decision 3).

```yaml
routes:
  - id: order
    from: direct:order
    steps:
      - set_header:
          key: order.channel
          simple: "${body.channel}"
      - set_header:
          key: order.latency_seconds
          simple: "${body.latency_seconds}"
      - metric:
          inc:
            name: orders_total
            labels:
              channel:
                header: order.channel
                values: [web, mobile]
              outcome: success
          record:
            name: order_latency_seconds
            value:
              header: order.latency_seconds
              max: 5
            labels:
              channel:
                header: order.channel
                values: [web, mobile]
      - to: log:processed
```

The Prometheus collector uses fixed buckets from 0.001 to 10. The example caps
observations at 5, so its values resolve inside the buckets. An observation
above 10 lands in `+Inf` (see "Known limits").

The instrument carries only its declared labels. To split by route, declare a
literal label, for example `route: checkout`.

Each backend names the declared `orders_total` differently:

```text
Prometheus  camel_orders_total
OTel        camel.orders.total
```

See [Metrics](services/metrics.md) for the full reference and
[ADR-0032](adr/0032-exchange-data-trust-boundary.md) for the cardinality rule.

## Known limits

- OTLP export waits up to 10 s per batch. `camel-otel` sets no timeout and
  disables retries. `OTEL_EXPORTER_OTLP_TIMEOUT` in milliseconds overrides the
  default. `OTEL_EXPORTER_OTLP_TRACES_TIMEOUT`,
  `OTEL_EXPORTER_OTLP_METRICS_TIMEOUT`, and
  `OTEL_EXPORTER_OTLP_LOGS_TIMEOUT` take precedence over it. See `rc-uob0o`.
- OTLP metric export uses a periodic reader. The default interval is 60 s
  (`metrics_interval_ms = 60000`), so a new series can take up to one minute
  to appear. This is not a defect.
- Prometheus histogram buckets are fixed at 0.001 to 10. An observation above
  10 lands in `+Inf`. The OTel SDK uses its own default boundaries.
  Per-instrument buckets are tracked in `rc-rwhld` and are out of scope for
  this page. See
  [Metrics](services/metrics.md#user-defined-instruments).
- Prometheus and OTel name the same `metric` step instrument differently.
  `orders_total` is `camel_orders_total` in Prometheus and `camel.orders.total`
  in OTLP. A bean instrument keeps its own name. See
  [Metrics](services/metrics.md#user-defined-instruments).

## References

- [Metrics](services/metrics.md)
- [Tracing](services/tracing.md)
- [camel-otel CONTEXT.md](https://github.com/kennycallado/rust-camel/blob/main/crates/services/camel-otel/CONTEXT.md)
