# Proposal: metric-histogram-buckets

## Why

The `metric` step's `record` instrument reaches the Prometheus collector as a
dynamically created `HistogramVec` whose buckets are fixed at `0.001` through
`10`. Every observation above `10` lands in `+Inf`. A declared histogram with
`value.max: 1000000` therefore cannot answer its own question: the exporter
says "more than 10" and nothing else. The gap is bd `rc-rwhld`, filed from the
`dsl-metric-step` spec bless (mission 650, finding 8).

## What Changes

- The `record` instrument accepts an optional `buckets` list. A missing list
  keeps today's boundaries exactly.
- `MetricInstrument::from_spec` validates the list at load: non-empty, finite,
  positive, strictly increasing, at most 20 boundaries. Each violation is a
  distinct `MetricStepError`, never a silent fallback to the default.
- `MetricsCollector` gains a defaulted `declare_histogram(name, buckets)`
  method. `MetricsHandle` and the composite collector forward it. The
  Prometheus collector registers the dynamic family with the declared
  boundaries at first observation, and the first declaration of a name wins.
- The OpenTelemetry collector stores declarations before start and applies
  them through one SDK view when `OtelService::start` builds the provider.
  Routes are added before the context starts, so the normal boot path honours
  the list. A declaration that arrives after the provider is built (runtime
  route, hot reload) cannot be applied; it warns once per instrument and keeps
  the provider aggregation. The timing split is stated in the design, the spec
  delta, and the docs.
- `schemas/dsl/route-schema.json`, its `camel-lint` copy, and the TS types are
  regenerated. The metric page states the default list, the configuration, and
  what a `+Inf`-heavy histogram means in practice.

Seam decision: the metric step is the existing instrument-declaration surface,
so the buckets live there. The config instruments surface (`rc-mmyrc`) does not
exist yet, and it is a separate change with a larger contract (kind, unit,
label sets). This change mirrors `rc-mmyrc`'s bucket rules (strictly
increasing, cap 20) so the two surfaces share one future validator.

Explicitly excluded: `rc-mmyrc` itself, OTel view construction, automatic
bucket derivation, per-observation bucket overrides, and new dependencies.

## Acceptance criteria

- `configured_buckets_replace_the_default`
- `bucket_list_must_be_strictly_increasing`
- `bucket_list_rejects_non_positive_and_non_finite`
- `bucket_count_is_capped`
- `default_buckets_unchanged_when_unconfigured`
- `observation_above_the_old_ceiling_is_resolvable`
- The DSL schema publishes `record.buckets`; `cargo xtask schema --check`
  passes.
- `docs/src/services/metrics.md` states the default, the configuration, the
  `+Inf` consequence, and the OTel limitation.

## Risk budget

- No new dependency. No `camel-core` wiring change: the declaration travels
  through the existing `MetricProcessor` constructor.
- Behaviour changes in three crates: `camel-api` (grammar and trait),
  `camel-prometheus`, `camel-otel`. The renderer and the schema derive no
  other surface.
- One docs section changes. Mission 652 owns the rest of `docs/src/**`.
- Accepted risk: two routes that declare the same metric name with different
  bucket lists cannot both win. The first declaration wins and the second
  warns once. A single declaration is the norm, and `rc-mmyrc` will make the
  collision a load error at its surface. A collector registered after a route
  is added does not receive that route's declaration and uses its default;
  the docs and the trait comment state the ordering.
- Out of bounds: changing the default buckets, dropping the field for OTel
  silently, or adding a config surface this change cannot validate.
