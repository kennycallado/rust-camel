# Proposal: config-metrics-instruments

## Why

The `metric` route step declares its instruments inline, per route. Two routes
that should feed one instrument must repeat the name, kind, label keys, value
sets, and buckets; nothing ties them together, no unit reaches a backend, and
the `route` label is manual. The epic (`rc-e6324`) thesis is that users record
into instruments **declared in configuration** whose label values are fixed at
load, and never open a label set. The route step and its bucket rules were the
first two slices; this change adds the declaration surface they were designed
to converge with.

## What Changes

- `[observability.metrics] instruments` accepts a list of instrument
  declarations: `name`, `kind` (`counter` | `histogram`; no gauge), `unit`
  (`seconds` | `bytes` | `1`), `labels` (each a name plus a declared value set),
  and optional histogram `buckets`.
- Load-time validation with named errors: the `app_` name grammar, a name that
  carries a generated suffix (`_seconds`, `_bytes`, `_total`), a duplicate
  name, an empty or duplicated value set, the 5-label and 32-value caps, the
  reserved `route` label, buckets on a counter, and the bucket rules already
  used by the step (finite, positive, strictly increasing, at most 20).
- A `metric` step references a declared instrument by name: label projections
  omit `values` and inherit the declared set. The step still supplies the
  exchange sources, the counter `by`, and the histogram `value`/`max`. `route`
  is added automatically from the compiling route id. A value outside the
  declared set becomes `other`.
- A step that re-declares a context-declared name (an explicit `values` set,
  explicit histogram `buckets`, or a different kind) fails at route load. No
  silent double declaration.
- Prometheus generates the unit suffix and `_total` and registers the declared
  histogram boundaries at declaration. OpenTelemetry keeps the declared unit
  as metadata and applies the boundaries through a meter-provider view. One
  declaration feeds both.
- A declaration is registered through the shared late-bound `MetricsHandle`:
  the handle stores it, forwards it to every registered collector, and replays
  stored declarations to a collector registered later. OpenTelemetry still
  cannot apply a unit or buckets after its provider/instrument exists and
  warns once; the step-level `declare_histogram` keeps its existing
  no-replay caveat. Both are documented.
- Docs and the generated DSL schema are updated.

Explicitly excluded: gauges, new label sources, span attributes, a Rust-level
recording API, and any new dependency.

## Acceptance criteria

- The nine prescribed tests exist and pass with their prescribed names.
- `[observability.metrics] instruments` loads, validates, and rejects each
  named defect before a context is built.
- A declaration reaches both `PrometheusMetrics` and `OtelMetrics` through the
  existing `MetricsCollector` port; no new trait and no new port.
- The route step resolves a reference at route load; a missing declaration, a
  redeclaration, or a kind mismatch fails the load, never the exchange.
- `cargo xtask schema --check`, `cargo xtask lint-metric-labels`, and
  `openspec validate` pass.

## Risk budget

- Accepted: one new field on `camel-core`'s `MetricsLeversConfig` (the table's
  parser lives there) and a three-line compiler-arm change in `camel-core`
  (route id plus `?`). Both are pass-through wiring, not model or port growth.
- Accepted: an omitted `values` on a step projection changes meaning from an
  immediate `EmptyValueSet` at DSL compile to a context reference resolved at
  route add; `values: []` keeps the old error. The existing `values` doc
  comment and test are updated.
- Accepted: a typed `CamelError::ConfigInstrument` variant (with the camel-dsl
  variant-guard entries), so configuration load errors stay named and
  matchable.
- Out of bounds: a new `MetricsCollector` trait, a new context port, an
  exchange-derived label value, a gauge, or changing the inline step's
  behaviour when `values` is explicitly present.
