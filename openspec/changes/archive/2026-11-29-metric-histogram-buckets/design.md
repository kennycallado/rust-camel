# Design: metric-histogram-buckets

## Approach

### Grammar

`record` gains one optional field:

```yaml
- metric:
    record:
      name: order_value_usd
      buckets: [0.5, 5, 50, 500, 5000, 50000, 500000, 1000000]
      value:
        header: order.value
        max: 1000000
```

`HistogramSpec.buckets: Option<Vec<f64>>` with `#[serde(default)]`; the
existing `deny_unknown_fields` stays. An absent field means "backend default".
An explicit empty list is a declaration with no boundaries and is rejected,
not treated as absent.

### Enforcement point

`MetricInstrument::from_spec` stays the only constructor. `build_histogram`
validates the list after the existing name, label, `max`, and header rules, so
no existing error precedence changes. New `MetricStepError` variants:

| Rule | Variant |
|---|---|
| explicit empty list | `EmptyBucketList { instrument }` |
| element not finite or not `> 0` | `InvalidBucket { instrument, index, value: String }` |
| list not strictly increasing | `BucketsNotIncreasing { instrument, index }` |
| more than 20 boundaries | `TooManyBuckets { instrument, count, max }` |

`value` is the rejected number rendered as text (`NaN`, `inf`, `-1`) because
`MetricStepError` derives `Eq` and an `f64` field would break it. The constant
`MAX_HISTOGRAM_BUCKETS = 20` is public. The cap matches the already-written
`rc-mmyrc` contract, so the config surface and the step share one number, one
validator, and one future error table. Twenty boundaries cover seven decades
at a readable resolution; each series carries `count`, `sum`, and one sample
per boundary, so the cap bounds per-series memory and scrape size (ADR-0032
cardinality reasoning applied to buckets).

### Collector seam

`MetricsCollector` gains one defaulted method:

```rust
fn declare_histogram(&self, _name: &str, _buckets: &[f64]) {}
```

A default no-op keeps every existing implementor source-compatible. Both
`MetricsHandle` and `CompositeMetricsCollector` MUST forward it, because
`CamelContext::metrics()` returns the handle cast to `dyn MetricsCollector`;
an unforwarded declaration would vanish on the normal path. `MetricProcessor`
calls it from `new` when the instrument carries `Some(buckets)`. The handle
does not replay declarations to collectors registered later, so a collector
must be registered before the route is added. The normal boot order does this:
`CamelConfig::configure_context_with_beans` registers the OTel and Prometheus
services (`context_ext.rs:812` → `add_lifecycle` → `MetricsHandle::register`)
before `camel run` adds routes (`run.rs:555`).

### When declarations reach the collectors

Verified order for the CLI boot path:

1. `configure_context_with_beans` registers the collector into the context's
   `MetricsHandle` (services are registered, not started).
2. `ctx.add_route_definition` → `runtime.register_route` →
   `RouteController::add_route` → `build_managed_route` → step resolution
   compiles the `metric` step, so `MetricProcessor::new` runs and declares the
   buckets (`route_controller.rs:568`, `context_lifecycle.rs:173` is only the
   later StartRoute).
3. `ctx.start()` starts lifecycle services, and `OtelService::start` builds
   the `SdkMeterProvider` (`service.rs:553`).

So a declaration exists in both collectors before the Prometheus family and
the OTel provider are created.

### Prometheus

`PrometheusMetrics` adds `declared_buckets: DashMap<String, Arc<[f64]>>`.
`declare_histogram` normalizes the name (same rule as `record_histogram`) and
stores the first list. An identical re-declaration is silent (hot reload
re-adds the same instrument). A different list, or a family that already
exists without a stored list, warns once and keeps the registered boundaries;
changing buckets requires a restart. `record_histogram`'s vacant-entry arm
reads the map before taking the entry guard (the existing cap-check comment
records why guards are not nested) and builds `HistogramOpts::buckets` from
the declared list, falling back to a named `DEFAULT_BUCKETS` constant with
exactly today's values. Invalid lists cannot reach this point from a route; a
direct API caller with an unsortable list hits the crate's construction error
and the existing tombstone path.

### OpenTelemetry

The SDK accepts views only on `SdkMeterProviderBuilder`, and the provider is
built at service start, after routes are added (see the order above). The
declaration therefore arrives in time for the normal boot path:

- `OtelMetrics` stores declarations (name normalized with
  `normalize_otel_name`) in a map, with no start gate: pre-start declarations
  must be recorded, not dropped.
- `OtelService::start` snapshots the map before building the provider and
  registers one view closure. It matches `InstrumentKind::Histogram` by name
  and returns
  `Aggregation::ExplicitBucketHistogram { boundaries, record_min_max: true }`.
  The dynamic histogram is created lazily after start, so the view applies.
- A declaration that arrives after the provider is built is either already
  applied or refused, checked in that order:
  - the name is in the start snapshot with an identical list: stay silent,
    because the view already applies it;
  - the name is absent from the snapshot, or the list differs: keep the
    provider aggregation, log one warning per instrument, and never report
    the list as applied.
  A re-declaration with an identical list therefore stays silent on every
  collector, including a reload after start.
- The view matches by name and kind. A user metric name that normalizes to an
  engine histogram name applies the user's boundaries to that engine series
  as well; name collisions are the existing collector behaviour (the docs
  state the reuse caveat), not a new rule here.

A test with `InMemoryMetricExporter` builds a provider with the same view
helper and asserts the exported bounds, so the wiring is covered without a
live OTLP endpoint.

### Schema, docs, tests

`cargo xtask schema` regenerates `schemas/dsl/route-schema.json`, the
`camel-lint` embedded copy, and `schemas/ts/HistogramSpec.ts`. The docs section
in `docs/src/services/metrics.md` replaces the "buckets are fixed" bullet with
the default list, the configuration example, the `+Inf` interpretation, the
per-backend timing (OTel applies declarations known at start; a declaration
after start is not applied and warns), and the registration-order caveat. No
other docs page changes (mission 652 owns the rest).

Tests:

- `camel-api/src/user_metrics_tests.rs`: `bucket_list_must_be_strictly_increasing`,
  `bucket_list_rejects_non_positive_and_non_finite`, `bucket_count_is_capped`,
  plus empty-list rejection and a recording-collector assertion that a
  configured list is declared exactly once at processor construction.
- `camel-prometheus/src/metrics/tests.rs` (lib tests, run by
  `cargo test -p camel-prometheus --lib`):
  `configured_buckets_replace_the_default`,
  `default_buckets_unchanged_when_unconfigured`,
  `observation_above_the_old_ceiling_is_resolvable`,
  `first_bucket_declaration_wins_on_conflict`, and
  `identical_bucket_redeclaration_is_silent` with `tracing-test`.
- `camel-otel/src/metrics_buckets_tests.rs` (lib tests): the view helper
  applies the declared bounds through an `InMemoryMetricExporter` wrapped in a
  `PeriodicReader`, a post-start declaration is refused, and an identical
  declaration stays silent.
- `camel-dsl/tests/schema_validation.rs`: the existing
  `schema_publishes_the_metric_step` also asserts `HistogramSpec.buckets`.

## Affected crates

- `camel-api`: `user_metrics.rs` (field, errors, validation, `MetricProcessor`
  declaration), `metrics.rs` (trait method plus two forwarders).
- `camel-prometheus`: declared-bucket map and `HistogramOpts` wiring.
- `camel-otel`: declaration storage, view helper, `service.rs` view
  registration.
- `camel-dsl`: one extended schema test; no parser change.
- `schemas/**`, `crates/camel-lint/schema/**`, `docs/src/services/metrics.md`.
- `AGENTS.md`: one `## COMPONENT LANES` row each for `camel-prometheus` and
  `camel-otel`, whose `tests/` surfaces the lane sweep now requires.

## Architecture boundaries

The grammar and its invariant stay in `camel-api`, before the collector
boundary; every backend still receives only validated declarations. The DSL
only carries the field through the derived schema. Services implement the
existing port. `camel-core` needs no change: the compiler arm already builds
the processor with the late-bound collector. OTel view construction is a
service-start concern and stays in `camel-otel` (ADR-0066: one late-bound
handle, registration composes).

## Alternatives considered

- **Put buckets on the config instruments surface (`rc-mmyrc`).** Rejected
  for this change: the surface does not exist, its contract is much larger
  (kind, unit, label sets, views), and parking `blocked: seam` would leave
  the verified `+Inf` gap open. The step is the blessed declaration surface
  today; the rules match `rc-mmyrc` so the later change can converge.
- **Include buckets in every `record_histogram` call.** Rejected: the family
  and the view are fixed before observations; a per-observation vector invites
  silent drift and adds allocation to the hot path.
- **Create the Prometheus family eagerly in `declare_histogram`.** Rejected:
  label keys are frozen at first observation today; early registration would
  change gather output and the existing drift/tombstone semantics.
- **Warn-and-ignore on OTel for every declaration.** Rejected after the
  ordering probe: pre-start declarations can feed a view, so ignoring them
  would be false parity. Only late declarations are refused.
- **Expose a default-buckets constant from `camel-api`.** Rejected: the
  default is a backend fact and differs between Prometheus and OTel; the spec
  and the docs pin the Prometheus list, and the test asserts it.
