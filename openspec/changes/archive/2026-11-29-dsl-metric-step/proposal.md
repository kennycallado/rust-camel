# Proposal: dsl-metric-step

## Why

The user-telemetry epic (`rc-e6324`) promises that route authors can record
values into declared instruments without opening a label set. Today no DSL
step exists: a route can send, transform, and route, but it cannot count or
time a business event. Adding an ad-hoc `simple` expression on a processor
would let an exchange header become a raw Prometheus label value — the exact
cardinality blow-up that ADR-0032 amendment `FC-METRICS-CARDINALITY` forbids.

## What Changes

- New YAML/JSON route step `metric` with two optional instruments:
  `inc` (counter) and `record` (histogram). At least one is required.
- Label expressions, not raw strings. A label value is either a literal
  (a constant closed set of one) or a projection from a header or property
  through a declared value set; a value outside the set becomes `other`.
- The projection is compiled into a total mapping when the instrument is
  built at load. The runtime label vector is assembled only from that
  mapping, so no code path can pass an exchange string through.
- An expression that cannot be proven to map into a closed set (a `simple`
  template) is a named load-time error (`MetricStepError::LabelNotClosed`),
  never a runtime surprise.
- Histogram observations from a header are bounded: the step requires
  `max`; values clamp to `[0, max]`, non-numeric observations are skipped.
- Counter values are a literal `u64` (`by`, default 1); counters never read
  exchange data for their value.
- JSON schema and TS types are regenerated; `cargo xtask lint-metric-labels`
  recognises the two emission calls (counter and histogram) through a
  single-line `allow-open-label rc-hjw91` annotation before each call; the
  annotation states the reason (the name is operator config, the labels are
  closed).
- One documentation section in `docs/src/services/metrics.md` with a
  worked example and the ADR-0032 cardinality argument.

Explicitly excluded: gauges, span naming or span attributes, instrument
declarations in `Camel.toml` (separate epic child `rc-mmyrc`), OTLP
export changes, any new dependency.

## Affected crates

- `camel-api`: the grammar types, validated instrument, total label mapping,
  Tower processor, named error type, and the `CamelError` variant.
- `camel-dsl`: the `RouteDslStep` variant, declarative model, YAML/JSON
  lowering, canonical rejection, parity case, schema wiring.
- `camel-core`: one `BuilderStep` variant and one step-compiler arm. This is
  the existing lowering seam that injects the live `MetricsCollector` at
  route start (`CompilationContext::rt.metrics()`); without it the DSL cannot
  reach a late-bound collector. No new port, no component exec-layer change.
- `camel-builder`, `camel-bundles`, `camel-cli`, `camel-integration-test`:
  one leaf/name classification arm each for the new `BuilderStep` variant
  (these matches are exhaustive by design; no behaviour changes).
- `camel-api` canonical contract: `metric` joins the excluded-declarative-step
  list so the canonical/hot-reload path rejects it by name.

## Acceptance criteria

- The seven prescribed tests exist and pass, with the names in the mission
  order.
- `cargo xtask schema --check` passes after regeneration.
- `cargo xtask lint-metric-labels` passes; both open-label annotations have
  a bd reference and a reason.
- `openspec validate dsl-metric-step --type change --json` reports no errors.
- Gates in the mission order pass, or their failure is proven pre-existing.

## Risk budget

- Acceptable: a one-variant/one-arm seam in `camel-core`; schema/TS churn;
  docs prose.
- Out of bounds: a new dependency, a new metrics port, a component change,
  an unbounded numeric or label sink, any `archive` or merge action.
