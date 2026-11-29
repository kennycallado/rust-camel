# Proposal: telemetry-emission-proof

## Why

Missions 650 and 651 built the declarative instrument surface: a `metric` step
with `inc`/`record`, closed label sets, and configurable histogram buckets.
The only existing proof (`crates/camel-test/tests/metrics_wiring_test.rs`) uses a
recording collector; it observes method calls, not what a real backend exports.
The claim a user cares about is unproven: a declared counter and a declared
histogram reach **both real backends** (Prometheus and OpenTelemetry) with the
declared labels, the route dimension of the emitting route, the configured
buckets, and an undeclared label value under `other`.

bd: `rc-942pe` (child of epic `rc-e6324`). Integration proof only — no new
behaviour.

## What Changes

- One new integration suite,
  `crates/camel-test/tests/telemetry_emission_proof_test.rs`, with the five
  prescribed tests. Each test drives a YAML route that declares the `metric`
  step through the public route surface and asserts the backend's own capture:
  - Prometheus: `PrometheusMetrics::gather()` text (registry scrape).
  - OpenTelemetry: `InMemoryMetricExporter` over a `SdkMeterProvider` whose
    declared-bucket view comes from the collector's sealed snapshot.
- `crates/camel-test/Cargo.toml`: add the workspace crate `camel-otel` as a
  dev-dependency (no external dependency; the crate is already in the
  workspace dependency table).
- `AGENTS.md`: one `## COMPONENT LANES` row so the new suite runs in the local
  lane sweep (`camel-test | local | cargo test -p camel-test --test
  telemetry_emission_proof_test`).
- `crates/services/camel-otel/src/metrics.rs`: make
  `seal_and_snapshot_declared_buckets` and `build_meter_provider` public with
  docs. Today an embedder who installs their own provider through the
  documented `mark_started()` path has no public way to apply declared bucket
  boundaries; the integration proof needs the exact production path
  (`OtelService::start` uses both functions today). No behaviour changes.
- No spec delta: `skip_specs: true`. The behaviour proved here is already
  normative in `openspec/specs/user-telemetry-metrics` (closed label set,
  `other`, buckets applied by both collectors); this change adds executable
  evidence, not a requirement.

Explicitly excluded: new instruments, gauges, span changes, config keys,
`OtelService`/`PrometheusService` lifecycle changes, live endpoints, containers,
sleeps, and `#[ignore]`.

## Acceptance criteria

- The five prescribed tests pass against the real collectors with one route
  exchange each, through the YAML `metric` step.
- Prometheus text shows the declared counter/histogram names, declared label
  values, `other` for an undeclared value, the configured `le` boundaries, and
  the route's `route`-labelled engine family.
- The OTel export shows the same instruments with attributes, the configured
  `bounds()`, and `route.id` on the engine exchange counter.
- An adversarial exchange value never becomes an instrument name.
- `cargo test -p camel-test --features integration-tests --test
  telemetry_emission_proof_test`, `cargo test -p camel-prometheus`,
  `cargo test -p camel-otel`, and the repository gates pass.

## Risk budget

Low. The only product-code edit widens two `pub(crate)` helpers to `pub` with
no call-path change. If a backend capture contradicts the claim, that is a
finding: park `blocked: parity` with the captured payload instead of weakening
an assertion.
