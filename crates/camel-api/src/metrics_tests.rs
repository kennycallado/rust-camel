// Extracted from metrics.rs to keep the module under 1k lines.
// Wired via `#[cfg(test)] #[path = "metrics_tests.rs"] mod tests;` at the
// bottom of metrics.rs (same pattern as run_tests.rs in camel-cli).
// Replaces a stale unwired duplicate of two scaffold tests that used to
// live in this file.

use super::*;
use std::sync::{Arc, Mutex};

use crate::config_instruments::{
    ConfigInstrumentKind, ConfigInstrumentSpec, ConfigLabelSpec, DeclaredInstrument, MetricUnit,
};

/// Test double that records observations for later inspection.
struct RecordingMetrics {
    durations: Mutex<Vec<(String, Duration)>>,
    errors: Mutex<Vec<(String, String)>>,
    exchanges: Mutex<Vec<String>>,
    retries: Mutex<Vec<(String, String)>>,
    rejections: Mutex<Vec<String>>,
    pinned: Mutex<Vec<(&'static str, String, u64)>>,
    allocator: Mutex<Vec<(AllocatorStat, u64)>>,
    leadership: Mutex<Vec<(String, bool)>>,
    declared: Mutex<Vec<(String, Vec<f64>)>>,
}

impl RecordingMetrics {
    fn new() -> Self {
        Self {
            durations: Mutex::new(Vec::new()),
            errors: Mutex::new(Vec::new()),
            exchanges: Mutex::new(Vec::new()),
            retries: Mutex::new(Vec::new()),
            rejections: Mutex::new(Vec::new()),
            pinned: Mutex::new(Vec::new()),
            allocator: Mutex::new(Vec::new()),
            leadership: Mutex::new(Vec::new()),
            declared: Mutex::new(Vec::new()),
        }
    }
}

impl MetricsCollector for RecordingMetrics {
    fn record_exchange_duration(&self, route_id: &str, duration: Duration) {
        self.durations
            .lock()
            .expect("durations lock")
            .push((route_id.to_string(), duration));
    }

    fn increment_errors(&self, route_id: &str, error_type: &str) {
        self.errors
            .lock()
            .expect("errors lock")
            .push((route_id.to_string(), error_type.to_string()));
    }

    fn increment_exchanges(&self, route_id: &str) {
        self.exchanges
            .lock()
            .expect("exchanges lock")
            .push(route_id.to_string());
    }

    fn set_queue_depth(&self, _queue: &str, _depth: usize) {}

    fn record_circuit_breaker_change(&self, _route_id: &str, _from: &str, _to: &str) {}

    fn increment_retry_attempt(&self, scheme: &str, operation: &str) {
        self.retries
            .lock()
            .expect("retries lock")
            .push((scheme.to_string(), operation.to_string()));
    }

    fn increment_circuit_breaker_rejection(&self, route: &str) {
        self.rejections
            .lock()
            .expect("rejections lock")
            .push(route.to_string());
    }

    fn set_pinned_client_cache_size(&self, component: &str, entries: u64) {
        self.pinned.lock().expect("pinned lock").push((
            "set_pinned_client_cache_size",
            component.to_string(),
            entries,
        ));
    }

    fn increment_pinned_client_cache_hit(&self, component: &str) {
        self.pinned.lock().expect("pinned lock").push((
            "increment_pinned_client_cache_hit",
            component.to_string(),
            1,
        ));
    }

    fn increment_pinned_client_cache_miss(&self, component: &str) {
        self.pinned.lock().expect("pinned lock").push((
            "increment_pinned_client_cache_miss",
            component.to_string(),
            1,
        ));
    }

    fn set_allocator_memory(&self, stat: AllocatorStat, bytes: u64) {
        self.allocator
            .lock()
            .expect("allocator lock")
            .push((stat, bytes));
    }

    fn set_master_leadership(&self, lock: &str, leader: bool) {
        self.leadership
            .lock()
            .expect("leadership lock")
            .push((lock.to_string(), leader));
    }

    fn declare_histogram(&self, name: &str, buckets: &[f64]) {
        self.declared
            .lock()
            .expect("declared lock")
            .push((name.to_string(), buckets.to_vec()));
    }
}

/// Test double that tags every trait-method call by name, for
/// delegation-parity assertions over the full `MetricsCollector` surface.
struct SurfaceProbe {
    calls: Mutex<Vec<&'static str>>,
}

impl SurfaceProbe {
    fn new() -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
        }
    }

    fn tag(&self, name: &'static str) {
        self.calls.lock().expect("calls lock").push(name);
    }
}

impl MetricsCollector for SurfaceProbe {
    fn record_exchange_duration(&self, _route_id: &str, _duration: Duration) {
        self.tag("record_exchange_duration");
    }
    fn increment_errors(&self, _route_id: &str, _error_type: &str) {
        self.tag("increment_errors");
    }
    fn increment_exchanges(&self, _route_id: &str) {
        self.tag("increment_exchanges");
    }
    fn set_queue_depth(&self, _queue: &str, _depth: usize) {
        self.tag("set_queue_depth");
    }
    fn record_circuit_breaker_change(&self, _route_id: &str, _from: &str, _to: &str) {
        self.tag("record_circuit_breaker_change");
    }
    fn record_histogram(&self, _name: &str, _value: f64, _labels: &[(&str, &str)]) {
        self.tag("record_histogram");
    }
    fn record_counter(&self, _name: &str, _value: f64, _labels: &[(&str, &str)]) {
        self.tag("record_counter");
    }
    fn increment_retry_attempt(&self, _scheme: &str, _operation: &str) {
        self.tag("increment_retry_attempt");
    }
    fn increment_circuit_breaker_rejection(&self, _route: &str) {
        self.tag("increment_circuit_breaker_rejection");
    }
    fn set_route_state(&self, _route: &str, _state: &str) {
        self.tag("set_route_state");
    }

    fn clear_route_state(&self, _route: &str) {
        self.tag("clear_route_state");
    }
    fn record_build_info(&self, _version: &str, _git_sha: &str) {
        self.tag("record_build_info");
    }
    fn record_uptime(&self, _seconds: f64) {
        self.tag("record_uptime");
    }
    fn record_component_operation(&self, _component: &str, _operation: &str, _outcome: &str) {
        self.tag("record_component_operation");
    }

    fn set_master_leadership(&self, _lock: &str, _leader: bool) {
        self.tag("set_master_leadership");
    }
}

#[test]
fn test_noop_metrics_implements_trait() {
    let metrics = NoOpMetrics;
    let metrics_arc: Arc<dyn MetricsCollector> = Arc::new(metrics);

    // All methods should execute without panicking
    metrics_arc.record_exchange_duration("test-route", Duration::from_millis(100));
    metrics_arc.increment_errors("test-route", "test-error");
    metrics_arc.increment_exchanges("test-route");
    metrics_arc.set_queue_depth("test-route", 5);
    metrics_arc.record_circuit_breaker_change("test-route", "closed", "open");
}

#[test]
fn test_custom_metrics_collector() {
    struct TestMetrics {
        exchange_count: std::sync::atomic::AtomicU64,
    }

    impl MetricsCollector for TestMetrics {
        fn record_exchange_duration(&self, route_id: &str, duration: Duration) {
            // In a real implementation, this would record the duration
            println!("Route {} took {}ms", route_id, duration.as_millis());
        }

        fn increment_errors(&self, route_id: &str, error_type: &str) {
            // In a real implementation, this would increment an error counter
            println!("Route {} had error: {}", route_id, error_type);
        }

        fn increment_exchanges(&self, route_id: &str) {
            // In a real implementation, this would increment an exchange counter
            self.exchange_count
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            println!("Route {} processed exchange", route_id);
        }

        fn set_queue_depth(&self, queue: &str, depth: usize) {
            // In a real implementation, this would update a gauge
            println!("Queue {queue} depth: {depth}");
        }

        fn record_circuit_breaker_change(&self, route_id: &str, from: &str, to: &str) {
            // In a real implementation, this would record the state change
            println!("Route {} circuit breaker: {} -> {}", route_id, from, to);
        }
    }

    let test_metrics = TestMetrics {
        exchange_count: std::sync::atomic::AtomicU64::new(0),
    };
    let metrics_arc: Arc<dyn MetricsCollector> = Arc::new(test_metrics);

    // Test that all methods work
    metrics_arc.record_exchange_duration("test-route", Duration::from_millis(100));
    metrics_arc.increment_errors("test-route", "test-error");
    metrics_arc.increment_exchanges("test-route");
    metrics_arc.set_queue_depth("test-route", 5);
    metrics_arc.record_circuit_breaker_change("test-route", "closed", "open");

    // Note: We can't easily test the counter value without additional accessors
    // This is just to verify the trait implementation works
}

#[test]
fn handle_delegates_to_stored_collector() {
    let collector = Arc::new(RecordingMetrics::new());
    let handle = MetricsHandle::new();
    handle.register(collector.clone());

    handle.record_exchange_duration("r", Duration::from_millis(1));

    let recorded = collector.durations.lock().expect("durations lock").clone();
    assert_eq!(recorded, vec![("r".to_string(), Duration::from_millis(1))]);
}

#[test]
fn second_registration_composes_both_observe() {
    let a = Arc::new(RecordingMetrics::new());
    let b = Arc::new(RecordingMetrics::new());
    let handle = MetricsHandle::new();
    handle.register(a.clone());
    handle.register(b.clone());

    handle.increment_errors("r", "x");

    let a_errors = a.errors.lock().expect("errors lock").clone();
    let b_errors = b.errors.lock().expect("errors lock").clone();
    assert_eq!(a_errors, vec![("r".to_string(), "x".to_string())]);
    assert_eq!(b_errors, vec![("r".to_string(), "x".to_string())]);
}

#[test]
fn register_same_arc_is_idempotent() {
    let a = Arc::new(RecordingMetrics::new());
    let handle = MetricsHandle::new();
    handle.register(a.clone());
    handle.register(a.clone());

    handle.increment_exchanges("r");

    let recorded = a.exchanges.lock().expect("exchanges lock").clone();
    assert_eq!(recorded, vec!["r".to_string()]);
}

#[test]
fn handle_defaults_to_noop() {
    let handle = MetricsHandle::new();
    handle.record_exchange_duration("r", Duration::from_millis(1));
    handle.increment_errors("r", "x");
    handle.increment_exchanges("r");
    handle.set_queue_depth("r", 5);
    handle.record_circuit_breaker_change("r", "closed", "open");
    handle.record_histogram("h", 1.0, &[("k", "v")]);
    handle.record_counter("c", 1.0, &[("k", "v")]);
}

#[test]
fn composite_delegates_retry_and_rejection() {
    let a = Arc::new(RecordingMetrics::new());
    let b = Arc::new(RecordingMetrics::new());
    let composite = CompositeMetricsCollector::new(vec![
        Arc::clone(&a) as Arc<dyn MetricsCollector>,
        Arc::clone(&b) as Arc<dyn MetricsCollector>,
    ]);

    composite.increment_retry_attempt("kafka", "connect");
    composite.increment_circuit_breaker_rejection("r1");

    for member in [&a, &b] {
        assert_eq!(
            member.retries.lock().expect("retries lock").clone(),
            vec![("kafka".to_string(), "connect".to_string())]
        );
        assert_eq!(
            member.rejections.lock().expect("rejections lock").clone(),
            vec!["r1".to_string()]
        );
    }
}

#[test]
fn noop_defaults_compile_and_do_nothing() {
    let collector: Arc<dyn MetricsCollector> = Arc::new(NoOpMetrics);
    // Both new methods must exist as no-op defaults: compile + no panic.
    collector.increment_retry_attempt("kafka", "connect");
    collector.increment_circuit_breaker_rejection("r1");
}

/// Delegation parity: the composite fans the full `MetricsCollector`
/// surface out to every member.
#[test]
fn composite_delegates_full_trait_surface() {
    let a = Arc::new(SurfaceProbe::new());
    let b = Arc::new(SurfaceProbe::new());
    let composite = CompositeMetricsCollector::new(vec![
        Arc::clone(&a) as Arc<dyn MetricsCollector>,
        Arc::clone(&b) as Arc<dyn MetricsCollector>,
    ]);

    composite.record_exchange_duration("r", Duration::from_millis(1));
    composite.increment_errors("r", "x");
    composite.increment_exchanges("r");
    composite.set_queue_depth("r", 1);
    composite.record_circuit_breaker_change("r", "closed", "open");
    composite.record_histogram("h", 1.0, &[("k", "v")]);
    composite.record_counter("c", 1.0, &[("k", "v")]);
    composite.increment_retry_attempt("kafka", "connect");
    composite.increment_circuit_breaker_rejection("r1");
    composite.set_route_state("r", "Started");
    composite.clear_route_state("r");
    composite.record_build_info("1.2.3", "abc1234");
    composite.record_uptime(0.5);
    composite.record_component_operation("redis", "command", "success");
    composite.set_master_leadership("lock-a", true);

    let expected = vec![
        "record_exchange_duration",
        "increment_errors",
        "increment_exchanges",
        "set_queue_depth",
        "record_circuit_breaker_change",
        "record_histogram",
        "record_counter",
        "increment_retry_attempt",
        "increment_circuit_breaker_rejection",
        "set_route_state",
        "clear_route_state",
        "record_build_info",
        "record_uptime",
        "record_component_operation",
        "set_master_leadership",
    ];
    for member in [&a, &b] {
        let calls = member.calls.lock().expect("calls lock").clone();
        assert_eq!(calls, expected, "member missed part of the trait surface");
    }
}

/// Expected pinned-cache triple captures for one call of each method
/// with component `"camel-https"` and entries `3` (counters record 1).
fn pinned_trio_expected() -> Vec<(&'static str, String, u64)> {
    vec![
        ("set_pinned_client_cache_size", "camel-https".to_string(), 3),
        (
            "increment_pinned_client_cache_hit",
            "camel-https".to_string(),
            1,
        ),
        (
            "increment_pinned_client_cache_miss",
            "camel-https".to_string(),
            1,
        ),
    ]
}

#[test]
fn handle_forwards_pinned_cache_trio() {
    let collector = Arc::new(RecordingMetrics::new());
    let handle = MetricsHandle::new();
    handle.register(collector.clone());

    handle.set_pinned_client_cache_size("camel-https", 3);
    handle.increment_pinned_client_cache_hit("camel-https");
    handle.increment_pinned_client_cache_miss("camel-https");

    let captured = collector.pinned.lock().expect("pinned lock").clone();
    assert_eq!(captured, pinned_trio_expected());

    // An unwired handle delegates to the seeded NoOp: neither panics
    // nor records into any collector double. Emissions made before
    // registration are dropped, not buffered and replayed.
    let bystander = Arc::new(RecordingMetrics::new());
    let unwired = MetricsHandle::new();
    unwired.set_pinned_client_cache_size("camel-https", 3);
    unwired.increment_pinned_client_cache_hit("camel-https");
    unwired.increment_pinned_client_cache_miss("camel-https");
    unwired.register(bystander.clone());
    assert!(bystander.pinned.lock().expect("pinned lock").is_empty());
}

#[test]
fn composite_forwards_pinned_cache_trio_to_all_collectors() {
    let a = Arc::new(RecordingMetrics::new());
    let b = Arc::new(RecordingMetrics::new());
    let composite = CompositeMetricsCollector::new(vec![
        Arc::clone(&a) as Arc<dyn MetricsCollector>,
        Arc::clone(&b) as Arc<dyn MetricsCollector>,
    ]);

    composite.set_pinned_client_cache_size("camel-https", 3);
    composite.increment_pinned_client_cache_hit("camel-https");
    composite.increment_pinned_client_cache_miss("camel-https");

    for member in [&a, &b] {
        let captured = member.pinned.lock().expect("pinned lock").clone();
        assert_eq!(
            captured,
            pinned_trio_expected(),
            "member missed part of the pinned-cache trio"
        );
    }
}

/// The `as_str()` image of `AllocatorStat` is the closed label-value set
/// (spec: `allocated | resident | active | mapped`).
#[test]
fn allocator_stat_as_str_image_is_closed_set() {
    let image: std::collections::BTreeSet<&'static str> = [
        AllocatorStat::Allocated,
        AllocatorStat::Resident,
        AllocatorStat::Active,
        AllocatorStat::Mapped,
    ]
    .iter()
    .map(|stat| stat.as_str())
    .collect();
    let expected: std::collections::BTreeSet<&'static str> =
        ["active", "allocated", "mapped", "resident"]
            .into_iter()
            .collect();
    assert_eq!(image, expected);
}

/// `set_allocator_memory` forwards through a wired `MetricsHandle` and a
/// `CompositeMetricsCollector` (exactly one capture each); an unwired
/// handle neither panics nor records into a later-registered double.
#[test]
fn handle_and_composite_forward_set_allocator_memory() {
    let expected = vec![(AllocatorStat::Resident, 4096)];

    let handle_collector = Arc::new(RecordingMetrics::new());
    let handle = MetricsHandle::new();
    handle.register(handle_collector.clone());
    handle.set_allocator_memory(AllocatorStat::Resident, 4096);
    assert_eq!(
        handle_collector
            .allocator
            .lock()
            .expect("allocator lock")
            .clone(),
        expected,
        "wired handle must forward exactly one allocator emission"
    );

    let composite_collector = Arc::new(RecordingMetrics::new());
    let composite = CompositeMetricsCollector::new(vec![
        composite_collector.clone() as Arc<dyn MetricsCollector>
    ]);
    composite.set_allocator_memory(AllocatorStat::Resident, 4096);
    assert_eq!(
        composite_collector
            .allocator
            .lock()
            .expect("allocator lock")
            .clone(),
        expected,
        "composite must forward exactly one allocator emission"
    );

    let bystander = Arc::new(RecordingMetrics::new());
    let unwired = MetricsHandle::new();
    unwired.set_allocator_memory(AllocatorStat::Resident, 4096);
    unwired.register(bystander.clone());
    assert!(
        bystander
            .allocator
            .lock()
            .expect("allocator lock")
            .is_empty(),
        "unwired-handle emissions are dropped, not replayed"
    );
}

/// `set_master_leadership` forwards through a wired `MetricsHandle` and
/// a `CompositeMetricsCollector` (exactly one capture each); an
/// unwired handle neither panics nor records into a later-registered
/// double.
#[test]
fn handle_and_composite_forward_set_master_leadership() {
    let expected = vec![("lock-a".to_string(), true), ("lock-a".to_string(), false)];

    let handle_collector = Arc::new(RecordingMetrics::new());
    let handle = MetricsHandle::new();
    handle.register(handle_collector.clone());
    handle.set_master_leadership("lock-a", true);
    handle.set_master_leadership("lock-a", false);
    assert_eq!(
        handle_collector
            .leadership
            .lock()
            .expect("leadership lock")
            .clone(),
        expected,
        "wired handle must forward every leadership edge"
    );

    let composite_collector = Arc::new(RecordingMetrics::new());
    let composite = CompositeMetricsCollector::new(vec![
        composite_collector.clone() as Arc<dyn MetricsCollector>
    ]);
    composite.set_master_leadership("lock-a", true);
    composite.set_master_leadership("lock-a", false);
    assert_eq!(
        composite_collector
            .leadership
            .lock()
            .expect("leadership lock")
            .clone(),
        expected,
        "composite must forward every leadership edge"
    );

    let bystander = Arc::new(RecordingMetrics::new());
    let unwired = MetricsHandle::new();
    unwired.set_master_leadership("lock-a", true);
    unwired.register(bystander.clone());
    assert!(
        bystander
            .leadership
            .lock()
            .expect("leadership lock")
            .is_empty(),
        "unwired-handle emissions are dropped, not replayed"
    );
}

/// Test double that records context instrument declarations.
struct DeclaredRecorder {
    declarations: Mutex<Vec<DeclaredInstrument>>,
}

impl DeclaredRecorder {
    fn new() -> Self {
        Self {
            declarations: Mutex::new(Vec::new()),
        }
    }

    fn recorded(&self) -> Vec<DeclaredInstrument> {
        self.declarations.lock().expect("declarations lock").clone()
    }
}

impl MetricsCollector for DeclaredRecorder {
    fn record_exchange_duration(&self, _route_id: &str, _duration: Duration) {}
    fn increment_errors(&self, _route_id: &str, _error_type: &str) {}
    fn increment_exchanges(&self, _route_id: &str) {}
    fn set_queue_depth(&self, _queue: &str, _depth: usize) {}
    fn record_circuit_breaker_change(&self, _route_id: &str, _from: &str, _to: &str) {}

    fn declare_instrument(&self, declaration: &DeclaredInstrument) {
        self.declarations
            .lock()
            .expect("declarations lock")
            .push(declaration.clone());
    }
}

/// A valid `app_orders` counter declaration with one `channel` label.
fn counter_declaration(channel_values: &[&str]) -> DeclaredInstrument {
    let spec = ConfigInstrumentSpec {
        name: "app_orders".to_string(),
        kind: ConfigInstrumentKind::Counter,
        unit: MetricUnit::One,
        labels: vec![ConfigLabelSpec {
            name: "channel".to_string(),
            values: channel_values
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
        }],
        buckets: None,
    };
    DeclaredInstrument::from_specs(vec![spec])
        .expect("valid declaration")
        .remove(0)
}

#[test]
fn handle_stores_and_answers_a_declaration() {
    let handle = MetricsHandle::new();
    let recorder = Arc::new(DeclaredRecorder::new());
    handle.register(recorder.clone());
    let declaration = counter_declaration(&["web", "mobile"]);

    handle.declare_instrument(&declaration);

    assert_eq!(
        handle.declared_instrument("app_orders"),
        Some(declaration.clone()),
        "the handle must answer the declaration it stores"
    );
    assert_eq!(
        recorder.recorded(),
        vec![declaration],
        "a wired handle must forward the declaration through the stored collector exactly once"
    );
}

#[test]
fn handle_answers_a_declaration_with_no_collector_registered() {
    let handle = MetricsHandle::new();
    let declaration = counter_declaration(&["web"]);

    handle.declare_instrument(&declaration);

    assert_eq!(
        handle.declared_instrument("app_orders"),
        Some(declaration),
        "a context without a backend still resolves every declaration"
    );
}

#[test]
fn handle_replays_declarations_to_a_late_collector() {
    let handle = MetricsHandle::new();
    let declaration = counter_declaration(&["web"]);
    handle.declare_instrument(&declaration);

    let recorder = Arc::new(DeclaredRecorder::new());
    handle.register(recorder.clone());

    assert_eq!(
        recorder.recorded(),
        vec![declaration],
        "a late collector must receive exactly one copy of the declaration"
    );
}

#[test]
fn handle_keeps_first_declaration_on_conflict() {
    let handle = MetricsHandle::new();
    let recorder = Arc::new(DeclaredRecorder::new());
    handle.register(recorder.clone());
    let first = counter_declaration(&["web"]);
    let second = counter_declaration(&["mobile"]);

    handle.declare_instrument(&first);
    handle.declare_instrument(&second);
    handle.declare_instrument(&first);

    assert_eq!(
        handle.declared_instrument("app_orders"),
        Some(first.clone()),
        "the first declaration wins"
    );
    assert_eq!(
        recorder.recorded(),
        vec![first],
        "only the first declaration is forwarded; repeats are never replayed"
    );
}

#[test]
fn composite_forwards_instrument_declarations() {
    let a = Arc::new(DeclaredRecorder::new());
    let b = Arc::new(DeclaredRecorder::new());
    let composite = CompositeMetricsCollector::new(vec![
        Arc::clone(&a) as Arc<dyn MetricsCollector>,
        Arc::clone(&b) as Arc<dyn MetricsCollector>,
    ]);
    let declaration = counter_declaration(&["web"]);

    composite.declare_instrument(&declaration);

    for member in [&a, &b] {
        assert_eq!(
            member.recorded(),
            vec![declaration.clone()],
            "every composite member must see the declaration"
        );
    }
    assert_eq!(
        composite.declared_instrument("app_orders"),
        None,
        "the composite forwards declarations but does not answer lookups"
    );
}

#[test]
fn metrics_handle_forwards_histogram_declarations() {
    let a = Arc::new(RecordingMetrics::new());
    let b = Arc::new(RecordingMetrics::new());
    let handle = MetricsHandle::new();
    handle.register(a.clone());
    handle.register(b.clone());

    handle.declare_histogram("order_value_usd", &[1.0, 10.0]);

    for member in [&a, &b] {
        let declared = member.declared.lock().expect("declared lock").clone();
        assert_eq!(
            declared,
            vec![("order_value_usd".to_string(), vec![1.0, 10.0])],
            "every registered collector must see exactly one declaration"
        );
    }
}
