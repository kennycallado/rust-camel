//! Canonical recording [`MetricsCollector`] test double.
//!
//! Test-only: this module compiles under `any(test, feature = "test-support")`
//! and is never part of a production build. It lives in the lowest contract
//! crate so every downstream dev build shares one recording double without
//! closing a publish-order cycle (ADR-0055).
//!
//! Every `MetricsCollector` call appends exactly one typed [`MetricEvent`] in
//! call order. Typed query helpers project that single log without sorting,
//! deduplicating, or reordering labels.

use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use crate::config_instruments::DeclaredInstrument;
use crate::metrics::AllocatorStat;
use crate::metrics::MetricsCollector;

/// One recorded [`MetricsCollector`] call, in call order.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum MetricEvent {
    /// `record_exchange_duration`.
    ExchangeDuration {
        /// Route identifier label.
        route_id: String,
        /// Observed exchange processing duration.
        duration: Duration,
    },
    /// `increment_errors`.
    Errors {
        /// Route identifier label.
        route_id: String,
        /// Error kind label.
        error_type: String,
    },
    /// `increment_exchanges`.
    Exchanges {
        /// Route identifier label.
        route_id: String,
    },
    /// `set_queue_depth`.
    QueueDepth {
        /// Queue label.
        queue: String,
        /// Observed queue depth.
        depth: usize,
    },
    /// `record_circuit_breaker_change`.
    CircuitBreakerChange {
        /// Route identifier label.
        route_id: String,
        /// Previous circuit-breaker state.
        from: String,
        /// New circuit-breaker state.
        to: String,
    },
    /// `record_histogram`.
    Histogram {
        /// Histogram name.
        name: String,
        /// Observed value.
        value: f64,
        /// Labels in input order.
        labels: Vec<(String, String)>,
    },
    /// `declare_histogram`.
    DeclareHistogram {
        /// Histogram name.
        name: String,
        /// Declared bucket boundaries.
        buckets: Vec<f64>,
    },
    /// `record_counter`.
    Counter {
        /// Counter name.
        name: String,
        /// Recorded value.
        value: f64,
        /// Labels in input order.
        labels: Vec<(String, String)>,
    },
    /// `increment_retry_attempt`.
    RetryAttempt {
        /// Retry scheme label.
        scheme: String,
        /// Retry operation label.
        operation: String,
    },
    /// `increment_circuit_breaker_rejection`.
    CircuitBreakerRejection {
        /// Route identifier label.
        route: String,
    },
    /// `set_route_state`.
    RouteState {
        /// Route identifier label.
        route: String,
        /// Route lifecycle state label.
        state: String,
    },
    /// `clear_route_state`.
    ClearRouteState {
        /// Route identifier label.
        route: String,
    },
    /// `record_build_info`.
    BuildInfo {
        /// Build version.
        version: String,
        /// Build git SHA.
        git_sha: String,
    },
    /// `record_uptime`.
    Uptime {
        /// Process uptime in seconds.
        seconds: f64,
    },
    /// `record_component_operation`.
    ComponentOperation {
        /// Component label.
        component: String,
        /// Operation label.
        operation: String,
        /// Outcome label.
        outcome: String,
    },
    /// `set_pinned_client_cache_size`.
    PinnedClientCacheSize {
        /// Component label.
        component: String,
        /// Current cache entry count.
        entries: u64,
    },
    /// `increment_pinned_client_cache_hit`.
    PinnedClientCacheHit {
        /// Component label.
        component: String,
    },
    /// `increment_pinned_client_cache_miss`.
    PinnedClientCacheMiss {
        /// Component label.
        component: String,
    },
    /// `set_allocator_memory`.
    AllocatorMemory {
        /// Allocator statistic label.
        stat: AllocatorStat,
        /// Observed byte count.
        bytes: u64,
    },
    /// `set_master_leadership`.
    MasterLeadership {
        /// Master lock name.
        lock: String,
        /// Whether leadership is held.
        leader: bool,
    },
    /// `declare_instrument`.
    DeclareInstrument {
        /// The declared instrument.
        declaration: DeclaredInstrument,
    },
    /// `declared_instrument`.
    DeclaredInstrumentQuery {
        /// Queried instrument name.
        name: String,
    },
}

/// Ordered `record_counter` projection: `(name, value, labels)`.
pub type CounterRecording = Vec<(String, f64, Vec<(String, String)>)>;

/// The canonical recording [`MetricsCollector`] test double (ADR-0055).
#[derive(Clone)]
pub struct RecordingMetricsCollector {
    events: Arc<Mutex<Vec<MetricEvent>>>,
    errors_notify: Arc<tokio::sync::Notify>,
}

impl RecordingMetricsCollector {
    /// Creates an empty collector.
    pub fn new() -> Self {
        Self {
            events: Arc::new(Mutex::new(Vec::new())),
            errors_notify: Arc::new(tokio::sync::Notify::new()),
        }
    }

    /// Full event log snapshot, in call order.
    pub fn events(&self) -> Vec<MetricEvent> {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// `increment_errors` calls as `(route_id, error_type)`, in call order.
    pub fn errors(&self) -> Vec<(String, String)> {
        self.events()
            .into_iter()
            .filter_map(|event| match event {
                MetricEvent::Errors {
                    route_id,
                    error_type,
                } => Some((route_id, error_type)),
                _ => None,
            })
            .collect()
    }

    /// `set_queue_depth` calls as `(queue, depth)`, in call order.
    pub fn queue_depths(&self) -> Vec<(String, usize)> {
        self.events()
            .into_iter()
            .filter_map(|event| match event {
                MetricEvent::QueueDepth { queue, depth } => Some((queue, depth)),
                _ => None,
            })
            .collect()
    }

    /// `record_counter` calls as `(name, value, labels)`, in call order.
    pub fn counters(&self) -> CounterRecording {
        self.events()
            .into_iter()
            .filter_map(|event| match event {
                MetricEvent::Counter {
                    name,
                    value,
                    labels,
                } => Some((name, value, labels)),
                _ => None,
            })
            .collect()
    }

    /// Event-driven wait until any `increment_errors` call records
    /// `error_type`, with no wall-clock polling.
    pub async fn wait_for_error(&self, error_type: &str) {
        loop {
            let notified = self.errors_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.errors().iter().any(|(_, kind)| kind == error_type) {
                return;
            }
            notified.await;
        }
    }

    /// Appends one event in call order under the log mutex.
    fn push_event(&self, event: MetricEvent) {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(event);
    }
}

impl Default for RecordingMetricsCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl MetricsCollector for RecordingMetricsCollector {
    fn record_exchange_duration(&self, route_id: &str, duration: Duration) {
        self.push_event(MetricEvent::ExchangeDuration {
            route_id: route_id.to_string(),
            duration,
        });
    }

    fn increment_errors(&self, route_id: &str, error_type: &str) {
        self.push_event(MetricEvent::Errors {
            route_id: route_id.to_string(),
            error_type: error_type.to_string(),
        });
        self.errors_notify.notify_waiters();
    }

    fn increment_exchanges(&self, route_id: &str) {
        self.push_event(MetricEvent::Exchanges {
            route_id: route_id.to_string(),
        });
    }

    fn set_queue_depth(&self, queue: &str, depth: usize) {
        self.push_event(MetricEvent::QueueDepth {
            queue: queue.to_string(),
            depth,
        });
    }

    fn record_circuit_breaker_change(&self, route_id: &str, from: &str, to: &str) {
        self.push_event(MetricEvent::CircuitBreakerChange {
            route_id: route_id.to_string(),
            from: from.to_string(),
            to: to.to_string(),
        });
    }

    fn record_histogram(&self, name: &str, value: f64, labels: &[(&str, &str)]) {
        self.push_event(MetricEvent::Histogram {
            name: name.to_string(),
            value,
            labels: labels
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect(),
        });
    }

    fn declare_histogram(&self, name: &str, buckets: &[f64]) {
        self.push_event(MetricEvent::DeclareHistogram {
            name: name.to_string(),
            buckets: buckets.to_vec(),
        });
    }

    fn record_counter(&self, name: &str, value: f64, labels: &[(&str, &str)]) {
        self.push_event(MetricEvent::Counter {
            name: name.to_string(),
            value,
            labels: labels
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect(),
        });
    }

    fn increment_retry_attempt(&self, scheme: &str, operation: &str) {
        self.push_event(MetricEvent::RetryAttempt {
            scheme: scheme.to_string(),
            operation: operation.to_string(),
        });
    }

    fn increment_circuit_breaker_rejection(&self, route: &str) {
        self.push_event(MetricEvent::CircuitBreakerRejection {
            route: route.to_string(),
        });
    }

    fn set_route_state(&self, route: &str, state: &str) {
        self.push_event(MetricEvent::RouteState {
            route: route.to_string(),
            state: state.to_string(),
        });
    }

    fn clear_route_state(&self, route: &str) {
        self.push_event(MetricEvent::ClearRouteState {
            route: route.to_string(),
        });
    }

    fn record_build_info(&self, version: &str, git_sha: &str) {
        self.push_event(MetricEvent::BuildInfo {
            version: version.to_string(),
            git_sha: git_sha.to_string(),
        });
    }

    fn record_uptime(&self, seconds: f64) {
        self.push_event(MetricEvent::Uptime { seconds });
    }

    fn record_component_operation(&self, component: &str, operation: &str, outcome: &str) {
        self.push_event(MetricEvent::ComponentOperation {
            component: component.to_string(),
            operation: operation.to_string(),
            outcome: outcome.to_string(),
        });
    }

    fn set_pinned_client_cache_size(&self, component: &str, entries: u64) {
        self.push_event(MetricEvent::PinnedClientCacheSize {
            component: component.to_string(),
            entries,
        });
    }

    fn increment_pinned_client_cache_hit(&self, component: &str) {
        self.push_event(MetricEvent::PinnedClientCacheHit {
            component: component.to_string(),
        });
    }

    fn increment_pinned_client_cache_miss(&self, component: &str) {
        self.push_event(MetricEvent::PinnedClientCacheMiss {
            component: component.to_string(),
        });
    }

    fn set_allocator_memory(&self, stat: AllocatorStat, bytes: u64) {
        self.push_event(MetricEvent::AllocatorMemory { stat, bytes });
    }

    fn set_master_leadership(&self, lock: &str, leader: bool) {
        self.push_event(MetricEvent::MasterLeadership {
            lock: lock.to_string(),
            leader,
        });
    }

    fn declare_instrument(&self, declaration: &DeclaredInstrument) {
        self.push_event(MetricEvent::DeclareInstrument {
            declaration: declaration.clone(),
        });
    }

    fn declared_instrument(&self, name: &str) -> Option<DeclaredInstrument> {
        self.push_event(MetricEvent::DeclaredInstrumentQuery {
            name: name.to_string(),
        });
        None
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    use std::task::Context;
    use std::task::Poll;
    use std::task::Wake;
    use std::task::Waker;
    use std::time::Duration;

    use crate::config_instruments::ConfigInstrumentKind;
    use crate::config_instruments::ConfigInstrumentSpec;
    use crate::config_instruments::DeclaredInstrument;
    use crate::config_instruments::MetricUnit;
    use crate::metrics::AllocatorStat;
    use crate::metrics::MetricsCollector;

    use super::MetricEvent;
    use super::RecordingMetricsCollector;

    #[test]
    fn errors_record_route_and_type_in_order() {
        let collector = RecordingMetricsCollector::default();

        collector.increment_errors("route-a", "err-1");
        collector.increment_errors("route-b", "err-2");
        collector.increment_errors("route-a", "err-1");

        assert_eq!(
            collector.errors(),
            vec![
                ("route-a".to_string(), "err-1".to_string()),
                ("route-b".to_string(), "err-2".to_string()),
                ("route-a".to_string(), "err-1".to_string()),
            ]
        );
        assert_eq!(
            collector.events(),
            vec![
                MetricEvent::Errors {
                    route_id: "route-a".into(),
                    error_type: "err-1".into(),
                },
                MetricEvent::Errors {
                    route_id: "route-b".into(),
                    error_type: "err-2".into(),
                },
                MetricEvent::Errors {
                    route_id: "route-a".into(),
                    error_type: "err-1".into(),
                },
            ]
        );
    }

    #[test]
    fn queue_depths_record_label_and_depth_in_order() {
        let collector = RecordingMetricsCollector::default();

        collector.set_queue_depth("aggregator:r", 2);
        collector.set_queue_depth("seda:q", 0);
        collector.set_queue_depth("aggregator:r", 2);

        assert_eq!(
            collector.queue_depths(),
            vec![
                ("aggregator:r".to_string(), 2),
                ("seda:q".to_string(), 0),
                ("aggregator:r".to_string(), 2),
            ]
        );
        assert_eq!(
            collector.events(),
            vec![
                MetricEvent::QueueDepth {
                    queue: "aggregator:r".into(),
                    depth: 2,
                },
                MetricEvent::QueueDepth {
                    queue: "seda:q".into(),
                    depth: 0,
                },
                MetricEvent::QueueDepth {
                    queue: "aggregator:r".into(),
                    depth: 2,
                },
            ]
        );
    }

    #[test]
    fn counters_record_name_value_and_labels() {
        let collector = RecordingMetricsCollector::default();
        let labels = [("z", "2"), ("a", "1"), ("z", "2")];

        collector.record_counter("hits", 1.5, &labels);
        collector.record_counter("hits", 1.5, &labels);
        collector.record_counter("bare", 0.0, &[]);

        assert_eq!(
            collector.counters(),
            vec![
                (
                    "hits".to_string(),
                    1.5,
                    vec![
                        ("z".to_string(), "2".to_string()),
                        ("a".to_string(), "1".to_string()),
                        ("z".to_string(), "2".to_string()),
                    ],
                ),
                (
                    "hits".to_string(),
                    1.5,
                    vec![
                        ("z".to_string(), "2".to_string()),
                        ("a".to_string(), "1".to_string()),
                        ("z".to_string(), "2".to_string()),
                    ],
                ),
                ("bare".to_string(), 0.0, vec![]),
            ]
        );
        assert_eq!(
            collector.events(),
            vec![
                MetricEvent::Counter {
                    name: "hits".into(),
                    value: 1.5,
                    labels: vec![
                        ("z".into(), "2".into()),
                        ("a".into(), "1".into()),
                        ("z".into(), "2".into()),
                    ],
                },
                MetricEvent::Counter {
                    name: "hits".into(),
                    value: 1.5,
                    labels: vec![
                        ("z".into(), "2".into()),
                        ("a".into(), "1".into()),
                        ("z".into(), "2".into()),
                    ],
                },
                MetricEvent::Counter {
                    name: "bare".into(),
                    value: 0.0,
                    labels: vec![],
                },
            ]
        );
    }

    #[test]
    fn histograms_record_observations_and_declarations() {
        let collector = RecordingMetricsCollector::default();

        collector.record_histogram(
            "latency",
            0.25,
            &[("route", "r1"), ("to_uri", "direct:a"), ("route", "r1")],
        );
        collector.declare_histogram("latency", &[0.1, 0.5, 1.0]);

        assert_eq!(
            collector.events(),
            vec![
                MetricEvent::Histogram {
                    name: "latency".into(),
                    value: 0.25,
                    labels: vec![
                        ("route".into(), "r1".into()),
                        ("to_uri".into(), "direct:a".into()),
                        ("route".into(), "r1".into()),
                    ],
                },
                MetricEvent::DeclareHistogram {
                    name: "latency".into(),
                    buckets: vec![0.1, 0.5, 1.0],
                },
            ]
        );
        assert!(collector.errors().is_empty());
        assert!(collector.queue_depths().is_empty());
        assert!(collector.counters().is_empty());
    }

    #[test]
    fn component_operation_records_component_operation_outcome() {
        let collector = RecordingMetricsCollector::default();

        collector.record_component_operation("http", "request", "success");
        collector.record_component_operation("seda", "produce", "failure");

        assert_eq!(
            collector.events(),
            vec![
                MetricEvent::ComponentOperation {
                    component: "http".into(),
                    operation: "request".into(),
                    outcome: "success".into(),
                },
                MetricEvent::ComponentOperation {
                    component: "seda".into(),
                    operation: "produce".into(),
                    outcome: "failure".into(),
                },
            ]
        );
    }

    #[test]
    fn pinned_client_cache_records_size_hit_miss() {
        let collector = RecordingMetricsCollector::default();

        collector.set_pinned_client_cache_size("http", 3);
        collector.increment_pinned_client_cache_hit("http");
        collector.increment_pinned_client_cache_miss("http");
        collector.set_pinned_client_cache_size("http", 2);
        collector.increment_pinned_client_cache_hit("http");

        assert_eq!(
            collector.events(),
            vec![
                MetricEvent::PinnedClientCacheSize {
                    component: "http".into(),
                    entries: 3,
                },
                MetricEvent::PinnedClientCacheHit {
                    component: "http".into(),
                },
                MetricEvent::PinnedClientCacheMiss {
                    component: "http".into(),
                },
                MetricEvent::PinnedClientCacheSize {
                    component: "http".into(),
                    entries: 2,
                },
                MetricEvent::PinnedClientCacheHit {
                    component: "http".into(),
                },
            ]
        );
    }

    #[test]
    fn remaining_methods_record_structured_events() {
        let collector = RecordingMetricsCollector::default();
        let declaration = DeclaredInstrument::from_specs(vec![ConfigInstrumentSpec {
            name: "app_orders".into(),
            kind: ConfigInstrumentKind::Counter,
            unit: MetricUnit::One,
            labels: vec![],
            buckets: None,
        }])
        .expect("valid declaration")
        .remove(0);
        let metrics: &dyn MetricsCollector = &collector;

        metrics.record_exchange_duration("route-dur", Duration::from_millis(125));
        metrics.increment_exchanges("route-ex");
        metrics.record_circuit_breaker_change("route-cb", "closed", "open");
        metrics.increment_retry_attempt("http", "request");
        metrics.increment_circuit_breaker_rejection("route-cb");
        metrics.set_route_state("route-cb", "Started");
        metrics.clear_route_state("route-cb");
        metrics.record_build_info("1.2.3", "abc123");
        metrics.record_uptime(12.5);
        metrics.set_allocator_memory(AllocatorStat::Resident, 4096);
        metrics.set_master_leadership("lock-a", true);
        metrics.declare_instrument(&declaration);
        let looked_up = metrics.declared_instrument("app_orders");

        assert_eq!(looked_up, None);
        assert_eq!(
            collector.events(),
            vec![
                MetricEvent::ExchangeDuration {
                    route_id: "route-dur".into(),
                    duration: Duration::from_millis(125),
                },
                MetricEvent::Exchanges {
                    route_id: "route-ex".into(),
                },
                MetricEvent::CircuitBreakerChange {
                    route_id: "route-cb".into(),
                    from: "closed".into(),
                    to: "open".into(),
                },
                MetricEvent::RetryAttempt {
                    scheme: "http".into(),
                    operation: "request".into(),
                },
                MetricEvent::CircuitBreakerRejection {
                    route: "route-cb".into(),
                },
                MetricEvent::RouteState {
                    route: "route-cb".into(),
                    state: "Started".into(),
                },
                MetricEvent::ClearRouteState {
                    route: "route-cb".into(),
                },
                MetricEvent::BuildInfo {
                    version: "1.2.3".into(),
                    git_sha: "abc123".into(),
                },
                MetricEvent::Uptime { seconds: 12.5 },
                MetricEvent::AllocatorMemory {
                    stat: AllocatorStat::Resident,
                    bytes: 4096,
                },
                MetricEvent::MasterLeadership {
                    lock: "lock-a".into(),
                    leader: true,
                },
                MetricEvent::DeclareInstrument {
                    declaration: declaration.clone(),
                },
                MetricEvent::DeclaredInstrumentQuery {
                    name: "app_orders".into(),
                },
            ]
        );
        assert!(collector.errors().is_empty());
        assert!(collector.queue_depths().is_empty());
        assert!(collector.counters().is_empty());
    }

    #[test]
    fn events_preserve_cross_method_call_order_and_duplicates() {
        let collector = RecordingMetricsCollector::default();

        collector.record_exchange_duration("r", Duration::from_millis(10));
        collector.increment_errors("r", "e");
        collector.increment_exchanges("r");
        collector.increment_errors("r", "e");
        collector.record_histogram("h", 0.5, &[]);
        collector.record_exchange_duration("r", Duration::from_millis(10));

        assert_eq!(
            collector.events(),
            vec![
                MetricEvent::ExchangeDuration {
                    route_id: "r".into(),
                    duration: Duration::from_millis(10),
                },
                MetricEvent::Errors {
                    route_id: "r".into(),
                    error_type: "e".into(),
                },
                MetricEvent::Exchanges {
                    route_id: "r".into(),
                },
                MetricEvent::Errors {
                    route_id: "r".into(),
                    error_type: "e".into(),
                },
                MetricEvent::Histogram {
                    name: "h".into(),
                    value: 0.5,
                    labels: vec![],
                },
                MetricEvent::ExchangeDuration {
                    route_id: "r".into(),
                    duration: Duration::from_millis(10),
                },
            ]
        );
        assert_eq!(
            collector.errors(),
            vec![
                ("r".to_string(), "e".to_string()),
                ("r".to_string(), "e".to_string()),
            ]
        );
        assert!(collector.queue_depths().is_empty());
        assert!(collector.counters().is_empty());
    }

    #[test]
    fn clone_shares_the_event_log() {
        let default_collector = RecordingMetricsCollector::default();
        assert!(default_collector.events().is_empty());
        assert!(default_collector.errors().is_empty());
        assert!(default_collector.queue_depths().is_empty());
        assert!(default_collector.counters().is_empty());
        let new_collector = RecordingMetricsCollector::new();
        assert!(new_collector.events().is_empty());
        assert!(new_collector.errors().is_empty());
        assert!(new_collector.queue_depths().is_empty());
        assert!(new_collector.counters().is_empty());

        let original = RecordingMetricsCollector::default();
        let clone = original.clone();
        original.increment_errors("r", "e1");
        let snapshot = clone.events();
        assert_eq!(
            snapshot,
            vec![MetricEvent::Errors {
                route_id: "r".into(),
                error_type: "e1".into(),
            }]
        );
        clone.increment_errors("r", "e2");
        assert_eq!(snapshot.len(), 1);
        let expected = vec![
            MetricEvent::Errors {
                route_id: "r".into(),
                error_type: "e1".into(),
            },
            MetricEvent::Errors {
                route_id: "r".into(),
                error_type: "e2".into(),
            },
        ];
        assert_eq!(original.events(), expected);
        assert_eq!(clone.events(), expected);
        let mut local = original.events();
        local.clear();
        assert_eq!(original.events().len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn wait_for_error_resolves_for_matching_kind_without_wall_clock() {
        struct CountingWake {
            wakes: Arc<AtomicUsize>,
        }

        impl Wake for CountingWake {
            fn wake(self: Arc<Self>) {
                self.wakes.fetch_add(1, Ordering::SeqCst);
            }

            fn wake_by_ref(self: &Arc<Self>) {
                self.wakes.fetch_add(1, Ordering::SeqCst);
            }
        }

        let collector = RecordingMetricsCollector::default();
        let wakes_a = Arc::new(AtomicUsize::new(0));
        let wakes_b = Arc::new(AtomicUsize::new(0));
        let waker_a = Waker::from(Arc::new(CountingWake {
            wakes: Arc::clone(&wakes_a),
        }));
        let waker_b = Waker::from(Arc::new(CountingWake {
            wakes: Arc::clone(&wakes_b),
        }));
        let mut cx_a = Context::from_waker(&waker_a);
        let mut cx_b = Context::from_waker(&waker_b);
        let mut wait_a = Box::pin(collector.wait_for_error("err-a"));
        let mut wait_b = Box::pin(collector.wait_for_error("err-b"));

        assert_eq!(
            std::future::Future::poll(wait_a.as_mut(), &mut cx_a),
            Poll::Pending
        );
        assert_eq!(
            std::future::Future::poll(wait_b.as_mut(), &mut cx_b),
            Poll::Pending
        );
        assert_eq!(wakes_a.load(Ordering::SeqCst), 0);
        assert_eq!(wakes_b.load(Ordering::SeqCst), 0);

        let baseline_a = wakes_a.load(Ordering::SeqCst);
        let baseline_b = wakes_b.load(Ordering::SeqCst);
        collector.increment_errors("route", "other");
        assert!(wakes_a.load(Ordering::SeqCst) > baseline_a);
        assert!(wakes_b.load(Ordering::SeqCst) > baseline_b);
        assert_eq!(
            std::future::Future::poll(wait_a.as_mut(), &mut cx_a),
            Poll::Pending
        );
        assert_eq!(
            std::future::Future::poll(wait_b.as_mut(), &mut cx_b),
            Poll::Pending
        );

        let baseline_a = wakes_a.load(Ordering::SeqCst);
        let baseline_b = wakes_b.load(Ordering::SeqCst);
        collector.increment_errors("route", "err-a");
        assert!(wakes_a.load(Ordering::SeqCst) > baseline_a);
        assert!(wakes_b.load(Ordering::SeqCst) > baseline_b);

        let wait_a_result = tokio::time::timeout(Duration::from_secs(2), wait_a).await;
        assert!(matches!(wait_a_result, Ok(())));

        assert_eq!(
            std::future::Future::poll(wait_b.as_mut(), &mut cx_b),
            Poll::Pending
        );
        let baseline_b = wakes_b.load(Ordering::SeqCst);
        collector.increment_errors("route", "err-b");
        assert!(wakes_b.load(Ordering::SeqCst) > baseline_b);

        let wait_b_result = tokio::time::timeout(Duration::from_secs(2), wait_b).await;
        assert!(matches!(wait_b_result, Ok(())));

        let mut fresh_wait = std::pin::pin!(collector.wait_for_error("err-a"));
        assert_eq!(
            std::future::Future::poll(fresh_wait.as_mut(), &mut cx_a),
            Poll::Ready(())
        );
    }

    #[test]
    fn all_twenty_two_methods_record_one_event_each() {
        let collector = RecordingMetricsCollector::default();
        let declaration = DeclaredInstrument::from_specs(vec![ConfigInstrumentSpec {
            name: "app_orders".into(),
            kind: ConfigInstrumentKind::Counter,
            unit: MetricUnit::One,
            labels: vec![],
            buckets: None,
        }])
        .expect("valid declaration")
        .remove(0);
        let metrics: &dyn MetricsCollector = &collector;

        metrics.record_exchange_duration("route-a", Duration::from_millis(250));
        metrics.increment_errors("route-a", "err-kind");
        metrics.increment_exchanges("route-b");
        metrics.set_queue_depth("aggregator:route-c", 7);
        metrics.record_circuit_breaker_change("route-d", "closed", "open");
        metrics.record_histogram(
            "step_duration_secs",
            1.5,
            &[("route", "r1"), ("to_uri", "direct:orders")],
        );
        metrics.declare_histogram("step_duration_secs", &[0.01, 0.1, 1.0]);
        metrics.record_counter(
            "language_eval_failures_total",
            2.0,
            &[("class", "arithmetic"), ("language", "rhai")],
        );
        metrics.increment_retry_attempt("http", "request");
        metrics.increment_circuit_breaker_rejection("route-d");
        metrics.set_route_state("route-a", "Started");
        metrics.clear_route_state("route-a");
        metrics.record_build_info("1.2.3", "abc123");
        metrics.record_uptime(42.5);
        metrics.record_component_operation("http", "request", "success");
        metrics.set_pinned_client_cache_size("http", 3);
        metrics.increment_pinned_client_cache_hit("http");
        metrics.increment_pinned_client_cache_miss("http");
        metrics.set_allocator_memory(AllocatorStat::Resident, 4096);
        metrics.set_master_leadership("lock-a", true);
        metrics.declare_instrument(&declaration);
        let looked_up = metrics.declared_instrument("app_orders");

        assert_eq!(looked_up, None);
        assert_eq!(
            collector.events(),
            vec![
                MetricEvent::ExchangeDuration {
                    route_id: "route-a".into(),
                    duration: Duration::from_millis(250),
                },
                MetricEvent::Errors {
                    route_id: "route-a".into(),
                    error_type: "err-kind".into(),
                },
                MetricEvent::Exchanges {
                    route_id: "route-b".into(),
                },
                MetricEvent::QueueDepth {
                    queue: "aggregator:route-c".into(),
                    depth: 7,
                },
                MetricEvent::CircuitBreakerChange {
                    route_id: "route-d".into(),
                    from: "closed".into(),
                    to: "open".into(),
                },
                MetricEvent::Histogram {
                    name: "step_duration_secs".into(),
                    value: 1.5,
                    labels: vec![
                        ("route".into(), "r1".into()),
                        ("to_uri".into(), "direct:orders".into()),
                    ],
                },
                MetricEvent::DeclareHistogram {
                    name: "step_duration_secs".into(),
                    buckets: vec![0.01, 0.1, 1.0],
                },
                MetricEvent::Counter {
                    name: "language_eval_failures_total".into(),
                    value: 2.0,
                    labels: vec![
                        ("class".into(), "arithmetic".into()),
                        ("language".into(), "rhai".into()),
                    ],
                },
                MetricEvent::RetryAttempt {
                    scheme: "http".into(),
                    operation: "request".into(),
                },
                MetricEvent::CircuitBreakerRejection {
                    route: "route-d".into(),
                },
                MetricEvent::RouteState {
                    route: "route-a".into(),
                    state: "Started".into(),
                },
                MetricEvent::ClearRouteState {
                    route: "route-a".into(),
                },
                MetricEvent::BuildInfo {
                    version: "1.2.3".into(),
                    git_sha: "abc123".into(),
                },
                MetricEvent::Uptime { seconds: 42.5 },
                MetricEvent::ComponentOperation {
                    component: "http".into(),
                    operation: "request".into(),
                    outcome: "success".into(),
                },
                MetricEvent::PinnedClientCacheSize {
                    component: "http".into(),
                    entries: 3,
                },
                MetricEvent::PinnedClientCacheHit {
                    component: "http".into(),
                },
                MetricEvent::PinnedClientCacheMiss {
                    component: "http".into(),
                },
                MetricEvent::AllocatorMemory {
                    stat: AllocatorStat::Resident,
                    bytes: 4096,
                },
                MetricEvent::MasterLeadership {
                    lock: "lock-a".into(),
                    leader: true,
                },
                MetricEvent::DeclareInstrument {
                    declaration: declaration.clone(),
                },
                MetricEvent::DeclaredInstrumentQuery {
                    name: "app_orders".into(),
                },
            ]
        );
        assert_eq!(collector.events().len(), 22);
    }
}
