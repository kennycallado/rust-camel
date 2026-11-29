# Design: telemetry-emission-proof

## Approach

One integration file in `crates/camel-test/tests/` drives the **public route
surface**: `camel_dsl::parse_yaml` loads a `routes:` document whose steps carry
`metric:`, the route is added to a `CamelContext` built with the two real
collectors, and one `direct:start` producer drives one exchange. Assertions read
each backend's own capture, never a fake collector.

### Probe record (run before the spec bless)

- Emission path: `crates/camel-api/src/user_metrics.rs:452-468` forwards only
  labels resolved through the instrument's closed maps; `MetricProcessor::new`
  (`:503-513`) declares configured buckets once, before observations.
- Route compile injects the shared handle: `step_compilers/core.rs:59-70`
  builds `MetricProcessor::new(instrument, ctx.rt.metrics())`.
- Prometheus output shapes are pinned by
  `crates/services/camel-prometheus/src/metrics/tests.rs:731-756`:
  `camel_order_value_usd_bucket{le="50"} 1`, `le="5"} 0`.
- OTel shapes are pinned by
  `crates/services/camel-otel/src/metrics_buckets_tests.rs:24-123`:
  `bounds()`, `bucket_counts()`, name normalization `order_value_usd` →
  `camel.order.value.usd` (`metrics.rs:28-35`).
- Route dimension: `shared/observability/adapters/tracer.rs:158-205` calls
  `increment_exchanges(route_id)` when the tracer/metrics pipeline is enabled;
  Prometheus renders label `route` (`metrics/families.rs:114`), OTel attribute
  `route.id` (`camel-otel/src/metrics.rs:60`). The documented contract says a
  `metric` step instrument gets no route label unless the author declares one
  (`docs/src/user-telemetry.md:50-53`).
- Composition: `MetricsHandle::register` composes collectors
  (`camel-api/src/metrics.rs:210-231`); post-build `add_lifecycle` registers a
  collector that receives subsequent declarations (`camel-core/src/context.rs:575-586`).
- Production OTel provider path: `OtelService::start`
  (`camel-otel/src/service.rs:553-564`) snapshots declared buckets, builds the
  provider view, installs the global provider, then calls `mark_started()`.

### Harness

Per test (serialized by a `tokio::sync::Mutex` static, because the OTel meter
provider is process-global):

1. `PrometheusMetrics::new()` and `OtelMetrics::new("telemetry-emission-proof")`;
   build the context with the Prometheus collector and register the OTel
   collector through a no-op `Lifecycle` stand-in (`as_metrics_collector`), the
   same registration seam `PrometheusService`/`OtelService` use.
2. Enable the tracer/metrics pipeline (`ctx.set_tracer_config` with
   `pipeline_enabled: true`, the production Prometheus/OTel setting — spans
   stay off) so the route's engine families carry the route dimension; add the
   YAML route definitions (bucket declarations reach both collectors).
3. Build the OTel provider from the collector's sealed snapshot with
   `camel_otel::metrics::build_meter_provider(resource, reader, declared)`,
   where `reader = PeriodicReader::builder(InMemoryMetricExporter).build()`;
   install it globally and call `mark_started()` — the exact
   `OtelService::start` sequence, without OTLP.
4. Start the context, drive one exchange through `direct:start`, then reset the
   exporter, `provider.force_flush()` and assert on
   `exporter.get_finished_metrics()` and `prom.gather()`; shut the provider
   down. `GLOBAL_METER_LOCK` serializes the five tests because the meter
   provider is process-global; a per-test exporter plus the reset make each
   capture exactly one snapshot.

### Test mapping

1. `declared_counter_reaches_both_backends` — counter with a literal and a
   projected label; the Prometheus line
   `camel_orders_total{channel="web",outcome="success"} 1` and the OTel sum data
   point with both attributes.
2. `declared_histogram_uses_the_configured_buckets` — `buckets: [0.5, 5, 50,
   500, 5000]`, observation 7: Prometheus `le="50"} 1`, `le="5"} 0`, and no
   `le="0.001"` on the declared family (the engine's duration family keeps its
   own defaults in the same capture); OTel `bounds()` equals the list, bucket
   index 2 counts 1.
3. `undeclared_label_value_lands_in_other` — `channel=partner` and a missing
   header become `channel="other"` in both captures; `partner` never appears.
4. `route_label_is_present_on_both_backends` — the engine families carry the
   route dimension (`camel_exchanges_total{route="<id>"}`;
   `camel.exchanges.total` with `route.id="<id>"`); the route also declares a
   literal `route` label on its own instrument, proving the documented way to
   project the route id onto a user instrument; a label-less user instrument in
   the same capture carries an exact empty attribute set (no automatic route
   label, per the documented contract).
5. `instrument_name_comes_from_config_not_exchange_data` — exchange headers and
   body carry adversarial names (`evil_total`, `orders.total`); only
   `camel_orders_total` / `camel.orders.total` exist.

## Affected crates

- `camel-test`: new integration test file; `camel-otel` dev-dependency.
- `camel-otel`: two `pub(crate)` helpers become `pub` with docs (no behaviour
  change): `seal_and_snapshot_declared_buckets`, `build_meter_provider`.
- `AGENTS.md`: one local lane row for the new suite.
- `camel-prometheus`, `camel-api`, `camel-core`, `camel-dsl`: read-only.

## Architecture boundaries

The proof is a test-surface change; the data/control plane split is untouched.
Routes go through DSL → BuilderStep → compile → `MetricProcessor`, never through
a direct collector call. OTel provider construction mirrors the service-layer
adapter (`OtelService`), and no component, runtime, or DSL behaviour changes.

## Alternatives considered

- **`OtelService::start()` with a local OTLP endpoint** — needs a live endpoint
  and gives no readable capture; rejected (order forbids a live endpoint).
- **Test-built view from the YAML bucket literals** — would not exercise the
  collector's `declare_histogram` → snapshot path, so a broken declaration
  would still pass; rejected.
- **A new `test-support` feature seam** — more Cargo surface for the same
  capability; exposing the two functions already used by `OtelService::start`
  is smaller and reuses production logic.
- **Adding a spec scenario** — the guarantee is already implied by the
  `user-telemetry-metrics` requirements; the proven gap is evidence, not
  policy. `skip_specs: true`.

## Phases

Omitted: single-phase change (one test file plus a visibility widening).
