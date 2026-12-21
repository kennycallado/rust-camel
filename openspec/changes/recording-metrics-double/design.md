# Design: recording-metrics-double

## Approach

Add one canonical recording `MetricsCollector` test double in
`camel-api::test_support` and migrate the camel-processor doubles onto it.
Probe conclusions below are from a read of the worktree at `25911b9bd`
(re-verified against the `50719385b` probe; camel-component-seda line
references refreshed for the depth.rs extraction).

### Probe: the trait surface (22 methods, not 24)

`crates/camel-api/src/metrics.rs` defines `MetricsCollector: Send + Sync`
with **5 required** and **17 default** methods = **22 total**. (The earlier
draft miscounted 19 default / 24 total; this enumeration is authoritative.)

Required (5): `record_exchange_duration`, `increment_errors`,
`increment_exchanges`, `set_queue_depth`, `record_circuit_breaker_change`.

Default (17): `record_histogram`, `declare_histogram`, `record_counter`,
`increment_retry_attempt`, `increment_circuit_breaker_rejection`,
`set_route_state`, `clear_route_state`, `record_build_info`, `record_uptime`,
`record_component_operation`, `set_pinned_client_cache_size`,
`increment_pinned_client_cache_hit`, `increment_pinned_client_cache_miss`,
`set_allocator_memory`, `set_master_leadership`, `declare_instrument`,
`declared_instrument`.

`declared_instrument(&self, name: &str) -> Option<DeclaredInstrument>` is a
lookup query whose trait default returns `None`; `MetricsHandle` is the single
lookup authority (it answers from its own declaration store). The canonical
recording collector does **not** become a declaration authority: it records a
`DeclaredInstrumentQuery { name }` event for every call and returns `None`
(the trait default). Tests that need non-`None` lookup answers (currently only
`camel-api` `user_metrics_tests.rs:431`) must keep a separate lookup store or
wrap the collector; the canonical double is an observation log only.
`AllocatorStat` is a closed 4-variant enum (exhaustive-by-contract);
`DeclaredInstrument` is `Debug + Clone + PartialEq` (built via
`DeclaredInstrument::from_specs`). Production impls for reference:
`NoOpMetrics` (5 required only), `MetricsHandle` (all 22; declaration
authority), `CompositeMetricsCollector` (5 required + 16 default forwarders;
inherits default `declared_instrument -> None`).

### Probe: repo-wide double inventory (68 `impl` sites: 55 recording doubles + 13 non-doubles)

Baseline scan: `rg -n "impl\s+(camel_api::)?(metrics::)?MetricsCollector\s+for" --glob '*.rs'`
finds **68 sites**. Classification:

- **55 recording test doubles** across crates (inventory below).
- **13 non-doubles** (do not migrate):
  - Production/real or example impls: `crates/camel-api/src/metrics.rs:179`
    `NoOpMetrics`, `:290` `MetricsHandle`, `:461` `CompositeMetricsCollector`;
    `crates/services/camel-otel/src/metrics.rs:350` `OtelMetrics`;
    `crates/services/camel-prometheus/src/metrics/mod.rs:256`
    `PrometheusMetrics`; `examples/metrics-demo/src/main.rs:44`
    `ConsoleMetrics`; `examples/showcase/src/main.rs:195` `ShowcaseMetrics`.
  - Non-recording test doubles: `crates/components/camel-component-api/src/test_support.rs:103`
    `PanicRuntimeObservability` (panics on every method),
    `:144` `NoopRuntimeObservability` (no-op);
    `crates/components/camel-component-grpc/src/producer/mod.rs:1209`
    `NoopMetrics` (test no-op); `crates/components/camel-sql/src/consumer.rs:1985`
    `NoopMetricsForConsumer` (test no-op); `crates/components/camel-sql/src/producer.rs:1245`
    `NoopMetrics` (test no-op).
  - Scan artifact: `scripts/xtask/src/lint_metric_labels.rs:548` `MyCollector`
    is source text inside a raw-string lint fixture, not a compiled impl.

Every recording double ignores at least the required methods not listed under
"Meaningful methods"; none records `declared_instrument` except camel-api's
`user_metrics_tests` double, which has a real lookup store. "Order" below is
call order within the named storage; "separate" means no cross-method global
order exists. Every `Vec` retains duplicates unless noted.

#### camel-api (6 recording doubles)

| Site (`file:line` / type) | Meaningful methods | Storage / assertion read | Order & duplication |
|---|---|---|---|
| `crates/camel-api/src/metrics_tests.rs:43` `RecordingMetrics` | `record_exchange_duration`, `increment_errors`, `increment_exchanges`, `increment_retry_attempt`, `increment_circuit_breaker_rejection`, pinned-cache trio (`set_pinned_client_cache_size` records synthetic `1` entries, hit, miss), `set_allocator_memory`, `set_master_leadership`, `declare_histogram` | Nine separate `Mutex<Vec<…>>` fields (`durations`, `errors`, `exchanges`, `retries`, `rejections`, `pinned`, `allocator`, `leadership`, `declared`); tests lock fields directly and clone | Per-family order only (separate logs); duplicates preserved |
| `crates/camel-api/src/metrics_tests.rs:147` `SurfaceProbe` | Tags 15 methods by name (`record_exchange_duration`, `increment_errors`, `increment_exchanges`, `set_queue_depth`, `record_circuit_breaker_change`, `record_histogram`, `record_counter`, `increment_retry_attempt`, `increment_circuit_breaker_rejection`, `set_route_state`, `clear_route_state`, `record_build_info`, `record_uptime`, `record_component_operation`, `set_master_leadership`) | `Mutex<Vec<&'static str>>`; `tag()` push; payloads dropped; tests compare call-name lists | Global call-name order; duplicates preserved; payloads absent by design |
| `crates/camel-api/src/metrics_tests.rs:216` `TestMetrics` (in `test_custom_metrics_collector`) | `increment_exchanges` only (prints in others) | `AtomicU64` exchange count; loaded directly | Count only; duplicates accumulate |
| `crates/camel-api/src/metrics_tests.rs:602` `DeclaredRecorder` | `declare_instrument` | `Mutex<Vec<DeclaredInstrument>>`; `recorded()` clone | Exact order; duplicates preserved |
| `crates/camel-api/src/user_metrics_tests.rs:431` `RecordingMetrics` | `record_counter`, `record_histogram`, `declare_histogram`, `declared_instrument` (lookup authority from `instrument_declarations`) | Four `Mutex<Vec<…>>`: counters/histograms of `Recorded { name, value, labels }`, `declared` `(name, buckets)`, `instrument_declarations`; helper clones | Per-family order; labels keep input order; duplicates preserved; `declared_instrument` returns first matching declaration name (lookup store, not canonical) |
| `crates/camel-api/src/component_metrics.rs:170` `RecordingComponentMetrics` | `increment_errors`, `record_component_operation` | Separate `Mutex<Vec>` for errors `(route, type)` and ops `(component, operation, outcome)`; `errors()`/`ops()` clone | Separate per-family order; duplicates preserved |

#### camel-cli / camel-config / camel-dsl (4 recording doubles)

| Site | Meaningful methods | Storage / assertion read | Order & duplication |
|---|---|---|---|
| `crates/camel-cli/src/allocator_metrics.rs:153` `RecordingCollector` | `set_allocator_memory` | `Mutex<Vec<(AllocatorStat, u64)>>`; test locks directly and clones | Exact order (snapshot `vec![…]`); duplicates preserved |
| `crates/camel-cli/tests/language_failure_observability_test.rs:52` `RecordingMetrics` | `record_counter` | `Arc<Mutex<Vec<CounterCall { name, value, labels }>>>`, `Clone` shares; `calls()` clone | Global `record_counter` order; duplicates preserved |
| `crates/camel-config/src/context_ext.rs:2672` `RecordingCollector` | `increment_errors`, `record_component_operation` | Separate `Mutex<Vec>` errors/ops; direct lock read in test | Separate per-family order; duplicates preserved |
| `crates/camel-dsl/tests/metric_step_tests.rs:58` `RecordingMetrics` | `record_histogram`, `record_counter` | Separate `Mutex<Vec<(String, f64, Vec<(String, String)>)>>` counters/histograms; `counters()`/`histograms()` clone | Per-family order; labels input order; duplicates preserved |

#### camel-core (14 recording doubles)

| Site | Meaningful methods | Storage / assertion read | Order & duplication |
|---|---|---|---|
| `crates/camel-core/src/context_tests.rs:1479` `RecMetrics` | `increment_errors` | `Mutex<Vec<(String, String)>>`; `error_count()` filters and counts | Order not asserted; duplicates counted |
| `crates/camel-core/src/lifecycle/adapters/controller_component_context_tests.rs:6` `OpsRecorder` | `record_component_operation` | `Mutex<Vec<String>>` formatted `component:operation:outcome`; test locks/clones | Exact order; duplicates preserved |
| `crates/camel-core/src/lifecycle/adapters/endpoint_resolver_factory.rs:119` `CountingMetrics` | `record_counter` (value dropped, name+labels kept) | `Mutex<Vec<(String, Vec<(String,String)>)>>`; `counter_calls()` clone, `count_for()` filter+count | Per-call order; duplicates counted |
| `crates/camel-core/src/lifecycle/adapters/in_memory.rs:853` `StateRecorder` (in test fn) | `set_route_state` | `Mutex<Vec<(String, String)>>`; direct lock clone | Exact order; duplicates preserved |
| `crates/camel-core/src/lifecycle/adapters/route_compiler_span_tests.rs:937` `ExchangesCounter` | `increment_exchanges` | `Mutex<u32>`; direct lock read | Count only; duplicates accumulate |
| `crates/camel-core/src/lifecycle/adapters/route_compiler_span_tests.rs:1001` `HistogramRecorder` | `record_histogram` (value dropped; `record_histogram:name:k=v…`) | `Mutex<Vec<String>>`; `snapshot()` clone | Global call order; duplicates preserved |
| `crates/camel-core/src/lifecycle/adapters/route_compiler_tests.rs:1686` `LanguageMetricRecorder` | `record_counter` (value dropped; `name:k=v…`) | `Mutex<Vec<String>>`; `counter_calls()` prefix filter, `counter_calls_named(name)` filter | Global order within filtered vectors; duplicates preserved |
| `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:1817` `LabelCaptureCollector` | `record_counter` (value dropped; `name:k=v…`) | `Arc<Mutex<Vec<String>>>`; test locks/filter | Global order; duplicates preserved |
| `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:6299` `RecordingCollector` | 5 required + `record_histogram` + `record_counter`; lossy (`method:primary-arg`; drops duration/depth/from/to/value/labels) | `Arc<Mutex<Vec<String>>>` shared through `RecordingLifecycle`/runtime; `recording_has` + prefix counts | Global call order; duplicates preserved/counted |
| `crates/camel-core/src/shared/components/domain/registry.rs:276` `RecordingMetrics` | `increment_errors`, `record_component_operation`, `record_counter` (value kept, labels dropped) | `Arc<Mutex<RecordingState { errors, component_ops, counters }>>`; getters clone | Per-family order, no cross-family order; duplicates preserved |
| `crates/camel-core/src/shared/observability/adapters/tracer_tests.rs:782` `RecordingMetrics` | `record_exchange_duration`, `increment_errors`, `increment_exchanges`, `increment_circuit_breaker_rejection`, `record_histogram`, `record_counter` (pushes **two** entries: `record_counter:key` and `record_counter_value:name=value`) | `Mutex<Vec<String>>`; `snapshot()`, `counter_calls()` filter | Global order matters (paired entries); duplicates preserved |
| `crates/camel-core/tests/disposition_metrics.rs:58` `RecMetrics` | `record_counter` (value dropped; name+labels kept) | `Mutex<Vec<(String, Vec<(String,String)>)>>`; `names()` clone, `find()` first match | Per-call order; duplicates preserved; `find` selects first matching |
| `crates/camel-core/tests/metrics_tests.rs:40` `TestMetrics` | `increment_exchanges` | `AtomicU64`; `get_exchange_count()` | Count only; duplicates accumulate |
| `crates/camel-core/tests/template_reload_test.rs:291` `RecordingMetrics` | `record_counter` | `Mutex<Vec<CounterRecord { name, value, labels }>>`; direct lock read | Exact order/value/labels; duplicates preserved |

#### camel-processor (5 recording doubles — migration slice)

| Site | Meaningful methods | Storage / assertion read | Order & duplication |
|---|---|---|---|
| `crates/camel-processor/src/aggregator.rs:2447` `ErrorRecorder` | `increment_errors` records `(route, type)` then `Notify::notify_one` | `Arc<Mutex<Vec<(String,String)>>>` + `Arc<tokio::sync::Notify>`; `recorded()` clone, `has_kind()` any, `wait_for_kind()` event-driven loop | Exact Vec order (`recorded() == vec![…]`); duplicates preserved; notify lost-wake-safe via stored permit |
| `crates/camel-processor/src/aggregator.rs:2629` `QueueDepthRecorder` | `set_queue_depth` | `Mutex<Vec<(String, usize)>>`; `await_depth_sample` polls locked Vec every 20 ms up to a 2 s wall deadline for any `q == label && pred(d)` | Chronological samples; duplicates retained; tests need existence of matching sample (zero and positive samples both asserted), not vector equality |
| `crates/camel-processor/src/cache_eip.rs:2142` `RecordingMetricsCollector` | `record_counter` | `Arc<Mutex<Vec<(String, f64, Vec<(String,String)>)>>>`; `Clone` shares; tests clone inner `counters` handle. **7 assertion sites: 5 exact-tuple presence checks** (`recorded.contains(&(name, 1.0, labels))`) **plus 2 name-only absence predicates** (`!recorded.iter().any(|(name, _, _)| name == "camel.cache.peek_stale_served")` at `cache_eip.rs:2449-2454` and `name == "camel.cache.invalidations"` at `:2484-2489`) | `.contains` does not assert order; duplicates and exact label order retained; absence predicates must stay name-only (they assert zero calls for that metric regardless of value/labels; cannot become `!contains(tuple)`) |
| `crates/camel-processor/src/idempotent_consumer_tests.rs:873` `RecordingMetrics` | `record_counter` | `Arc<Mutex<Vec<(String, f64, Vec<(String,String)>)>>>`; `Clone` shares; `counters()` clone; tests filter by name, assert `len() == 1`, value, label membership | Per-call order; duplicates would break `len == 1`; 5 assertion sites |
| `crates/camel-processor/src/resequencer/mod.rs:967` `ErrorRecorder` | `increment_errors` | `Arc<Mutex<Vec<(String,String)>>>`; `recorded()` clone | Exact Vec order (`recorded() == vec![…]`); duplicates preserved |

Verified NOT metrics doubles in camel-processor: `cache_eip.rs:1925`
`EventRecorder` is a `tracing_subscriber::Layer`; `data_format/test_util.rs`
`Recorder` is a `tracing::Subscriber` (warn-log capture).

#### camel-test (3 recording doubles)

| Site | Meaningful methods | Storage / assertion read | Order & duplication |
|---|---|---|---|
| `crates/camel-test/tests/component_emission_test.rs:138` `EmissionRecorder` | `increment_errors` (`component:error_type`), `record_component_operation` (`component:operation:outcome`) | Separate `Mutex<Vec<String>>` ops/errors; `ops()`/`errors()` clone | Separate per-family order; duplicates preserved |
| `crates/camel-test/tests/metrics_wiring_test.rs:91` `RecordingCollector` | 5 required + `record_histogram` + `record_counter`; lossy (`method:key`; drops error type, depth, `from`/`to`, histogram value, counter value and labels) | `Arc<Mutex<Vec<String>>>`; `snapshot()` clone; tests count prefixes/contains | Global call order; duplicates preserved/counted |
| `crates/camel-test/tests/support/master_probe.rs:32` `DelegateLifecycleProbe` | `record_counter` only when name is `master_delegate_lifecycle_total`; extracts `event` label | `Mutex<Vec<String>>` events; `count(event)` filters | Order not asserted; duplicates counted |

#### camel-component-api (4 recording doubles)

| Site | Meaningful methods | Storage / assertion read | Order & duplication |
|---|---|---|---|
| `crates/components/camel-component-api/src/network_retry_tests.rs:982` `RecordingMetrics` | `increment_errors`, `increment_retry_attempt` | Separate `Mutex<Vec<(String,String)>>` attempts/errors; direct lock reads | Separate per-family order; duplicates preserved/counted |
| `crates/components/camel-component-api/src/runtime_observability.rs:126` `RecordingCollector` | `increment_errors`, `record_component_operation` | Separate `Mutex<Vec>` errors/ops; `errors()`/`ops()` clone | Separate per-family order; duplicates preserved |
| `crates/components/camel-component-api/src/test_support.rs:178` `RecorderCollector` | `increment_errors`, `record_component_operation` | `Arc<RecorderState { errors, ops }>` shared with `RecordingRuntimeObservability`; `errors()`/`ops()` clone | Separate per-family order; duplicates preserved |
| `crates/components/camel-component-api/tests/runtime_observability_tests.rs:30` `RecordingMetrics` | `increment_errors` | `Mutex<Vec<(String,String)>>`; direct lock read | Push order; duplicates preserved |

#### components / services (19 recording doubles)

| Site | Meaningful methods | Storage / assertion read | Order & duplication |
|---|---|---|---|
| `crates/components/camel-component-grpc/src/server.rs:883` `RecordingMetrics` | `increment_errors` | `Arc<Mutex<Vec<(String,String)>>>`; shared errors `Arc` read after run | Push order; duplicates preserved |
| `crates/components/camel-component-keycloak/src/keycloak_consumer.rs:371` `RecordingMetrics` | `increment_errors` | `Arc<Mutex<Vec<(String,String)>>>`; shared errors `Arc` | Push order; duplicates preserved |
| `crates/components/camel-component-llm/src/producer_chat_tests.rs:425` `RecordingMetrics` | `record_histogram` | `Mutex<Vec<(String,f64,Vec<(String,String)>)>>`; test locks directly | Push order; exact value/labels; duplicates preserved |
| `crates/components/camel-component-seda/src/lib.rs:3932` `ScopedOpsRecorder` | `record_component_operation` | `Arc<Mutex<Vec<(String,String,String)>>>`; `Clone` shares; test clones inner handle, asserts len==1 and fields | Vec order; len assertion makes duplicates observable |
| `crates/components/camel-component-seda/src/lib.rs:4010` `QueueDepthRecorder` | `set_queue_depth` | `Arc<Mutex<Vec<(String,usize)>>>`; `Clone` shares; tests lock and inspect samples | Chronological samples; duplicates retained; gauge test checks positives/transitions |
| `crates/components/camel-component-wasm/src/host_functions.rs:990` `RecMetrics` | `record_counter` (value dropped; name+labels) | `Mutex<Vec<(String, Vec<(String,String)>)>>`; `contains(name, labels)` exact any-match | Order not asserted; duplicates not collapsed |
| `crates/components/camel-container/src/lib.rs:2715` `RecordingMetrics` | `increment_errors` | `Mutex<Vec<(String,String)>>`; test locks, asserts len==1 and tuple | Order/duplication observed via len==1 |
| `crates/components/camel-direct/src/direct_tests.rs:37` `RecordingMetrics` | `increment_errors` | `Arc<Mutex<Vec<(String,String)>>>`; shared errors `Arc` | Push order; duplicates preserved |
| `crates/components/camel-file/src/lib.rs:4484` `RecordingMetrics` | `increment_errors` | `Arc<Mutex<Vec<(String,String)>>>`; shared errors `Arc` | Push order; duplicates preserved |
| `crates/components/camel-http/src/client_cache.rs:214` `RecordingCollector` | pinned-cache trio | `Mutex<Vec<String>>` (`hit:comp`, `miss:comp`, `size:comp:n`); `count()` equality filter/count, `total()`, `sizes()` ordered parse | Exact per-call strings; counts duplicates; size order preserved (`sizes().last()`) |
| `crates/components/camel-http/src/lib_tests.rs:4649` `ErrorRecordingRuntime` | `increment_errors` | `Arc<Mutex<Vec<(String,String)>>>`; test locks shared `errors` Arc | Push order; duplicates preserved |
| `crates/components/camel-kafka/src/consumer.rs:691` `RecordingMetrics` | `increment_errors` | `Arc<Mutex<Vec<(String,String)>>>`; shared errors `Arc` returned by helper | Push order; duplicates preserved |
| `crates/components/camel-master/src/tests.rs:571` `RecordingMetricsCollector` | `record_counter`, `set_master_leadership` (records synthetic counter event `camel_master_is_leader`, value 1/0, label `lock`) | `Mutex<Vec<(String,f64,Vec<(String,String)>)>>`; `counters_named()` filter order, `nth_global_index()` global insertion index, `leadership_gauge()` last match | Global cross-metric insertion order **is asserted** (`nth_global_index`); duplicates preserved; gauge uses last-wins scan |
| `crates/components/camel-sql/src/consumer.rs:783` `RecordingMetrics` | `increment_errors` | `Arc<Mutex<Vec<(String,String)>>>`; shared errors `Arc` | Push order; duplicates preserved |
| `crates/components/camel-stream/src/consumer_tests.rs:18` `RecordingMetrics` | `increment_errors` | `Arc<Mutex<Vec<(String,String)>>>`; shared `ErrorLog` | Push order; duplicates preserved |
| `crates/components/camel-timer/src/lib.rs:878` `RecordingMetrics` | `increment_errors` | `Arc<Mutex<Vec<(String,String)>>>`; shared errors `Arc` | Push order; duplicates preserved |
| `crates/components/camel-ws/src/test_doubles.rs:36` `RecordingMetrics` | `increment_errors`, `increment_retry_attempt`, `record_component_operation` | Separate `Mutex` attempts/component_ops + `Arc<Mutex>` errors; shared `pub(crate)` fields read directly | Separate per-family order; duplicates preserved and counted |
| `crates/services/camel-otel/src/route_exclusion_tests.rs:35` `RecordingCollector` | `increment_exchanges`, `record_exchange_duration`, `increment_errors` | `Mutex<Vec<String>>` (`route:exchanges|duration|errors`); `snapshot()` clone | Global order; duplicates preserved |
| `crates/services/camel-redis-repo/src/test_metrics.rs:51` `RecordingMetrics` | `increment_errors`, `record_component_operation` | Separate `Mutex<Vec>` errors/ops; `ops()` renders `component:operation:outcome`, `errors()` clone | Separate per-family order; duplicates preserved |

The doubles share one storage idiom: `Arc<Mutex<Vec<…>>>` or plain
`Mutex<Vec<…>>`, poison recovery via
`unwrap_or_else(|e| e.into_inner())` or `expect(...)`, `Clone` sharing the
inner log when present, and tests wrapping in `Arc::new(...)` when the
runtime needs `Arc<dyn MetricsCollector>`. Two doubles materialize synthetic
counter events from non-counter methods (`camel-master` `set_master_leadership`;
`metrics_tests` pinned-cache synthetic entries). Lossy string-formatting
doubles discard fields; the canonical collector replaces only the five
camel-processor doubles in this slice.

### Probe: the camel-processor set (exact — 5 doubles)

| Double | Location | Records | Assertion shape |
|---|---|---|---|
| `ErrorRecorder` | `aggregator.rs:2447-2459` (cfg(test)) | `increment_errors` → `(route, error_type)` + `Notify::notify_one` | `recorded() == vec![("aggregator:test", "aggregator:timeout_task_panic")]`; `wait_for_kind(kind)` event-driven wait (test runs `start_paused = true`, so wall-clock polling is deliberately forbidden) |
| `QueueDepthRecorder` | `aggregator.rs:2629-2640` (cfg(test)) | `set_queue_depth` → `(queue, depth)` | `await_depth_sample(&recorder, label, pred)` polls any sample with `q == label && pred(d)`; used by 3 tests |
| `ErrorRecorder` | `resequencer/mod.rs:967-978` (cfg(test)) | `increment_errors` → `(route, error_type)` | `recorded() == vec![("test-route", "resequencer:post_continuation_panic")]` |
| `RecordingMetrics` | `idempotent_consumer_tests.rs:873-892` | `record_counter` → `(name, value: f64, labels: Vec<(String,String)>)` | canonical `CounterRecording` alias replaces local `type CounterRecording = Vec<(String, f64, Vec<(String,String)>)>`; 5 assertion sites filter by name, assert count, value, and label membership |
| `RecordingMetricsCollector` | `cache_eip.rs:2142-2158` (cfg(test)) | `record_counter` → `(name, value, labels)` | 7 assertion sites share `collector.counters` (`Arc<Mutex<Vec>>`), lock + clone: **5 exact-tuple presence checks** `.contains(&(name, 1.0, labels))` (`hits`, `misses`, `peek_stale_served`, `invalidations`×2) plus **2 name-only absence predicates** (`!recorded.iter().any(|(name, _, _)| name == …)` for `peek_stale_served` and `invalidations`, lines 2449-2454 and 2484-2489) |

Baseline test counts (verified with robust attribute regex; full names in
`/home/shared/tmp/recording-metrics-double/baseline-source-tests.json`,
`cargo test -p camel-processor` EXIT 0 in
`/home/shared/tmp/recording-metrics-double/baseline-processor.log`):
aggregator **64** (includes argumented `#[tokio::test(start_paused = true)]`
attributes), resequencer **9**, idempotent **42**, cache_eip **41**. Migration
must keep these counts and test names unchanged.

### Canonical collector design

New file `crates/camel-api/src/test_support/metrics.rs`, re-exported from
`test_support.rs`
(`pub use metrics::{CounterRecording, MetricEvent, RecordingMetricsCollector};`).
Compiles under the existing `#[cfg(any(test, feature = "test-support"))]`
gate on `test_support` — zero new Cargo edges (ADR-0055 non-cyclic
test-support pattern: helpers live in the lowest crate, consumers already
dev-depend on it with `test-support`). `camel-api` already depends on
`tokio` with `sync` in production and `macros`/`test-util` in dev; `Notify`
is available without a new dependency or feature.

```rust
/// One recorded `MetricsCollector` call, in call order.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum MetricEvent {
    ExchangeDuration { route_id: String, duration: Duration },
    Errors { route_id: String, error_type: String },
    Exchanges { route_id: String },
    QueueDepth { queue: String, depth: usize },
    CircuitBreakerChange { route_id: String, from: String, to: String },
    Histogram { name: String, value: f64, labels: Vec<(String, String)> },
    DeclareHistogram { name: String, buckets: Vec<f64> },
    Counter { name: String, value: f64, labels: Vec<(String, String)> },
    RetryAttempt { scheme: String, operation: String },
    CircuitBreakerRejection { route: String },
    RouteState { route: String, state: String },
    ClearRouteState { route: String },
    BuildInfo { version: String, git_sha: String },
    Uptime { seconds: f64 },
    ComponentOperation { component: String, operation: String, outcome: String },
    PinnedClientCacheSize { component: String, entries: u64 },
    PinnedClientCacheHit { component: String },
    PinnedClientCacheMiss { component: String },
    AllocatorMemory { stat: AllocatorStat, bytes: u64 },
    MasterLeadership { lock: String, leader: bool },
    DeclareInstrument { declaration: DeclaredInstrument },
    DeclaredInstrumentQuery { name: String },
}

/// Ordered `record_counter` projection: `(name, value, labels)`.
pub type CounterRecording = Vec<(String, f64, Vec<(String, String)>)>;

/// The canonical recording `MetricsCollector` test double (ADR-0055).
#[derive(Clone)]
pub struct RecordingMetricsCollector {
    events: Arc<Mutex<Vec<MetricEvent>>>,
    errors_notify: Arc<tokio::sync::Notify>,
}

impl RecordingMetricsCollector {
    pub fn new() -> Self;
    /// Full event log snapshot, call order.
    pub fn events(&self) -> Vec<MetricEvent>;
    /// `increment_errors` calls as `(route_id, error_type)`, call order.
    pub fn errors(&self) -> Vec<(String, String)>;
    /// `set_queue_depth` calls as `(queue, depth)`, call order.
    pub fn queue_depths(&self) -> Vec<(String, usize)>;
    /// `record_counter` calls as `(name, value, labels)`, call order.
    pub fn counters(&self) -> CounterRecording;
    /// Event-driven wait (no wall-clock polling): resolves once any
    /// `increment_errors` call has `error_type` matching the argument.
    pub async fn wait_for_error(&self, error_type: &str);
}

impl Default for RecordingMetricsCollector { /* new() */ }
impl MetricsCollector for RecordingMetricsCollector { /* all 22 methods record */ }
```

The enum has exactly **22 variants**, one per trait method; `DeclaredInstrumentQuery`
is the recorded lookup call and its impl returns `None` (trait default,
no declaration authority). `#[non_exhaustive]` follows the workspace public
enum policy / `lint-non-exhaustive`. `CounterRecording` is the public
re-exported alias for `counters()` (avoids clippy `type_complexity`; the
migrated idempotent tests reuse it instead of defining a local alias).

Decisions:

- **Single ordered `Vec<MetricEvent>` log**, typed queries filter it.
  Cross-method call order survives (a doubled parallel-store design would
  lose it); `events()` is the authority, typed helpers are convenience
  projections with exactly the tuple shapes the migrated assertions use.
  Labels preserve input order; no dedupe or sorting anywhere; every call
  pushes one event (`events().len()` equals total trait calls, including
  `declared_instrument` queries).
- **`Clone` sharing `Arc<Mutex<Vec>>` + `Arc<Notify>`**, `Default`/`new()` —
  matches the existing doubles' idiom (`ErrorRecorder`, `RecordingMetrics`
  are Clone-sharing; tests that need `Arc<dyn MetricsCollector>` wrap in
  `Arc::new(...)` as today).
- **Poison recovery** `lock().unwrap_or_else(|e| e.into_inner())` — the
  doubles' convention; `lint-unwrap` safe.
- **All 22 methods are overridden and record**, including
  `declared_instrument -> None` (`DeclaredInstrumentQuery { name }`). No
  declaration store is added; tests needing lookup answers keep their own
  lookup authority (existing `user_metrics_tests.rs` double stays as a
  follow-up).
- **`wait_for_error` owns the Notify wake** inside the canonical collector,
  replacing the aggregator's local `ErrorRecorder` wrapper. Implementation is
  settled as: `increment_errors` pushes the event, drops the mutex, then calls
  `errors_notify.notify_waiters()`; `wait_for_error` pins and `enable()`s a
  `Notified` future *before* checking `errors()` in a loop, then awaits it
  when absent. The enabled registration prevents a lost wake, the log-backed
  check catches events that landed before registration, and all waiters wake
  to recheck (so concurrent waiters for different error kinds are safe).
  Event-driven on the Tokio clock only (safe under `start_paused = true`);
  no wall-clock polling and no local forwarding wrapper remains in
  camel-processor. `camel-api` already has direct `tokio` with `sync`, so no
  dependency/feature change is needed; this helper is a single justified
  async convenience on the canonical collector, not a general wrapper.
- **Doc comment** names it the canonical recording double and cites
  ADR-0055 (test-support lives in the lowest crate; no publish-topology
  cycles).
- Minimal public surface: the struct, the event enum, `CounterRecording`
  alias, `new`, 4 query helpers, and `wait_for_error`. No `clear()`, no
  public notify hooks, no per-name filter methods — the migrated assertions
  keep their `.iter().filter(...)` shape; the only async helper is
  `wait_for_error` (justified by the existing `Notify` requirement, not a
  general wrapper).

### Assertion mapping (no weakening, no forwarding wrapper)

All five camel-processor doubles are **deleted** and replaced directly with
`camel_api::test_support::RecordingMetricsCollector`; no local forwarding
wrapper remains.

| Test site | Before | After |
|---|---|---|
| aggregator `panicking_timeout_task_is_observable_at_shutdown` | `ErrorRecorder` records + wakes `Notify`; `wait_for_kind`; `recorded() == vec![(route, kind)]` | `RecordingMetricsCollector::default()`; keep the exact existing reporting wait wrapper `tokio::time::timeout(Duration::from_secs(2), recorder.wait_for_error("aggregator:timeout_task_panic")).await.expect("timeout-task panic must be reported (red on main: missing reporting)")` (replace only `wait_for_kind` with canonical `wait_for_error`; same 2 s paused Tokio timeout and exact expect message); assert `recorder.errors() == vec![("aggregator:test".into(), "aggregator:timeout_task_panic".into())]`. Wrapper and its Notify field are gone; canonical `wait_for_error` owns the event-driven wake (paused-time safe). Recording strength unchanged and additional hooks are now recorded, never less. |
| aggregator ×3 queue-depth tests | `QueueDepthRecorder` + `await_depth_sample(&recorder, …)` polls `recorder.0.lock()` | `RecordingMetricsCollector`; `await_depth_sample` takes `&RecordingMetricsCollector` and polls `recorder.queue_depths()`. Predicate and 2 s deadline unchanged. |
| resequencer `panicking_post_continuation_is_observable_at_shutdown` | `ErrorRecorder::default()`; `recorded() == vec![("test-route", "resequencer:post_continuation_panic")]` | `RecordingMetricsCollector::default()` behind the same `Arc::new(recorder.clone())`; assertion `recorder.errors() == vec![…]` — identical tuple, identical strength. |
| idempotent 5 counter assertions | `metrics.counters()` → `Vec<(name, value, labels)>` filter by name | `metrics.counters()` (canonical) returns `CounterRecording` (`Vec<(String, f64, Vec<(String,String)>)>`); filter bodies untouched; local `CounterRecording` alias removed in favor of re-export. `RecordingRt`/`recording_rt()` hold `Arc<RecordingMetricsCollector>`. |
| cache_eip 7 counter assertions | `counters.lock().unwrap().clone()` then 5× `.contains(&(name, 1.0, labels))` and 2× `!recorded.iter().any(|(name, _, _)| name == …)` | Canonical collector cloned for post-run read (`Clone` shares the log); `collector.counters()` snapshot. Keep the 5 exact-tuple `.contains` equality checks (`hits`, `misses`, `peek_stale_served`, `invalidations`×2) and keep the 2 absence predicates **name-only** (`any(|(name, _, _)| name == "camel.cache.peek_stale_served")` / `name == "camel.cache.invalidations"` — both must remain false). Do NOT rewrite absence as `!contains(tuple)`: a different value/label would escape. The shared `Arc<Mutex>` alias disappears. |

Test names, test counts, and assertion strength are unchanged. No wrapper
forwarding exists anywhere after migration; the only async helper is the
canonical `wait_for_error` (and the existing polling helper for queue depth,
retained because those tests intentionally poll samples rather than wait on a
single error kind).

### Unit tests for the collector (camel-api)

In-module `#[cfg(test)] mod tests` in `test_support/metrics.rs` (runs in
both `--lib` and `--features test-support` since the parent module is
`cfg(any(test, feature = "test-support"))`):

1. `errors_record_route_and_type_in_order` — fresh collector; call
   `increment_errors("route-a", "err-1")`, `increment_errors("route-b",
   "err-2")`, `increment_errors("route-a", "err-1")`; assert `errors() ==
   vec![("route-a","err-1"), ("route-b","err-2"), ("route-a","err-1")]` and
   `events()` is exactly 3 `MetricEvent::Errors` with those route/type payloads
   in the same order (equal duplicate retained).
2. `queue_depths_record_label_and_depth_in_order` — fresh collector; call
   `set_queue_depth("aggregator:r", 2)`, `set_queue_depth("seda:q", 0)`,
   `set_queue_depth("aggregator:r", 2)`; assert `queue_depths() ==
   vec![("aggregator:r",2), ("seda:q",0), ("aggregator:r",2)]` and `events()`
   is exactly 3 `QueueDepth` events with those payloads (order and duplicate
   retained).
3. `counters_record_name_value_and_labels` — fresh collector; call
   `record_counter("hits", 1.5, &[("z","2"), ("a","1"), ("z","2")])`, the same
   call again, and `record_counter("bare", 0.0, &[])`; assert `counters() ==
   vec![("hits",1.5,vec![("z","2"),("a","1"),("z","2")]),
   ("hits",1.5,vec![("z","2"),("a","1"),("z","2")]),
   ("bare",0.0,vec![])]` (input label order including repeated key preserved;
   duplicate counter retained) and `events()` is exactly those 3 `Counter`
   events in order.
4. `histograms_record_observations_and_declarations` — fresh collector; call
   `record_histogram("latency", 0.25, &[("route","r1"),
   ("to_uri","direct:a"), ("route","r1")])` then
   `declare_histogram("latency", &[0.1, 0.5, 1.0])`; assert `events() ==
   vec![Histogram { name: "latency", value: 0.25, labels:
   vec![("route","r1"), ("to_uri","direct:a"), ("route","r1")] },
   DeclareHistogram { name: "latency", buckets: vec![0.1, 0.5, 1.0] }]` and
   `errors()`/`queue_depths()`/`counters()` are empty.
5. `component_operation_records_component_operation_outcome` — fresh
   collector; call `record_component_operation("http", "request", "success")`
   then `record_component_operation("seda", "produce", "failure")`; assert
   `events()` is exactly those 2 `ComponentOperation` events in order with
   all three fields.
6. `pinned_client_cache_records_size_hit_miss` — fresh collector; call
   `set_pinned_client_cache_size("http", 3)`,
   `increment_pinned_client_cache_hit("http")`,
   `increment_pinned_client_cache_miss("http")`,
   `set_pinned_client_cache_size("http", 2)`,
   `increment_pinned_client_cache_hit("http")`; assert `events()` is exactly
   those 5 events in order (entries 3 then 2; repeated hit retained).
7. `remaining_methods_record_structured_events` — fresh collector; build a
   valid declaration `app_orders` (counter, unit `One`, no labels,
   `buckets: None`) via `DeclaredInstrument::from_specs`. Through `&dyn
   MetricsCollector` call in order: `record_exchange_duration("route-dur",
   Duration::from_millis(125))`, `increment_exchanges("route-ex")`,
   `record_circuit_breaker_change("route-cb", "closed", "open")`,
   `increment_retry_attempt("http", "request")`,
   `increment_circuit_breaker_rejection("route-cb")`,
   `set_route_state("route-cb", "Started")`, `clear_route_state("route-cb")`,
   `record_build_info("1.2.3", "abc123")`, `record_uptime(12.5)`,
   `set_allocator_memory(AllocatorStat::Resident, 4096)`,
   `set_master_leadership("lock-a", true)`, `declare_instrument(&declaration)`,
   `declared_instrument("app_orders")`. Assert the last returns `None`; assert
   `events()` is exactly: `ExchangeDuration { route_id: "route-dur", duration:
   125ms }`, `Exchanges { route_id: "route-ex" }`, `CircuitBreakerChange {
   route_id: "route-cb", from: "closed", to: "open" }`, `RetryAttempt {
   scheme: "http", operation: "request" }`, `CircuitBreakerRejection { route:
   "route-cb" }`, `RouteState { route: "route-cb", state: "Started" }`,
   `ClearRouteState { route: "route-cb" }`, `BuildInfo { version: "1.2.3",
   git_sha: "abc123" }`, `Uptime { seconds: 12.5 }`, `AllocatorMemory { stat:
   AllocatorStat::Resident, bytes: 4096 }`, `MasterLeadership { lock:
   "lock-a", leader: true }`, `DeclareInstrument { declaration:
   declaration.clone() }`, `DeclaredInstrumentQuery { name: "app_orders" }`, in
   that order; typed queries `errors()`, `queue_depths()`, and `counters()`
   are empty.
8. `events_preserve_cross_method_call_order_and_duplicates` — fresh
   collector; call `record_exchange_duration("r", Duration::from_millis(10))`,
   `increment_errors("r", "e")`, `increment_exchanges("r")`,
   `increment_errors("r", "e")`, `record_histogram("h", 0.5, &[])`,
   `record_exchange_duration("r", Duration::from_millis(10))`; assert
   `events()` equals those 6 variants in that interleaved order, including
   both equal `Errors` and both equal `ExchangeDuration` entries; assert
   `errors() == vec![("r","e"), ("r","e")]` and `queue_depths()`/`counters()`
   are empty.
9. `clone_shares_the_event_log` — assert `RecordingMetricsCollector::default()`
   and `::new()` both have empty `events()`, `errors()`, `queue_depths()`,
   `counters()`. Then create `original`, `clone = original.clone()`; call
   `original.increment_errors("r", "e1")`; `let snapshot = clone.events()`
   equals `[Errors { route_id: "r", error_type: "e1" }]`; call
   `clone.increment_errors("r", "e2")`; assert the earlier `snapshot` is still
   length 1 (snapshot independence), `original.events()` and `clone.events()`
   both equal the two events in order (shared log), mutating a fresh local
   `let mut local = original.events(); local.clear();` does not change the
   collector (`original.events().len() == 2`).
10. `wait_for_error_resolves_for_matching_kind_without_wall_clock`
    (`#[tokio::test(start_paused = true)]`): pin waits for two distinct
    error kinds, each with its own counting waker. Poll both and assert
    `Pending`. Record an unrelated error, assert both wakers fired before
    repolling, then assert both remain `Pending`. Record the first match,
    assert both wakers fired before repolling, and await the first wait
    under a two-second `tokio::time::timeout`. Assert the second remains
    `Pending`, record its match, and await it under the same bound. Poll a
    fresh wait for an already-recorded kind and assert `Ready`. Checking
    both wakers before repolling catches a `notify_one` regression.
    No sleeps or wall-clock polling; bound every test await with
    `tokio::time::timeout` on the paused clock. The helper has no deadline;
    the aggregator keeps its existing two-second reporting deadline.
11. `all_twenty_two_methods_record_one_event_each` — fresh collector; reuse
    the valid `app_orders` declaration (counter, unit `One`, no labels,
    `buckets: None`, via `DeclaredInstrument::from_specs`). Call every trait
    method exactly once through `&dyn MetricsCollector`, in this order, with
    these fixtures:

    1. `record_exchange_duration("route-a", Duration::from_millis(250))`
    2. `increment_errors("route-a", "err-kind")`
    3. `increment_exchanges("route-b")`
    4. `set_queue_depth("aggregator:route-c", 7)`
    5. `record_circuit_breaker_change("route-d", "closed", "open")`
    6. `record_histogram("step_duration_secs", 1.5, &[("route","r1"),
       ("to_uri","direct:orders")])`
    7. `declare_histogram("step_duration_secs", &[0.01, 0.1, 1.0])`
    8. `record_counter("language_eval_failures_total", 2.0,
       &[("class","arithmetic"), ("language","rhai")])`
    9. `increment_retry_attempt("http", "request")`
    10. `increment_circuit_breaker_rejection("route-d")`
    11. `set_route_state("route-a", "Started")`
    12. `clear_route_state("route-a")`
    13. `record_build_info("1.2.3", "abc123")`
    14. `record_uptime(42.5)`
    15. `record_component_operation("http", "request", "success")`
    16. `set_pinned_client_cache_size("http", 3)`
    17. `increment_pinned_client_cache_hit("http")`
    18. `increment_pinned_client_cache_miss("http")`
    19. `set_allocator_memory(AllocatorStat::Resident, 4096)`
    20. `set_master_leadership("lock-a", true)`
    21. `declare_instrument(&declaration)`
    22. `declared_instrument("app_orders")` → assert returns `None`

    Assert `events()` equals exactly this 22-element sequence (order and every
    payload):

    ```rust
    vec![
        MetricEvent::ExchangeDuration { route_id: "route-a".into(), duration: Duration::from_millis(250) },
        MetricEvent::Errors { route_id: "route-a".into(), error_type: "err-kind".into() },
        MetricEvent::Exchanges { route_id: "route-b".into() },
        MetricEvent::QueueDepth { queue: "aggregator:route-c".into(), depth: 7 },
        MetricEvent::CircuitBreakerChange { route_id: "route-d".into(), from: "closed".into(), to: "open".into() },
        MetricEvent::Histogram {
            name: "step_duration_secs".into(),
            value: 1.5,
            labels: vec![("route".into(), "r1".into()), ("to_uri".into(), "direct:orders".into())],
        },
        MetricEvent::DeclareHistogram { name: "step_duration_secs".into(), buckets: vec![0.01, 0.1, 1.0] },
        MetricEvent::Counter {
            name: "language_eval_failures_total".into(),
            value: 2.0,
            labels: vec![("class".into(), "arithmetic".into()), ("language".into(), "rhai".into())],
        },
        MetricEvent::RetryAttempt { scheme: "http".into(), operation: "request".into() },
        MetricEvent::CircuitBreakerRejection { route: "route-d".into() },
        MetricEvent::RouteState { route: "route-a".into(), state: "Started".into() },
        MetricEvent::ClearRouteState { route: "route-a".into() },
        MetricEvent::BuildInfo { version: "1.2.3".into(), git_sha: "abc123".into() },
        MetricEvent::Uptime { seconds: 42.5 },
        MetricEvent::ComponentOperation { component: "http".into(), operation: "request".into(), outcome: "success".into() },
        MetricEvent::PinnedClientCacheSize { component: "http".into(), entries: 3 },
        MetricEvent::PinnedClientCacheHit { component: "http".into() },
        MetricEvent::PinnedClientCacheMiss { component: "http".into() },
        MetricEvent::AllocatorMemory { stat: AllocatorStat::Resident, bytes: 4096 },
        MetricEvent::MasterLeadership { lock: "lock-a".into(), leader: true },
        MetricEvent::DeclareInstrument { declaration: declaration.clone() },
        MetricEvent::DeclaredInstrumentQuery { name: "app_orders".into() },
    ]
    ```

    Also assert `events().len() == 22`; this fixture proves every 5 required
    and 17 default trait methods (including both declaration methods) record
    through the trait. Note `MetricEvent` in downstream crates is
    `#[non_exhaustive]` (construction of known variants and equality remain
    allowed; exhaustive matching would need a wildcard).

Each test: arrange a fresh collector (Default), act via trait methods
(through the trait to prove default methods are overridden), assert the
typed query / `events()` fields exactly.

## Affected crates

- `camel-api`: new `test_support/metrics.rs` (feature-gated) + re-export +
  unit tests. No Cargo.toml change (existing `tokio` dependency supplies
  `Notify`).
- `camel-processor`: cfg(test) edits in `aggregator.rs`,
  `resequencer/mod.rs`, `idempotent_consumer_tests.rs`, `cache_eip.rs`.
  Five local doubles deleted; no forwarding wrapper; no production code, no
  Cargo.toml change.

## Architecture boundaries

Test-support code stays in `camel-api` (lowest layer) so no component
depends upward; this is the established ADR-0055 pattern
(`test_support/conformance.rs`, `fenced_map.rs` precedents). The collector
depends only on `std::sync`, `std::time::Duration`, existing camel-api
metric types (`AllocatorStat`, `DeclaredInstrument`), and the existing
direct `tokio` `sync` dependency (`Notify`). The hexagonal boundary test
(`camel-core --test hexagonal_architecture_boundaries_test`) guards
layering; no new edges are created. No production code path changes.

## Spec canon

`openspec/specs/` has NO requirement naming metrics test doubles or a
test-util surface (checked `metrics-collection-wiring`, `user-telemetry-metrics`,
`component-metrics-emission`, `master-component`: all govern production
emission/wiring semantics). This change is test-only with no observable
behavior requirement (test helper plus migration; the declaration-fixture
correction from `orders` to `app_orders` only aligns a test fixture name with
the `app_` grammar and changes no production behavior), so `skip_specs: true`
with this reason; no delta specs are authored.

## Docs

`README.md`, `CONTEXT-MAP.md`, and `crates/camel-api/CONTEXT.md` do not
list the camel-api `test_support` surface (verified: no `test_support`
mention in camel-api's CONTEXT.md), so no doc pointer is required.
`docs/testing/tracing-capture-guards.md` catalogs tracing-capture helpers
only — out of scope, untouched.

## Follow-ups (out of scope, listed for the park report)

Inventory baseline: 55 recording doubles; this slice migrates 5, leaving 50
outside camel-processor. Migrate crate by crate on next touch, in rough
order of duplication:

- `camel-core` (14): lifecycle adapters 8, shared registry/tracer 2,
  `context_tests` 1, `tests/` 3.
- `camel-api` (6): includes `user_metrics_tests.rs:431` which has real
  `declared_instrument` lookup authority — keep a separate lookup store or
  layer on the canonical collector rather than weakening that assertion.
- `camel-cli`/`camel-config`/`camel-dsl` (4).
- `camel-component-api` (4).
- `camel-test` (3).
- remaining components/services (19).

Each migration must reuse this collector's typed queries; special-purpose
doubles (counting-only, panic-injection, delegate probes) may keep thin
wrappers composing the canonical collector. The 4 non-recording test no-ops
plus 1 panic stub and the 7 production/example impls stay as-is.
