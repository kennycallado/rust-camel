# Design: user-telemetry-contract

## Approach

Author `docs/adr/0108-user-defined-telemetry.md` and three delta specs:
`trace-model`, `component-metrics-emission`, and `metrics-configuration`.
The ticket calls the ADR "ADR-0100", but that number is taken. The next free
number is 0108. Record the mapping in this change and in the park report.
Never rename an existing ADR.

This change writes the contract only. Each delta states a rule the runtime
can implement and a scenario a later mission can test.

## Probes (grounding on main `7e4fd6dc1`)

- Epic `rc-e6324` and ticket `rc-hf9ah` hold the 2026-11-15 ruling.
- `openspec/specs/user-telemetry-metrics/spec.md` already states the
  context-declared instrument rules. `crates/camel-api/src/config_instruments.rs`
  implements `ConfigInstrumentSpec` and `DeclaredInstrument`. The tests live
  in `crates/camel-config/src/config_tests/metrics_instruments_tests.rs`.
  `CamelConfig::validate` and `configure_context` resolve the table at load.
- `crates/camel-api/src/metrics.rs` exposes `MetricsCollector::record_counter`
  and `record_histogram`. The metric-processor emission sites sit in
  `crates/camel-api/src/user_metrics.rs` and carry `allow-open-label rc-hjw91`.
- `scripts/xtask/src/lint_metric_labels.rs` accepts three sources: a string
  literal, an enum-variant-derived expression, and an `allow-open-label`
  annotation. It has no configuration-declared source.
- `trace.attributes` has zero hits in the tree. The route root span opens in
  `crates/camel-core/src/lifecycle/adapters/route_compiler.rs` with three
  creation attributes (`messaging.system`, `route_id`, `correlation_id`).
  The close path is `finish_span_outcome` in
  `crates/camel-core/src/lifecycle/adapters/route_compiler.rs` plus
  `SpanEndGuard` in
  `crates/camel-core/src/shared/observability/adapters/tracer.rs`.
- `docs/src/configuration/schema.md` documents `metrics.instruments`. The
  canonical `metrics-configuration` spec omits it.
- `docs/adr/0107-tiered-formal-verification-strategy.md` sets the current
  maximum ADR number.

## ADR-0108 content

- Metadata: date 2026-12-27, status Proposed (flips to Accepted on merge),
  source bd `rc-hf9ah` and epic `rc-e6324`, amends none. Cross-refs:
  ADR-0032, ADR-0041, ADR-0066, ADR-0090, and ADR-0091.
- Context: users ask for spans and metrics. The engine owns the span tree
  and the label sets. Rust extension authors have `Exchange.otel_context`
  and the global tracer and meter providers.
- Decision: route-level `trace.attributes` enrich the root span at close.
  Counter and histogram instruments are declared in configuration with
  closed label value sets. The `metric` step references a declaration by
  name. The closed-set rule gains the configuration-declared source.
- Consequences, then rejections: gauges, user span names and span events, a
  scope step, open label sets, and a duration attribute.
- Non-claims: no runtime change here. The Rust extension path is documented
  only.

## Spec deltas

- `trace-model`: ADDED requirement "Route-level trace attributes enrich the
  root span". Keys are dotted lowercase namespaces, scalar values, at most
  16 keys, key 64 chars, string value 256 chars. Engine keys are rejected.
  The values attach at root-span close on `Completed`, `Stopped`, and
  `Failed` outcomes, never at creation. Cancellation and panic keep the span
  guard ending the span. `exclude_routes` keeps the parentless, unlinked
  drop; a sampled parent or first link keeps `RecordAndSample`. Block-shape
  errors (`trace.name`, `trace.scope`, `trace.events`) stay on
  `CamelError::RouteError`; semantic errors use a typed
  `CamelError::TraceAttribute(TraceAttributeError)` with per-path variants.
  Reserved keys include the engine expression attributes
  `camel.expression.class` and `camel.expression.position`. MODIFIED "No
  duration attribute on spans" keeps its canonical title, text, and scenario,
  and adds a root-span scenario.
- `component-metrics-emission`: MODIFIED "Label values are closed sets" keeps
  the canonical title and three scenarios. It names the fourth source: a
  configuration-declared value set validated at load and proven by
  `lint-metric-labels`. Projections select a declared token or `other`; the
  automatic `route` label is appended to context references only and is
  admitted as a separately proven configuration source from the compiling
  route id, proven by the lint at that seam (positive context-reference
  fixture, negative exchange-sourced fixture).
  Context declarations fail at config validation (`ConfigInstrumentError`) or
  as public-loader `ConfigError` text, and inline steps at route load
  (`MetricStepError`, where an inline literal `other` is legal). Existing
  annotated `user_metrics` sites keep their annotation contract here.
- `metrics-configuration`: ADDED requirement "The metrics table declares
  user instruments", covering the table, keys, closed sets, caps, duplicate
  label names, the typed `CamelError::ConfigInstrument` boundary versus the
  public loader's `ConfigError::Message` text, deserialization versus semantic
  errors, the layering rule (profile replaces the default array, main file
  replaces an included array), and registration before routes. MODIFIED
  "Metrics enablement independent of tracing" keeps its canonical title and
  scenarios, and distinguishes declaration registration and user-instrument
  emission (ADR-0066 Decision 5, no new gate, scoped to engine families) from
  the built-in families the master switch gates.

## Affected crates

- None in this change. The delta specs name the crates the follow-ups touch.

## Architecture boundaries

Runtime owns the root span. DSL owns the route `trace` block. Config owns
the instruments table. `camel-api` owns the declaration grammar. The change
respects ADR-0001 and ADR-0002 (control and data plane split), ADR-0032
(operator config is trusted, exchange data is untrusted, attributes are
write-only), and ADR-0066 (metrics binding).

## Implementation follow-ups (out of scope here)

1. DSL: add a route-level `trace` block with `attributes` only. Reject unknown
   keys through the serde shape surface (`CamelError::RouteError`), and add
   `TraceAttributeError` in camel-api wrapped as `CamelError::TraceAttribute`
   for semantic errors: unnamespaced or over-long keys, engine keys, residual
   `${` or `#{` after environment substitution, over-cap values, and the
   attribute count cap. Publish the field in the DSL schema and the camel-lint
   copy.
2. Camel-core: attach the attributes at root-span close in the traced
   pipeline on `Completed`, `Stopped`, and `Failed` outcomes. Keep the three
   creation attributes. Test the root-span close, the stopped and failed
   pipelines, cancellation and panic, the excluded parentless root, the
   sampled parent, and tracing off.
3. `lint-metric-labels`: prove the load-validated configuration-declared
   source from the declaration (positive and raw-expression negative
   fixtures), checking the metric name and every label value. Keep
   default-deny. Removing the `allow-open-label` annotation from the two
   `user_metrics` emission sites is a later delta that also modifies the
   `user-telemetry-metrics` "Lint recognises the metric emission site"
   requirement.
4. Docs: update `docs/src/services/tracing.md`, `docs/src/user-telemetry.md`,
   and `docs/src/configuration/schema.md` for `trace.attributes`.
5. Regression tests for the `metrics-configuration` and `component-metrics-emission`
   scenarios without existing coverage (profile/main/include array layering,
   exact-field cap assertions, embedded-loader error text, inline literal `other`,
   10 KB context-reference projection input, hostile `route` header, Prometheus-on
   metrics export, switch-off user-counter emission).

## Alternatives considered

- **User-defined span names:** rejected. The route id names the root span and
  keeps the tree predictable.
- **A `trace` scope step:** rejected. The engine owns step spans.
- **Open label sets:** rejected under ADR-0032. A config-declared closed set
  bounds cardinality.
- **Gauges:** rejected. Concurrent exchanges make last-writer-wins
  meaningless.

## Phases

Single phase.
