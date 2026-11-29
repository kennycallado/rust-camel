# Tasks: telemetry-emission-proof

<!-- Single-phase change: one integration suite plus a visibility widening.
     Build environment for every command:
     CARGO_TARGET_DIR=/home/shared/tmp/telemetry-emission-proof/target -->

## camel-otel

### Task 1.1: Expose the declared-bucket provider path

**Files:**
- `crates/services/camel-otel/src/metrics.rs` (modified)

**Steps:**
1. Change `pub(crate) fn build_meter_provider<E: PushMetricExporter>` to `pub fn build_meter_provider<E: PushMetricExporter>` and extend its doc comment: it builds the meter provider with the declared histogram boundaries applied as a view; an empty declaration list adds no view; consumed by `OtelService::start()` and by embedders that install their own provider before `mark_started()`.
2. Change `pub(crate) fn seal_and_snapshot_declared_buckets(&self) -> Vec<(String, Arc<[f64]>)>` to `pub fn seal_and_snapshot_declared_buckets(&self)` and extend its doc comment: seals the declared set and returns a snapshot of normalized instrument names to boundaries; sealing and cloning happen under one lock; declarations after the seal are refused. Keep the body unchanged.
3. Change no other visibility and no call site; `OtelService::start()` keeps calling both functions.
4. Do not add code examples to the doc comments; the functions need a provider at runtime and a doctest would not be executable.

**Tests:** (executable spec — name, arrange, act, assert)
- No new Rust test is prescribed: the visibility change is proven by the compiler. Acceptance check: `rg -n "pub fn build_meter_provider|pub fn seal_and_snapshot_declared_buckets" crates/services/camel-otel/src/metrics.rs` returns exactly two hits, and `cargo build -p camel-otel` exits 0.
- Existing `cargo test -p camel-otel --lib` must stay green (it exercises both functions through their production call path).

**Acceptance:**
- `cargo build -p camel-otel` exits 0.
- `cargo test -p camel-otel` exits 0 (the lib suite, including `metrics_buckets_tests`).
- `cargo clippy -p camel-otel --all-targets -- -D warnings` exits 0.
- `git diff --stat` shows only `crates/services/camel-otel/src/metrics.rs` modified, with exactly the two visibility keywords and doc-comment text changed.

- [x] 1.1

## camel-test

### Task 1.2: Backend harness and the two counter proofs

**Files:**
- `crates/camel-test/Cargo.toml` (modified)
- `crates/camel-test/tests/telemetry_emission_proof_test.rs` (new)

**Steps:**
1. In `crates/camel-test/Cargo.toml` `[dev-dependencies]`, add `camel-otel.workspace = true` (workspace crate; no external package).
2. In the new test file, add the module docs: the proof drives the public YAML route surface against the real Prometheus registry and the real `OtelMetrics` exported through `InMemoryMetricExporter`; each test asserts the backend capture, not a fake collector; the OTel meter provider is process-global, so a `static GLOBAL_METER_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());` serializes tests and every test begins with `let _guard = GLOBAL_METER_LOCK.lock().await;`. The file carries no `#![cfg(feature = ...)]` gate, so the default `cargo test --workspace` CI step compiles and runs it.
3. Add one row to the `## COMPONENT LANES` fenced block in `AGENTS.md`: `camel-test | local | cargo test -p camel-test --test telemetry_emission_proof_test`.
4. Add `struct OtelCollectorLifecycle { collector: Arc<camel_otel::OtelMetrics> }` implementing `camel_api::Lifecycle` via `#[async_trait::async_trait]`: `name()` returns `"otel-collector-stand-in"`, `start`/`stop` return `Ok(())`, `as_metrics_collector()` returns `Some(Arc::clone(&self.collector) as Arc<dyn MetricsCollector>)`.
5. Add `struct ProofHarness { ctx: camel_core::CamelContext, prom: Arc<camel_prometheus::PrometheusMetrics>, otel: Arc<camel_otel::OtelMetrics>, exporter: opentelemetry_sdk::metrics::InMemoryMetricExporter, provider: opentelemetry_sdk::metrics::SdkMeterProvider }` and `impl ProofHarness`:
   - `async fn build(routes_yaml: &str) -> Self` performs, in order: create `PrometheusMetrics::new()` and `OtelMetrics::new("telemetry-emission-proof")`; `CamelContext::builder().metrics(prom.clone()).build().await`; `ctx.add_lifecycle(OtelCollectorLifecycle { collector: otel.clone() })`; `ctx.set_tracer_config(camel_core::TracerConfig { pipeline_enabled: true, ..Default::default() }).await`; `ctx.register_component(camel_component_direct::DirectComponent::new())`; `camel_dsl::parse_yaml(routes_yaml)` and `ctx.add_route_definition(def).await` for each definition; build `InMemoryMetricExporter::default()`, `PeriodicReader::builder(exporter.clone()).build()`, then `camel_otel::metrics::build_meter_provider(opentelemetry_sdk::resource::Resource::builder().build(), reader, otel.seal_and_snapshot_declared_buckets())`; `opentelemetry::global::set_meter_provider(provider.clone())`; `otel.mark_started()`; `ctx.start().await`. Every `expect` carries a reason string naming the failed step.
   - `async fn run_one(&self, exchange: Exchange) -> Exchange` mirrors `crates/camel-dsl/tests/metric_step_tests.rs:100-111`: `producer_context()`, registry `get("direct")`, `create_endpoint("direct:start", &self.ctx)`, `create_producer(Arc::new(NoOpComponentContext), &producer_ctx)`, `producer.oneshot(exchange).await.expect("direct producer processes the exchange")`.
   - `fn prometheus_text(&self) -> String` returns `self.prom.gather()`.
   - `fn otel_metrics(&self) -> Vec<opentelemetry_sdk::metrics::data::ResourceMetrics>` calls `self.exporter.reset()` (so a second capture in one test is not a duplicate of the first), then `self.provider.force_flush().expect("meter provider flush")`, then `self.exporter.get_finished_metrics().expect("finished metrics")`.
   - `async fn stop(mut self)` calls `self.ctx.stop().await.expect("context stops")` then `self.provider.shutdown().expect("meter provider shutdown")`. Also implement `Drop for ProofHarness` as a best-effort `let _ = self.provider.shutdown();`.
6. Add helpers on plain functions:
   - `fn otel_sum_point_value(metrics: &[ResourceMetrics], name: &str, attributes: &[(&str, &str)]) -> Option<u64>`: iterate `resource_metrics.scope_metrics().flat_map(|s| s.metrics())`, match `metric.name() == name`, require `AggregatedMetrics::U64(MetricData::Sum(sum))`, then find a `SumDataPoint` whose attribute map (built as `BTreeMap<String, String>` from `point.attributes()` using `kv.key.as_str()` and `kv.value.as_str().into_owned()`) equals the expected pairs EXACTLY; return `Some(point.value())`.
   - `fn otel_metric_names(metrics: &[ResourceMetrics]) -> Vec<String>` returning every `metric.name().to_string()`.
7. Test `declared_counter_reaches_both_backends`: YAML route `id: proof-counter`, `from: direct:start`, steps `- metric: { inc: { name: orders_total, labels: { outcome: success, channel: { header: order.channel, values: [web, mobile] } } } }`. Arrange exchange `Exchange::new(Message::new("payload"))` with `set_header("order.channel", json!("web"))`. Act `harness.run_one(exchange).await`. Assert the Prometheus text has a line EQUAL to `camel_orders_total{channel="web",outcome="success"} 1` (use `lines().any(|line| line == expected)`); assert `otel_sum_point_value(&harness.otel_metrics(), "camel.orders.total", &[("channel", "web"), ("outcome", "success")]) == Some(1)`; call `harness.stop().await`.
8. Test `undeclared_label_value_lands_in_other`: same YAML with route id `proof-other`. Act twice: exchange with `order.channel = "partner"`, then an exchange with no `order.channel` header. Assert the Prometheus text has a line EQUAL to `camel_orders_total{channel="other",outcome="success"} 2`; assert the Prometheus text does not contain `channel="partner"`; assert `otel_sum_point_value(&harness.otel_metrics(), "camel.orders.total", &[("channel", "other"), ("outcome", "success")]) == Some(2)`; assert no `SumDataPoint` under `camel.orders.total` has attribute value `partner`; call `harness.stop().await`.
9. Imports needed: `std::collections::BTreeMap`, `std::sync::Arc`, `async_trait::async_trait`, `camel_api::{Exchange, Lifecycle, Message, MetricsCollector}`, `camel_component_api::NoOpComponentContext`, `camel_component_direct::DirectComponent`, `camel_core::{CamelContext, TracerConfig}`, `camel_otel::OtelMetrics`, `camel_prometheus::PrometheusMetrics`, `opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData, ResourceMetrics}`, `opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider}`, `serde_json::json`, `tower::ServiceExt`.

**Tests:** (executable spec — name, arrange, act, assert)
- `declared_counter_reaches_both_backends`: harness with the counter YAML, one exchange `order.channel=web` → Prometheus line `camel_orders_total{channel="web",outcome="success"} 1` and OTel sum point `camel.orders.total{channel=web,outcome=success} = 1`. Command: `CARGO_TARGET_DIR=/home/shared/tmp/telemetry-emission-proof/target cargo test -p camel-test --test telemetry_emission_proof_test declared_counter_reaches_both_backends`. Expected after implementation: pass; before it: compile error (file absent).
- `undeclared_label_value_lands_in_other`: harness with the same YAML, exchanges `partner` then missing header → Prometheus line `camel_orders_total{channel="other",outcome="success"} 2`, no `partner`, OTel point `channel=other` value 2, no data point with attribute value `partner`. Command: same binary, test name `undeclared_label_value_lands_in_other`. Expected after implementation: pass.

**Acceptance:**
- Both named tests pass under the exact commands above.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-test --all-targets -- -D warnings` exits 0.
- No `sleep`, no `#[ignore]`, no container, no network bind in the new file (`rg -n "sleep|ignore|TcpListener|testcontainers" crates/camel-test/tests/telemetry_emission_proof_test.rs` returns only the module-doc statement if any).
- The AGENTS.md lane row is present and `bash scripts/gates-lanes-test.sh` exits 0.
- `git diff --stat` touches only `AGENTS.md`, `crates/camel-test/Cargo.toml`, and the new test file.

- [x] 1.2

### Task 1.3: Histogram bucket proof

**Files:**
- `crates/camel-test/tests/telemetry_emission_proof_test.rs` (modified)

**Steps:**
1. Add `fn otel_histogram_points(metrics: &[ResourceMetrics], name: &str) -> Vec<(BTreeMap<String, String>, Vec<f64>, Vec<u64>)>`: match `metric.name() == name`, require `AggregatedMetrics::F64(MetricData::Histogram(histogram))`, and for each point return `(attributes as BTreeMap, bounds().collect(), bucket_counts().collect())`.
2. Test `declared_histogram_uses_the_configured_buckets`: YAML route `id: proof-histogram`, steps `- metric: { record: { name: order_value_usd, buckets: [0.5, 5, 50, 500, 5000], value: { header: order.value, max: 1000 }, labels: { channel: { header: order.channel, values: [web, mobile] } } } }`. Arrange one exchange with `order.value = json!(7)` and `order.channel = json!("web")`. Act `run_one`.
3. Assertions: the Prometheus text has a line EQUAL to `camel_order_value_usd_bucket{channel="web",le="50"} 1` and a line EQUAL to `camel_order_value_usd_bucket{channel="web",le="5"} 0` (use `lines().any(|line| line == expected)`); no line whose name starts with `camel_order_value_usd_bucket` contains `le="0.001"` (scoped to the declared family: the engine's `camel_exchange_duration_seconds` family legitimately keeps the default boundaries in the same capture); OTel: `otel_histogram_points(&otel_metrics, "camel.order.value.usd")` yields exactly one point whose attributes equal `{channel: web}`, whose `bounds` equal `vec![0.5, 5.0, 50.0, 500.0, 5000.0]`, whose `bucket_counts.len() == 6`, `bucket_counts[1] == 0`, `bucket_counts[2] == 1`. Call `harness.stop().await`.

**Tests:**
- `declared_histogram_uses_the_configured_buckets`: harness with the histogram YAML, exchange `order.value=7`, `order.channel=web` → the exact Prometheus bucket lines above and the OTel histogram `camel.order.value.usd` with bounds `[0.5, 5.0, 50.0, 500.0, 5000.0]` and index-2 count 1. Command: `CARGO_TARGET_DIR=/home/shared/tmp/telemetry-emission-proof/target cargo test -p camel-test --test telemetry_emission_proof_test declared_histogram_uses_the_configured_buckets`. Expected: pass.

**Acceptance:**
- The named test passes; the two earlier tests keep passing in the same run.
- `cargo fmt --check --all` and `cargo clippy -p camel-test --all-targets -- -D warnings` exit 0.
- No `sleep`/`#[ignore]` introduced.

- [x] 1.3

### Task 1.4: Route dimension and name-provenance proofs

**Files:**
- `crates/camel-test/tests/telemetry_emission_proof_test.rs` (modified)

**Steps:**
1. Test `route_label_is_present_on_both_backends`: YAML route `id: proof-route`, steps in order `- metric: { inc: { name: route_probe_total } }` then `- metric: { inc: { name: routed_probe_total, labels: { route: proof-route } } }`. The harness enables the tracer/metrics pipeline through `pipeline_enabled: true`, so the engine exchange family is emitted. Act one exchange with body `"payload"`.
2. Assertions: the Prometheus text has a line EQUAL to `camel_route_probe_total 1` (no labels) and a line EQUAL to `camel_routed_probe_total{route="proof-route"} 1`; the Prometheus text contains `camel_exchanges_total{route="proof-route"}` (presence, not an exact count: readiness and call-time paths may both count); OTel: `otel_sum_point_value(&otel_metrics, "camel.exchanges.total", &[("route.id", "proof-route")])` is `Some(n)` with `n >= 1`.
3. Assert the documented boundary in the same capture: `otel_sum_point_value(&harness.otel_metrics(), "camel.route.probe.total", &[]) == Some(1)` — exact empty attribute set, so an unexpected leaked attribute fails; and `otel_sum_point_value(&harness.otel_metrics(), "camel.routed.probe.total", &[("route", "proof-route")]) == Some(1)` — the documented way a user puts a route dimension on their own instrument. `docs/src/user-telemetry.md:50-53` states the instrument gets no route label unless the author declares one; the test pins that contract rather than inventing one.
4. Test `instrument_name_comes_from_config_not_exchange_data`: YAML route `id: proof-name`, steps `- metric: { inc: { name: orders_total } }`. Arrange exchange `Message::new("evil_total")` with headers `metric.name = "evil_total"` and `instrument.name = "camel_evil_total"`. Act `run_one`.
5. Assertions: `otel_metric_names` contains `camel.orders.total`; no exported name contains `evil`; the Prometheus text has a line EQUAL to `camel_orders_total 1`; the Prometheus text contains no `evil` substring and no `camel_evil`. Call `harness.stop().await` in both tests.

**Tests:**
- `route_label_is_present_on_both_backends`: harness with the route-probe YAML, one exchange → Prometheus lines `camel_route_probe_total 1` and `camel_routed_probe_total{route="proof-route"} 1`, `camel_exchanges_total{route="proof-route"}` present, OTel `camel.exchanges.total` point with `route.id="proof-route"` and value ≥ 1, user instruments carrying exactly their declared attributes (empty, and `route=proof-route`). Command: `CARGO_TARGET_DIR=/home/shared/tmp/telemetry-emission-proof/target cargo test -p camel-test --test telemetry_emission_proof_test route_label_is_present_on_both_backends`. Expected: pass.
- `instrument_name_comes_from_config_not_exchange_data`: harness with the name YAML, one adversarial exchange → only `camel_orders_total` / `camel.orders.total` exist, no `evil` name in either capture. Command: same binary, test name `instrument_name_comes_from_config_not_exchange_data`. Expected: pass.

**Acceptance:**
- All five prescribed tests pass in one run: `CARGO_TARGET_DIR=/home/shared/tmp/telemetry-emission-proof/target cargo test -p camel-test --test telemetry_emission_proof_test` exits 0 and reports 5 passed.
- The mission gate also passes once with the feature set: `CARGO_TARGET_DIR=/home/shared/tmp/telemetry-emission-proof/target cargo test -p camel-test --features integration-tests --test telemetry_emission_proof_test` exits 0.
- `cargo fmt --check --all` and `cargo clippy -p camel-test --all-targets -- -D warnings` exit 0.
- `rg -n "route=\"proof-route\"|route\\.id" crates/camel-test/tests/telemetry_emission_proof_test.rs` shows the assertions; no `#[ignore]`, no sleep.

- [x] 1.4
