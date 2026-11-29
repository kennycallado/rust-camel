# Tasks: metric-histogram-buckets

## camel-api

### Task 1.1: Histogram bucket grammar, load validation, and named errors

**Files:**
- `crates/camel-api/src/user_metrics.rs` (modified)
- `crates/camel-api/src/user_metrics_tests.rs` (modified)
- `crates/camel-api/src/lib.rs` (modified)

**Steps:**
1. In `user_metrics.rs`, add `pub const MAX_HISTOGRAM_BUCKETS: usize = 20;` with a doc comment stating the reason: each series carries one sample per boundary plus count and sum, so the cap bounds per-series memory and scrape size, and the number matches the planned config instruments surface (`rc-mmyrc`).
2. Add to `HistogramSpec` a field `#[serde(default)] pub buckets: Option<Vec<f64>>` with a doc comment: explicit upper boundaries, absent means backend default. Keep `deny_unknown_fields`.
3. Add four variants to `MetricStepError` (keep `Eq` by storing rendered text for the value). Every variant and every field gets a `///` doc comment in the style of the existing `InvalidValueHeader` (the missing-docs ratchet checks them):
   - `EmptyBucketList { instrument: String }` — message: `metric `{instrument}` declares an empty `buckets` list; omit the field to use the backend default`
   - `InvalidBucket { instrument: String, index: usize, value: String }` — message: `metric `{instrument}` bucket {index} value `{value}` must be finite and greater than zero`
   - `BucketsNotIncreasing { instrument: String, index: usize }` — message: `metric `{instrument}` buckets must be strictly increasing; bucket {index} is not greater than its predecessor`
   - `TooManyBuckets { instrument: String, count: usize, max: usize }` — message: `metric `{instrument}` declares {count} buckets; the maximum is {max}`
4. In `build_histogram`, after the existing `value.header` check and before constructing `HistogramInstrument`, validate `spec.buckets` when `Some(list)` in this order: empty list → `EmptyBucketList`; `list.len() > MAX_HISTOGRAM_BUCKETS` → `TooManyBuckets { instrument, count: list.len(), max: MAX_HISTOGRAM_BUCKETS }`; per element `!value.is_finite() || value <= 0.0` → `InvalidBucket { instrument, index, value: value.to_string() }`; for `index > 0`, `value <= list[index - 1]` → `BucketsNotIncreasing { instrument, index }`. Store `buckets: Option<Arc<[f64]>>` on `HistogramInstrument` (convert with `Arc::from(list)`).
5. In `lib.rs`, extend the existing `pub use user_metrics::{...}` re-export with `MAX_HISTOGRAM_BUCKETS`.
6. Add `buckets: None` to the existing `histogram_with` literal at `user_metrics_tests.rs:53` (adding a field to `HistogramSpec` breaks every struct literal). Add a test helper `fn histogram_step(buckets: Option<Vec<f64>>) -> MetricStepSpec` in `user_metrics_tests.rs` returning `record: HistogramSpec { name: "order_value_usd".to_string(), buckets, value: HistogramValueSpec { header: "value".to_string(), max: 1000.0 }, labels: BTreeMap::new() }` with `inc: None`.

**Tests:** (executable spec — name, arrange, act, assert)
- `bucket_list_must_be_strictly_increasing`: arrange `histogram_step(Some(vec![1.0, 5.0, 5.0]))` → act `MetricInstrument::from_spec` → assert `Err(MetricStepError::BucketsNotIncreasing { instrument: "order_value_usd".into(), index: 2 })`; repeat with `[5.0, 1.0]` → index 1. Command: `cargo test -p camel-api bucket_list_must_be_strictly_increasing`.
- `bucket_list_rejects_non_positive_and_non_finite`: four cases `[0.0, 1.0]`, `[-1.0, 1.0]`, `[f64::NAN]`, `[f64::INFINITY]` → assert `Err(InvalidBucket { instrument: "order_value_usd".into(), index: 0, value })` with `value == "0"`, `"-1"`, `"NaN"`, `"inf"` respectively. Command: `cargo test -p camel-api bucket_list_rejects_non_positive_and_non_finite`.
- `bucket_count_is_capped`: `(1..=21).map(f64::from).collect()` → assert `Err(TooManyBuckets { instrument: "order_value_usd".into(), count: 21, max: 20 })`; `(1..=20)` → assert `Ok`. Command: `cargo test -p camel-api bucket_count_is_capped`.
- `explicit_empty_bucket_list_is_rejected`: `histogram_step(Some(vec![]))` → assert `Err(EmptyBucketList { instrument: "order_value_usd".into() })`; also `histogram_step(None)` → assert `Ok`. Command: `cargo test -p camel-api explicit_empty_bucket_list_is_rejected`.
- `configured_buckets_are_kept_on_the_histogram_instrument`: `[0.5, 5.0, 50.0]` → assert `Ok` (field is private; the later declaration test in Task 1.2 is the behavioural proof). Command: `cargo test -p camel-api configured_buckets_are_kept_on_the_histogram_instrument`.

**Acceptance:**
- `cargo test -p camel-api` exits 0.
- `cargo clippy -p camel-api --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-unwrap` reports no new violation in the touched files.
- A route with 21 buckets fails load; a route with 20 is accepted (proven by the tests above).

- [x] 1.1

### Task 1.2: `declare_histogram` collector seam and processor wiring

**Files:**
- `crates/camel-api/src/metrics.rs` (modified)
- `crates/camel-api/src/user_metrics.rs` (modified)
- `crates/camel-api/src/user_metrics_tests.rs` (modified)
- `crates/camel-api/src/metrics_tests.rs` (modified)

**Steps:**
1. In `metrics.rs`, add to the `MetricsCollector` trait, after `record_histogram`:
   `fn declare_histogram(&self, _name: &str, _buckets: &[f64]) {}` with a doc comment: called once when a route instrument is built, before observations; default no-op; a collector that creates families or aggregation views lazily applies the list at creation; a collector that cannot change aggregation after construction refuses it; declarations are not replayed to collectors registered after the route was added.
2. Implement the forwarder in `impl MetricsCollector for MetricsHandle`: `self.inner.load().0.declare_histogram(name, buckets)`.
3. Implement the fan-out in `impl MetricsCollector for CompositeMetricsCollector`: loop `collector.declare_histogram(name, buckets)`.
4. In `MetricProcessor::new`, after building `Self`: if the instrument's histogram has `Some(buckets)`, call `collector.declare_histogram(&histogram.name, buckets)`. Add a private accessor `fn declared_histogram(&self) -> Option<(&str, &[f64])>` on `MetricInstrument` or match the field directly inside the module.
5. In `user_metrics_tests.rs`, extend the recording collector with `declared: Mutex<Vec<(String, Vec<f64>)>>`, an `fn declarations(&self) -> Vec<(String, Vec<f64>)>` getter, and a `declare_histogram` override that records.
6. In `metrics_tests.rs`, add `declare_histogram` recording to an existing fake (or a new `DeclarationCollector`), used by the handle-forwarding test.

**Tests:**
- `configured_buckets_are_declared_when_the_processor_is_built`: arrange a validated instrument from `histogram_step(Some(vec![0.5, 5.0, 50.0]))` and an `Arc<RecordingMetrics>` → act `MetricProcessor::new(instrument, collector.clone() as Arc<dyn MetricsCollector>)` → assert `collector.declarations() == vec![("order_value_usd".into(), vec![0.5, 5.0, 50.0])]`. Command: `cargo test -p camel-api configured_buckets_are_declared_when_the_processor_is_built`.
- `unconfigured_histogram_declares_nothing`: same with `None` → assert `collector.declarations().is_empty()`. Command: `cargo test -p camel-api unconfigured_histogram_declares_nothing`.
- `metrics_handle_forwards_histogram_declarations`: arrange two recording collectors registered through `MetricsHandle::new()` and `register` → act `handle.declare_histogram("order_value_usd", &[1.0, 10.0])` → assert both collectors recorded exactly one `("order_value_usd", [1.0, 10.0])`. Command: `cargo test -p camel-api metrics_handle_forwards_histogram_declarations`.

**Acceptance:**
- `cargo test -p camel-api` exits 0.
- `cargo clippy -p camel-api --all-targets -- -D warnings` exits 0.
- No new public constructor accepts a raw label vector (the existing invariant is untouched).

- [x] 1.2

## camel-prometheus

### Task 2.1: Prometheus creates the family from the declared boundaries

**Files:**
- `crates/services/camel-prometheus/src/metrics/mod.rs` (modified)
- `crates/services/camel-prometheus/src/metrics/tests.rs` (modified)
- `AGENTS.md` (modified)

**Steps:**
1. In `metrics/mod.rs`, add `const DEFAULT_BUCKETS: &[f64] = &[0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0];` with a comment: exactly the pre-change hardcoded list.
2. Add field `declared_buckets: dashmap::DashMap<String, std::sync::Arc<[f64]>>` to `PrometheusMetrics` and initialize it in `new()`.
3. Implement `fn declare_histogram(&self, name: &str, buckets: &[f64])` in `impl MetricsCollector for PrometheusMetrics`: `let normalized = normalize_prom_name(name);` then:
   - if `self.declared_buckets.get(&normalized)` exists and equals `buckets` → return silently;
   - if it exists and differs, or `self.dyn_histograms.contains_key(&normalized)` → `if self.warned.insert(format!("buckets:{normalized}")) { tracing::warn!(name, "histogram bucket declaration ignored: the family is already registered with different boundaries; restart to change buckets"); }` and return;
   - otherwise insert `Arc::from(buckets)`.
   Read guards must be dropped before any insert (the same no-nested-guard rule as the cap check).
4. In `record_histogram`, before the `dyn_histograms.entry(...)` call, compute `let buckets: Vec<f64> = self.declared_buckets.get(&normalized).map(|b| b.to_vec()).unwrap_or_else(|| DEFAULT_BUCKETS.to_vec());` and replace the inline bucket vector in `HistogramOpts` with `buckets`.
5. Append the five tests below to `src/metrics/tests.rs` (the module already imports `MetricsCollector`, `PrometheusMetrics`, and uses `tracing_test`).
6. In `AGENTS.md`, add one row to the `## COMPONENT LANES` fenced block: `camel-prometheus | local | cargo test -p camel-prometheus`. The crate has a `tests/` surface and is touched by this change, so the lane sweep requires the row.

**Tests:**
- `configured_buckets_replace_the_default`: arrange `PrometheusMetrics::new()`; `declare_histogram("order_value_usd", &[0.5, 5.0, 50.0, 500.0, 5000.0, 50000.0, 500000.0, 1000000.0])` → `record_histogram("order_value_usd", 7.0, &[])` → gather text → assert it contains `camel_order_value_usd_bucket{le="50"} 1` and `camel_order_value_usd_bucket{le="5"} 0`, and does not contain `le="0.001"` or `le="0.025"`.
- `default_buckets_unchanged_when_unconfigured`: fresh collector, no declaration → `record_histogram("legacy_value", 7.0, &[])` → assert the text contains `le="0.001"`, `le="0.005"`, `le="0.01"`, `le="0.025"`, `le="0.05"`, `le="0.1"`, `le="0.25"`, `le="0.5"`, `le="1"`, `le="2.5"`, `le="5"`, `le="10"` and `le="10"} 1`, and does not contain `le="0.0005"`.
- `observation_above_the_old_ceiling_is_resolvable`: declare `[1000.0, 100000.0, 1000000.0]` → `record_histogram("order_value_usd", 250000.0, &[])` → assert `le="100000"} 0`, `le="1000000"} 1`, `le="+Inf"} 1`.
- `first_bucket_declaration_wins_on_conflict`: `#[tracing_test::traced_test]`; declare `[1.0, 10.0]` then `[100.0, 1000.0]` → `record_histogram("order_value_usd", 50.0, &[])` → assert the family contains `le="10"` and not `le="100"`, and `logs_contain("bucket declaration ignored")`.
- `identical_bucket_redeclaration_is_silent`: `#[tracing_test::traced_test]`; declare `[1.0, 10.0]` twice → `record_histogram("order_value_usd", 5.0, &[])` → assert `!logs_contain("bucket declaration ignored")` and `le="10"} 1`.
- Commands: `cargo test -p camel-prometheus configured_buckets_replace_the_default`, and the same for each other name (all live in the lib test module).

**Acceptance:**
- `cargo test -p camel-prometheus --lib` exits 0 (this is also covered by `cargo test --workspace --lib`).
- `cargo clippy -p camel-prometheus --all-targets -- -D warnings` exits 0.
- The legacy default list is byte-identical to the pre-change vector.
- `bash scripts/gates-local.sh` prints no `NO LANE for camel-prometheus` and its lane row exits 0.

- [x] 2.1

## camel-otel

### Task 3.1: Pre-start declarations become a provider view; late declarations refused

**Files:**
- `crates/services/camel-otel/src/metrics.rs` (modified)
- `crates/services/camel-otel/src/metrics_buckets_tests.rs` (new)
- `crates/services/camel-otel/src/service.rs` (modified)
- `AGENTS.md` (modified)

**Steps:**
1. In `metrics.rs`, add `declared_buckets: dashmap::DashMap<String, Arc<[f64]>>` to `OtelMetrics` and initialize it in `new()`.
2. Implement `fn declare_histogram(&self, name: &str, buckets: &[f64])` in `impl MetricsCollector for OtelMetrics` (not start-gated for storage):
   - `let normalized = normalize_otel_name(name);`
   - if the map has an identical list → return silently;
   - if the map has a different list, or `self.started.load(Ordering::Acquire)` is true → warn once with key `format!("buckets:{normalized}")`: `tracing::warn!(name, "configured histogram buckets were not applied: the meter provider is already built; observations use the provider aggregation")`, and return without inserting;
   - otherwise insert `Arc::from(buckets)`.
3. Add `pub(crate) fn declared_histogram_buckets(&self) -> Vec<(String, Arc<[f64]>)>` returning a snapshot clone.
4. Add `pub(crate) fn histogram_view(declared: Vec<(String, Arc<[f64]>)>) -> impl Fn(&opentelemetry_sdk::metrics::Instrument) -> Option<opentelemetry_sdk::metrics::Stream> + Send + Sync + 'static`: build a `std::collections::HashMap<String, Arc<[f64]>>`; the closure returns `None` unless `instrument.kind() == InstrumentKind::Histogram` and the name is in the map; otherwise `Stream::builder().with_aggregation(Aggregation::ExplicitBucketHistogram { boundaries: bounds.to_vec(), record_min_max: true }).build().ok()`.
5. In `service.rs`, in the `meter_provider.is_none()` branch, build a mutable `SdkMeterProvider::builder()`, and when `self.metrics` has a non-empty snapshot, add `.with_view(crate::metrics::histogram_view(declared))`. Then `.build()`. Extend the imports with `Aggregation` only if needed (the helper lives in `metrics.rs`).
6. Add `#[cfg(test)] #[path = "metrics_buckets_tests.rs"] mod buckets_tests;` to `metrics.rs` (outside the existing `mod tests`).
7. In `metrics_buckets_tests.rs`, write the four tests below using `opentelemetry_sdk::metrics::InMemoryMetricExporter` (the dev-dependency already enables the `testing` feature). Wrap the exporter in a reader: `PeriodicReader::builder(exporter.clone()).build()` (same pattern as `tests/metrics_binding_test.rs:63`); `InMemoryMetricExporter` is a push exporter and does not implement `MetricReader`.
8. In `AGENTS.md`, add one row to the `## COMPONENT LANES` fenced block: `camel-otel | local | cargo test -p camel-otel`. The crate has a `tests/` surface and is touched by this change, so the lane sweep requires the row.

**Tests:**
- `otel_view_applies_declared_buckets`: arrange `OtelMetrics::new("t")`; `declare_histogram("order_value_usd", &[1000.0, 100000.0, 1000000.0])`; `let exporter = InMemoryMetricExporter::default(); let reader = PeriodicReader::builder(exporter.clone()).build(); let provider = SdkMeterProvider::builder().with_reader(reader).with_view(histogram_view(metrics.declared_histogram_buckets())).build();` → act `provider.meter("test").f64_histogram("camel.order.value.usd").build().record(250000.0, &[]); provider.force_flush().expect("flush");` → assert one histogram metric named `camel.order.value.usd` whose data point `bounds().collect::<Vec<_>>()` equals `[1000.0, 100000.0, 1000000.0]` and whose last finite bucket count is 1. Command: `cargo test -p camel-otel --lib otel_view_applies_declared_buckets`.
- `otel_declaration_after_start_is_refused`: `OtelMetrics::new("t")`; `mark_started()`; `declare_histogram("order_value_usd", &[1.0, 10.0])` → assert `declared_histogram_buckets().is_empty()` and `metrics.warned.contains("buckets:camel.order.value.usd")` (the child test module reads the private fields). Command: `cargo test -p camel-otel --lib otel_declaration_after_start_is_refused`.
- `otel_identical_declaration_is_stable`: declare the same list twice before start → assert the snapshot has exactly one entry with that list. Command: `cargo test -p camel-otel --lib otel_identical_declaration_is_stable`.
- `otel_identical_declaration_after_start_is_silent`: declare `[1.0, 10.0]` before start; `mark_started()`; declare `[1.0, 10.0]` again → assert the snapshot is unchanged and no key in `metrics.warned` starts with `buckets:`. Command: `cargo test -p camel-otel --lib otel_identical_declaration_after_start_is_silent`.

**Acceptance:**
- `cargo test -p camel-otel --lib` exits 0.
- `cargo clippy -p camel-otel --all-targets -- -D warnings` exits 0.
- `OtelService::start` compiles with the view registration; the meter provider is still built once.
- `bash scripts/gates-local.sh` prints no `NO LANE for camel-otel` and its lane row exits 0.

- [x] 3.1

## camel-dsl

### Task 4.1: Schema and YAML-load coverage for buckets

**Files:**
- `crates/camel-dsl/tests/schema_validation.rs` (modified)
- `crates/camel-dsl/tests/metric_step_tests.rs` (modified)

**Steps:**
1. In `schema_validation.rs`, extend `schema_publishes_the_metric_step` (around line 406) to resolve `$defs.HistogramSpec` and assert its `properties` object contains `buckets`, and that the property type mentions `array`.
2. In `metric_step_tests.rs`, add two YAML load tests. The YAML route uses `from: direct:start`, one step `metric: { record: { name: order_value_usd, buckets: [0.5, 5, 50, 500, 5000], value: { header: order.value, max: 1000 } } }`, and `camel_dsl::parse_yaml` is the action.

**Tests:**
- `schema_publishes_the_metric_step` (extended): `$defs.HistogramSpec.properties.buckets` exists and its `type` array/schema references `array`. Command: `cargo test -p camel-dsl schema_publishes_the_metric_step`.
- `yaml_route_with_buckets_loads`: act `camel_dsl::parse_yaml` on a route with `buckets: [0.5, 5, 50, 500, 5000]` → assert `Ok` and one route definition. Command: `cargo test -p camel-dsl yaml_route_with_buckets_loads`.
- `yaml_route_with_unsorted_buckets_fails_load`: act `camel_dsl::parse_yaml` with `buckets: [5, 1]` → assert `Err(CamelError::UserMetric(MetricStepError::BucketsNotIncreasing { instrument, index: 1 }))` and the message names `order_value_usd`. Command: `cargo test -p camel-dsl yaml_route_with_unsorted_buckets_fails_load`.

**Acceptance:**
- `cargo test -p camel-dsl` exits 0.
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0.

- [x] 4.1

## schemas

### Task 5.1: Regenerate JSON schema, camel-lint copy, and TS types

**Files:**
- `schemas/dsl/route-schema.json` (modified)
- `crates/camel-lint/schema/route-schema.json` (modified)
- `schemas/ts/HistogramSpec.ts` (modified)

**Steps:**
1. Run `cargo xtask schema` from the worktree.
2. Confirm `schemas/dsl/route-schema.json` publishes `buckets` under `HistogramSpec` and that `crates/camel-lint/schema/route-schema.json` is byte-identical.
3. Confirm `schemas/ts/HistogramSpec.ts` declares a `buckets` field whose type is `Array<number> | null` (the generated text may use `number[] | null`; assert the field exists and the type mentions `number` and `null`).
4. Run `cargo xtask schema --check` and confirm exit 0.

**Tests:**
- No new Rust test: the `--check` drift gate is the test. Command: `cargo xtask schema --check`, expected exit 0 after regeneration and non-zero before it.

**Acceptance:**
- `cargo xtask schema --check` exits 0.
- `git diff --stat` lists only the three generated artifacts (plus earlier task files).
- `crates/camel-lint/schema/route-schema.json` and `schemas/dsl/route-schema.json` are byte-identical (`cmp` exits 0).

- [x] 5.1

## docs

### Task 6.1: Metric page states default, configuration, +Inf meaning, and backend timing

**Files:**
- `docs/src/services/metrics.md` (modified)

**Steps:**
1. In the "User-defined instruments" section, replace the fixed-buckets bullet (currently lines 165-167) with a paragraph that states: the default Prometheus boundaries `0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1, 2.5, 5, 10`; that a value above `10` lands only in `+Inf` and cannot answer a size or latency question; and that `record.buckets` replaces the list.
2. Add a short YAML snippet showing `buckets: [0.5, 5, 50, 500, 5000, 50000, 500000, 1000000]` on the existing `record` example (do not add a second full example).
3. State the limits: at most 20 boundaries; finite, positive, strictly increasing; an invalid list fails load with a named error; an explicit empty list is rejected.
4. State the backend timing: Prometheus creates the family at first observation with the declared list; OTel applies a list declared before the context starts through a provider view; a list declared after the provider is built warns once and the observations keep the provider aggregation.
5. State the registration order: a collector must be registered before a route is added; declarations are not replayed to collectors registered later.
6. Keep the existing name-prefix and name-reuse bullets unchanged.
7. Run `cd docs && mdbook build` and `cd docs && mdbook test`. The page contains no new fenced Rust test blocks, so `mdbook test` must still exit 0.

**Tests:**
- Manual proof only (documentation task): `rg -n "0.001, 0.005" docs/src/services/metrics.md` returns the default list, and `rg -n "buckets" docs/src/services/metrics.md` shows the configuration and the OTel timing. Commands: `mdbook build`, `mdbook test` from `docs/`.

**Acceptance:**
- `cd docs && mdbook build` exits 0.
- `cd docs && mdbook test` exits 0.
- The page states the default list, the configuration, the `+Inf` consequence, the per-backend timing, and the registration-order caveat.
- No `docs/src/**` file other than `docs/src/services/metrics.md` changes (mission 652 boundary).

- [x] 6.1
