# Design: dsl-metric-step

## Approach

### Expression grammar

```yaml
- metric:
    inc:                          # counter; optional if record is set
      name: orders_total          # operator config (trusted, ADR-0032)
      by: 1                       # literal u64, default 1
      labels:
        outcome: success          # literal: a closed set of one value
        channel:                  # projected: header value -> declared | other
          header: order.channel
          values: [web, mobile]
    record:                       # histogram; optional if inc is set
      name: order_value_usd
      value:                      # bounded observation source
        header: order.value
        max: 1000000              # required; finite, > 0
      labels:
        channel:
          property: order.channel # property source has the same mapping
          values: [web, mobile]
```

A label value is one of:

1. A string literal. The instrument declares the value by construction; the
   emitted set is `{literal}`.
2. A projection object with exactly one source (`header` or `property`) and a
   non-empty `values` list. The instrument declares `values ∪ {"other"}`
   (values must be non-empty, distinct, non-empty strings).
3. A `simple` template object. The grammar recognises it so load can name the
   defect: `MetricStepError::LabelNotClosed`. This is the only expression kind
   that cannot be proven to map into a closed set; it is rejected at load.

The mapping does not depend on the declared set's size: a literal header value
in `values` matches exactly; everything else, including missing headers,
non-string scalars, and 10 KB adversary strings, resolves to `other`.

Pinned rules:

- A projection reads exactly one key with exact-key lookup
  (`Message::header`, not `header_ic`; `Exchange::property`).
- A literal is never interpreted as an expression; `"${header.x}"` is the
  constant string `${header.x}`, not a reference.
- `values` must not contain the string `other`; the `other` value is implicit
  and an explicit entry is `DuplicateValue`.

### Enforcement point

`camel_api::user_metrics::MetricInstrument::from_spec` is the only
constructor. It validates the spec and converts each `LabelExpr` into a
private `LabelMap`:

- `LabelMap::Constant(&str)` — a declared literal.
- `LabelMap::Projected { source, declared: Arc<[String]> }` — a total map.

`LabelMap::resolve(&Exchange) -> &str` returns either an element of `declared`
or the static `"other"`. The processor builds `Vec<(&str, &str)>` only from
`resolve`; the raw exchange string is never stored or forwarded. There is no
public constructor for a raw label vector.

Named load errors (`MetricStepError`, carried by `CamelError::UserMetric`;
the error type is `Clone` because `CamelError::clone` is exhaustive):
`InstrumentMissing`, `InvalidName`, `InvalidLabelKey`, `AmbiguousSource`,
`EmptyValueSet`, `DuplicateValue`, `EmptyValue`, `LabelNotClosed`,
`InvalidMax`, `InvalidValueHeader`.

Grammar pinned by the validator:

- metric name and label key: `^[a-zA-Z_][a-zA-Z0-9_]*$`.
- reserved label keys: `le`, `quantile`, and any key starting with `__`
  (Prometheus histograms reserve `le`; a `HistogramVec` tombstones itself).
- histogram `max` must be finite and `> 0`; `by` is a `u64`.

### Runtime

`MetricProcessor` (camel-api) implements `Service<Exchange>`; it holds
`Arc<MetricInstrument>` and `Arc<dyn MetricsCollector>`. Per exchange it
resolves labels, emits `record_counter(name, by as f64, labels)` and/or
`record_histogram(name, value, labels)`, then returns the exchange unchanged.
Metrics are best-effort: emission never alters the exchange and never fails
the route.

Histogram observations: a missing or non-numeric header is skipped with one
warn per instrument; the warn names the instrument and the header key only,
never the header value (ADR-0032, log redaction). Finite values clamp to
`[0, max]`; NaN/infinity is skipped. The counter `by` is a literal `u64`;
exchange data never raises a counter value.

A name reused with different label keys, or used as a counter in one step and
a histogram in another, is dropped/tombstoned by the Prometheus collector
(`camel-prometheus/src/metrics/mod.rs:280-365`). The docs state this; load
does not add a cross-step registry.

### Wiring (the lowering seam)

`BuilderStep::Metric { instrument }` is the lowering output. The compiler arm
in `camel-core` builds `MetricProcessor` with `ctx.rt.metrics()` — the live,
late-bound `MetricsHandle`. The collector cannot be captured at DSL compile
time: routes compile before a context exists and collectors may register
later (`metrics-collection-wiring`). A DSL-owned opaque processor has no
injection point, so one enum variant plus one compiler arm is the minimum
correct seam. Footprint:

- `camel-core::route_definition.rs`: variant + `span_label`,
  `to_uri_metadata`, `span_kind_hint` classifications.
- `camel-core::step_compilers/core.rs`: one arm building `MetricProcessor`.
- Four external exhaustive `BuilderStep` matches (no behaviour): the
  canonical step name (`camel-builder`), and the leaf-walk arms in
  `camel-bundles`, `camel-cli`, `camel-integration-test`.
- `camel-api::runtime`: `metric` joins the canonical excluded-step list.

No new trait/port; no component or exec-layer change. The transacted step
(ADR-0101) set the same precedent.

### Scope deviations recorded

The mission order scopes implementation to `camel-dsl` + `camel-api`
(+ schema/allowlist). Five deviations are unavoidable and recorded here:

1. The `camel-core` lowering seam above (collector injection).
2. The four external `BuilderStep` classification arms above (the enum has no
   `#[non_exhaustive]`; the arms are mechanical).
3. `scripts/xtask`: test 7 must live where the lint lives. The test calls
   `lint_metric_labels_src` on `include_str!` of the real processor source and
   on its unannotated twin; no lint logic changes.
4. `crates/camel-api/Cargo.toml`: `tracing.workspace = true` for the skip
   warnings. `tracing` is already in the workspace graph; no new external
   dependency is introduced (verify with `cargo tree -i tracing`).
5. `scripts/xtask/src/main.rs`: the TS export list is explicit (`export_ts_types`
   names every type), so the new types need `ts_export!` lines. No lint logic
   changes.

### Schema, lint, docs

- `cargo xtask schema` regenerates `schemas/dsl/route-schema.json`, its
  camel-lint copy, and TS types. The grammar lives in `camel-api` so both
  schema derivations see one definition. JSON Schema cannot express
  "at least one of `inc`/`record`" from plain derive output; the scenario
  asserts only the published shapes, and `InstrumentMissing` at load is the
  authority for the at-least-one rule.
- The two emission calls in `MetricProcessor` pass a config-derived name and
  a resolved label vector; the lint cannot prove either closed. Each call
  carries its own annotation on the immediately preceding physical source
  line (written on ONE line, never wrapped):
  `// allow-open-label rc-hjw91 (name: operator route config; labels resolved through the instrument's closed set)`.
  The marker must be on the call line or the line before it
  (`lint_metric_labels.rs:204-208`).
- `docs/src/services/metrics.md` gains the worked example and the ADR-0032
  cardinality argument quoted from the ADR. It states that the Prometheus
  exporter prefixes names with `camel_`, that histogram buckets are fixed at
  `0.001…10` today (a value above `10` lands in `+Inf`), and the name-reuse
  drop/tombstone behaviour. Configurable buckets are filed as `rc-rwhld`
  under the epic, not done here.

## Affected crates

- `camel-api`: `user_metrics` module (grammar, instrument, processor, error),
  `error.rs` (one variant + `variant_name` + `Clone` + `classify` arms and the
  test table), `runtime.rs` (canonical exclusion), `lib.rs` re-exports.
- `camel-dsl`: `route_ast`, `model`, `yaml`, `compile`, `contract`,
  `parity_tests`.
- `camel-core`: `route_definition.rs` and `step_compilers/core.rs` (the seam).
- `camel-builder`, `camel-bundles`, `camel-cli`, `camel-integration-test`:
  one exhaustive-match arm each.
- `scripts/xtask`: one lint test; no allowlist file grows.
- `schemas/**`, `crates/camel-lint/schema/**`, `docs/src/services/metrics.md`.

## Architecture boundaries

DSL parses and lowers; API owns the instrument contract and enforcement;
Runtime injects the collector at route start. No component knows about the
step. The closed set is enforced before the `MetricsCollector` boundary, so
every backend (Prometheus, custom, composite) sees only declared values.

`camel-api` holding the processor follows the existing `component_metrics`
precedent: that module already owns an emitting facade over the collector
(`camel-api/src/component_metrics.rs`). Applying a metric to an already
running route is a runtime effect, but the type definitions and their
invariant live at the type-definition site.

## Alternatives considered

- **Raw `simple:` label expressions.** Rejected: unprovable at load, exactly
  the ADR-0032 cardinality hole.
- **Emit through `opentelemetry::global::meter`.** Rejected: the Prometheus
  backend in this workspace is a `MetricsCollector`, not an OTel exporter
  (epic note: "the Prometheus backend will not see those instruments").
- **Build the processor in `camel-dsl` with a collector handle.** Rejected:
  the collector is late-bound; the DSL has no reference to the context's
  `MetricsHandle` at compile time.
- **Global/static metrics registry.** Rejected: process-global mutable state,
  breaks multi-context tests, and still requires a core change to register.
