# ADR-0108: User-defined telemetry (route span attributes and config-declared metric instruments)

- Date: 2026-12-27
- Status: Proposed (2026-12-27). Flips to Accepted on owner or master merge to main.
- Source: bd rc-hf9ah (parent epic rc-e6324), e_opus ruling 2026-11-15, OpenSpec change user-telemetry-contract.
- Amends: none
- Cross-refs: [ADR-0032](0032-exchange-data-trust-boundary.md), [ADR-0041](0041-component-metadata-capabilities-schema.md), [ADR-0066](0066-metrics-collector-binding-and-lifetime.md), [ADR-0090](0090-pre-1.0-compatibility-policy.md), [ADR-0091](0091-rust-style-policy.md)
- Ticket label mapping: the ticket names ADR-0100, but [ADR-0100](0100-confined-json-schema-reference-resolution.md) already holds that number. This record is ADR-0108.

## Context

Users want spans and metrics from routes and from Rust code. The engine owns the span tree and the label sets.

The `metric` route step and the `[[observability.metrics.instruments]]` declaration already landed on `main`. `openspec/specs/user-telemetry-metrics/spec.md` states their closed-set rules. `trace.attributes` exists nowhere in the code.

Rust extension authors already have `Exchange.otel_context` plus the global tracer and meter providers.

This ADR names the contract. Runtime implementation follows in separate missions.

## Decision

The three delta specs under `openspec/changes/user-telemetry-contract/specs/` are the normative source for the exact declaration grammar, error variants, and error fields. Each subsection below names the delta spec that owns its surface.

### 1. Route-level `trace.attributes` enrich the root span

A route declares static operator configuration in `trace.attributes`. Keys use dotted lowercase namespaces. Values are scalar literals: string, boolean, or numeric. A route declares at most 16 entries, a key is at most 64 characters, and a string value is at most 256 characters.

The engine reserves these keys: `messaging.system`, `route_id`, `correlation_id`, `step_index`, `duration_ms`, `camel.expression.class`, `camel.expression.position`, and any key that starts with `exception.`. A reserved key fails route load.

Attributes attach at root-span close for the `Completed`, `Stopped`, and `Failed` outcomes. Cancellation and panic keep the span guard that ends the span. Users cannot declare span events, because the `trace` block accepts only `attributes`. Engine-owned events stay unchanged, including the `exception` event on failed spans. There is no user span name, no scope step, and no duration attribute. Duration stays a function of span timestamps.

The attributes are write-only. They do not steer behaviour. No step, expression, header, property, body, or metric label reads them.

The loader resolves environment placeholders (`${env:}`) as trusted operator configuration. A residual `${` or `#{` in a value fails route load.

Block-shape errors use `CamelError::RouteError`. Semantic errors use `CamelError::TraceAttribute(TraceAttributeError)`. The delta spec `openspec/changes/user-telemetry-contract/specs/trace-model/spec.md` is the normative source for the key grammar, caps, error variants, and error fields.

Sampling and `exclude_routes` see the same creation attributes as before. The engine-owned `correlation_id` stays exchange-derived and capped.

### 2. Configuration-declared closed-label instruments

The `[observability.metrics]` table declares user instruments. Counters and histograms are the only kinds. A gauge is rejected because concurrent exchanges make last-writer-wins meaningless. Label value sets are fixed at load.

A declaration carries a name in the `app_` namespace, a kind, a unit (`seconds`, `bytes`, or `1`), optional labels (at most five, at most 32 values each), and optional histogram buckets (at most 20). Validation fails at `CamelConfig::validate` with `CamelError::ConfigInstrument(ConfigInstrumentError)`. A public loader reports a failure as `ConfigError::Message`. The delta spec `openspec/changes/user-telemetry-contract/specs/metrics-configuration/spec.md` is the normative source for the exact grammar, caps, and error fields.

Layering, registration, and the enablement switch follow these rules:

- A selected profile replaces the default `instruments` array.
- The main file replaces an included `instruments` array when both declare it.
- An included array survives when the main file declares none.
- Resolved declarations register on the context metrics handle before routes are added.
- The switch gates only the built-in exchange count, duration, and component-operations families.
- The error family is never gated.
- Ungated build info, uptime, and route state keep their existing behaviour.
- A declared user instrument still registers and records while `enabled = false`.

### 3. Route `metric` step references

A `metric` step MAY declare an inline instrument. A step whose name matches a context declaration references that declaration. Each declared label binds to a literal value from the declared set, or to one exchange source (`header` or `property`) with `values` omitted. The automatic `route` label is appended from the compiling route id to context references only.

- An exchange value outside the declared set maps to `other` at emission.
- A literal value outside the declared set fails route load with `MetricStepError::ValueNotInDeclaredSet`.

Redeclaration and kind mismatch also fail route load. An inline literal `other` is legal. A projection value list rejects a duplicate or an explicit `other` with `MetricStepError::DuplicateValue`. The delta spec `openspec/changes/user-telemetry-contract/specs/component-metrics-emission/spec.md` is the normative source for the exact error fields.

### 4. Closed-set rule gains a fourth source

The closed-set rule gains a fourth source: values declared in configuration and validated at load. Context declarations validate at configuration load. Inline `metric` steps validate at route load. `lint-metric-labels` recognises both.

The lint proves the declared labels from the load-validated declaration. It separately proves the automatic `route` label from the compiling route id at the context-reference resolution seam. It keeps default-deny. The existing `user_metrics` annotation contract stays until a later delta.

### 5. Rust extension authors (documenting only)

`Exchange.otel_context` plus `opentelemetry::global::{tracer, meter}` works only with an active OTel service (`--otel`). `PrometheusService` does not see global OTel instruments. OTLP export waits up to 10 s per batch by default, and the `OTEL_EXPORTER_OTLP_*_TIMEOUT` variables override the default (`docs/src/user-telemetry.md`, `rc-uob0o`). The documentation update is Follow-up E from Task 1.2.

## Consequences

### Easier

- Richer root spans without a second span tree.
- Bounded dashboard cardinality through closed label value sets and configuration caps.
- One declaration feeds both backends.

### Harder

- The route DSL gains a new surface: the `trace` block and the `metric` reference rules.
- The lint must prove configuration-declared closed sets and the automatic `route` label from the compiling route id.
- The Rust escape hatch stays a documented path instead of a typed API.

## Alternatives considered

- **Gauges:** rejected. Concurrent exchanges make last-writer-wins meaningless.
- **User span names, span events, and a scope step:** rejected. The engine owns the span tree.
- **Open label sets:** rejected under [ADR-0032](0032-exchange-data-trust-boundary.md). A config-declared closed set bounds cardinality.
- **A duration attribute:** rejected. Duration is a function of span timestamps.
- **A Rust-level recording API:** deferred. Extension authors use the documented global path.

## What this ADR does not claim

- It does not change runtime behaviour. This change adds no runtime code.
- It does not replace the delta specs. The delta specs carry the normative contract.
- It does not add a typed Rust recording API. It documents the existing Rust extension path only.
- It does not provide a compatibility shim ([ADR-0090](0090-pre-1.0-compatibility-policy.md)).
- It does not pre-approve follow-up code that departs from [ADR-0091](0091-rust-style-policy.md) new-code norms.
