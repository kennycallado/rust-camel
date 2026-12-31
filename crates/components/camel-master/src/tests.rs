//! camel-master test module root: shared mocks, metrics recording infra,
//! and helpers used across concern submodules. Split from the former
//! monolithic tests.rs by concern (bd rc-ubk1v).
use super::*;
use camel_api::{
    BoxProcessorExt, Exchange, LeadershipEvent, LeadershipHandle, LeadershipService, Message,
    NoOpMetrics, NoopPlatformService, NoopReadinessGate, PlatformError, PlatformIdentity,
    PlatformService, ReadinessGate,
};
use camel_component_api::NoOpComponentContext;
use camel_component_api::test_support::PanicRuntimeObservability;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;
use tokio::sync::{Notify, oneshot, watch};
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

struct FakeLeadershipService {
    tx: Mutex<Option<watch::Sender<Option<LeadershipEvent>>>>,
    is_leader: Arc<AtomicBool>,
    /// Leader epoch published to the supervision loop (shared through
    /// `LeadershipHandle::new`). Bumped from tests to simulate a coalesced
    /// takeover flap while the delegate stays Active.
    leader_epoch: Arc<AtomicU64>,
    initial: Option<LeadershipEvent>,
    /// Count of fake elector-loop cancellations observed by the watcher.
    /// `LeadershipHandle::Drop` cancels the same token as `step_down()`, so
    /// this is a signalling-only assertion, not a verified platform release.
    step_down_acks: Arc<AtomicUsize>,
    /// Fired when the elector-cancel watcher observes cancellation and
    /// enters the step-down path.
    step_down_entered: Arc<Notify>,
    /// Released by tests driving the exit template; while held, the armed
    /// latch keeps the watcher blocked inside the step-down path so the
    /// task-pending assertion proves the tail invoked `step_down()`.
    release_step_down: Arc<Notify>,
    /// Fired after the acknowledgement is counted and before `term_tx` is
    /// sent, so awaiting it is the release-signalling barrier.
    ack_notify: Arc<Notify>,
    /// Opt-in latch flag read by the watcher at cancellation time. `new()`
    /// leaves it disarmed so legacy fixtures keep immediate acknowledgement.
    latch_armed: Arc<AtomicBool>,
}

impl FakeLeadershipService {
    fn new(initial: Option<LeadershipEvent>) -> Self {
        let starts_as_leader = matches!(initial, Some(LeadershipEvent::StartedLeading));
        Self {
            tx: Mutex::new(None),
            is_leader: Arc::new(AtomicBool::new(starts_as_leader)),
            leader_epoch: Arc::new(AtomicU64::new(1)),
            initial,
            step_down_acks: Arc::new(AtomicUsize::new(0)),
            step_down_entered: Arc::new(Notify::new()),
            release_step_down: Arc::new(Notify::new()),
            ack_notify: Arc::new(Notify::new()),
            latch_armed: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Arm the step-down latch before `start()`: the watcher spawned by
    /// `start()` reads the flag at cancellation time.
    fn arm_step_down_latch(&self) {
        self.latch_armed.store(true, Ordering::SeqCst);
    }

    fn step_down_acks(&self) -> usize {
        self.step_down_acks.load(Ordering::SeqCst)
    }

    fn step_down_entered(&self) -> Arc<Notify> {
        Arc::clone(&self.step_down_entered)
    }

    fn release_step_down(&self) -> Arc<Notify> {
        Arc::clone(&self.release_step_down)
    }

    fn ack_notify(&self) -> Arc<Notify> {
        Arc::clone(&self.ack_notify)
    }

    /// Shared handle to the epoch counter for bump-from-test access.
    fn leader_epoch(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.leader_epoch)
    }

    async fn emit(&self, event: LeadershipEvent) {
        self.is_leader.store(
            matches!(event, LeadershipEvent::StartedLeading),
            Ordering::Release,
        );
        if let Some(tx) = self
            .tx
            .lock()
            .expect("mutex poisoned: fake elector sender")
            .as_ref()
        {
            let _ = tx.send(Some(event));
        }
    }
}

#[async_trait]
impl LeadershipService for FakeLeadershipService {
    async fn start(&self, _lock_name: &str) -> Result<LeadershipHandle, PlatformError> {
        let (tx, rx) = watch::channel(self.initial.clone());
        *self.tx.lock().expect("mutex poisoned: fake elector sender") = Some(tx);

        let cancel = CancellationToken::new();
        let cancel_wait = cancel.clone();
        let step_down_acks = Arc::clone(&self.step_down_acks);
        let step_down_entered = Arc::clone(&self.step_down_entered);
        let release_step_down = Arc::clone(&self.release_step_down);
        let ack_notify = Arc::clone(&self.ack_notify);
        let latch_armed = Arc::clone(&self.latch_armed);
        let (term_tx, term_rx) = oneshot::channel();
        tokio::spawn(async move {
            cancel_wait.cancelled().await;
            step_down_entered.notify_one();
            if latch_armed.load(Ordering::SeqCst) {
                release_step_down.notified().await;
            }
            step_down_acks.fetch_add(1, Ordering::SeqCst);
            ack_notify.notify_one();
            let _ = term_tx.send(());
        });

        Ok(LeadershipHandle::new(
            rx,
            Arc::clone(&self.is_leader),
            Arc::clone(&self.leader_epoch),
            cancel,
            term_rx,
        ))
    }
}

struct FakePlatformService {
    identity: PlatformIdentity,
    readiness_gate: Arc<dyn ReadinessGate>,
    leadership: Arc<dyn LeadershipService>,
}

impl FakePlatformService {
    fn new(leadership: Arc<dyn LeadershipService>) -> Self {
        Self {
            identity: PlatformIdentity::local("master-tests"),
            readiness_gate: Arc::new(NoopReadinessGate),
            leadership,
        }
    }
}

impl PlatformService for FakePlatformService {
    fn identity(&self) -> PlatformIdentity {
        self.identity.clone()
    }

    fn readiness_gate(&self) -> Arc<dyn ReadinessGate> {
        Arc::clone(&self.readiness_gate)
    }

    fn leadership(&self) -> Arc<dyn LeadershipService> {
        Arc::clone(&self.leadership)
    }
}

struct FakeDelegateComponent {
    create_consumer_calls: Arc<AtomicUsize>,
    start_calls: Arc<AtomicUsize>,
}

impl Component for FakeDelegateComponent {
    fn scheme(&self) -> &str {
        "fake"
    }

    fn create_endpoint(
        &self,
        _uri: &str,
        _ctx: &dyn ComponentContext,
    ) -> Result<Box<dyn Endpoint>, CamelError> {
        Ok(Box::new(FakeDelegateEndpoint {
            create_consumer_calls: Arc::clone(&self.create_consumer_calls),
            start_calls: Arc::clone(&self.start_calls),
        }))
    }
}

struct FakeDelegateEndpoint {
    create_consumer_calls: Arc<AtomicUsize>,
    start_calls: Arc<AtomicUsize>,
}

impl Endpoint for FakeDelegateEndpoint {
    fn uri(&self) -> &str {
        "fake:delegate"
    }

    fn create_consumer(
        &self,
        _rt: std::sync::Arc<dyn camel_component_api::RuntimeObservability>,
    ) -> Result<Box<dyn Consumer>, CamelError> {
        let epoch = self.create_consumer_calls.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(Box::new(FakeDelegateConsumer {
            epoch,
            start_calls: Arc::clone(&self.start_calls),
        }))
    }

    fn create_producer(
        &self,
        _rt: std::sync::Arc<dyn camel_component_api::RuntimeObservability>,
        _ctx: &ProducerContext,
    ) -> Result<BoxProcessor, CamelError> {
        Err(CamelError::EndpointCreationFailed("not used".to_string()))
    }
}

struct FakeDelegateConsumer {
    epoch: usize,
    start_calls: Arc<AtomicUsize>,
}

// ── rc-i1z test infrastructure ──────────────────────────────────────

/// Delegate component that returns errors from create_endpoint or create_consumer.
/// Configurable: which error to return, and after how many successful calls
/// to stop failing.
/// Fault injected into the consumer created at ordinal 1 only (rc-77wln).
#[derive(Clone)]
enum ConsumerFault {
    /// `start()` fails with this error before sending anything.
    StartError(CamelError),
    /// `start()` sends one exchange, waits for cancellation, then fails.
    ErrorOnCancel(CamelError),
}

/// Optional probe injection for the error-delegate fixtures
/// (master-lease-step-down Task 1.4). Every probe is a per-fixture `Arc`;
/// no process-wide statics.
#[derive(Default, Clone)]
struct FakeProbeOptions {
    /// Handed to every created consumer: notified when the consumer's
    /// `start()` future returns (all paths).
    consumer_exit_probe: Option<Arc<Notify>>,
    /// Handed to the FIRST created consumer only: fired at drain entry
    /// (`context.cancelled().await` resolved) after storing the fixture's
    /// current `observability.tick_arm_seq` into the tuple's `AtomicU64`;
    /// the delegate then blocks on the second `Notify` before returning
    /// its injected error.
    first_consumer_cancel_probe: Option<Arc<(Notify, Notify, AtomicU64)>>,
    /// Handed to every created consumer: at `start()` entry the consumer
    /// stores the current tick-arm tag into the tuple's `AtomicU64`, then
    /// notifies the first `Notify`.
    consumer_start_probe: Option<Arc<(Notify, AtomicU64)>>,
    /// Fixture observability shared with the probes (they stamp the current
    /// tick-arm tag from it).
    observability: Option<Arc<Observability>>,
}

struct ErrorDelegateComponent {
    create_endpoint_calls: Arc<AtomicUsize>,
    create_consumer_calls: Arc<AtomicUsize>,
    endpoint_error: Option<CamelError>,
    /// Per-call endpoint error sequence: popped by call ordinal when
    /// non-empty, else `endpoint_error` is used as the fallback.
    endpoint_error_seq: Mutex<VecDeque<Option<CamelError>>>,
    consumer_error_after: usize, // fail start() this many times, then succeed
    consumer_error: Option<CamelError>,
    /// One-shot exit signal handed to the FIRST created consumer (create
    /// ordinal 1) only: the consumer exits on its own when the signal
    /// fires, so the supervision tick observes a finished handle without
    /// any teardown. `None` in every test that does not need the knob.
    first_exit_signal: Arc<Mutex<Option<watch::Receiver<()>>>>,
    /// Fault handed to the FIRST created consumer (create ordinal 1) only.
    first_consumer_fault: Option<ConsumerFault>,
    /// Optional per-fixture probes handed to the created consumers.
    probes: FakeProbeOptions,
}

impl Component for ErrorDelegateComponent {
    fn scheme(&self) -> &str {
        "errdelegate"
    }

    fn create_endpoint(
        &self,
        _uri: &str,
        _ctx: &dyn ComponentContext,
    ) -> Result<Box<dyn Endpoint>, CamelError> {
        self.create_endpoint_calls.fetch_add(1, Ordering::SeqCst);
        let endpoint_error = match self
            .endpoint_error_seq
            .lock()
            .expect("mutex poisoned: delegate endpoint error sequence")
            .pop_front()
        {
            Some(error) => error,
            None => self.endpoint_error.clone(),
        };
        if let Some(err) = endpoint_error {
            return Err(err);
        }
        Ok(Box::new(ErrorDelegateEndpoint {
            create_consumer_calls: Arc::clone(&self.create_consumer_calls),
            consumer_error_after: self.consumer_error_after,
            consumer_error: self.consumer_error.clone(),
            first_exit_signal: Arc::clone(&self.first_exit_signal),
            first_consumer_fault: self.first_consumer_fault.clone(),
            probes: self.probes.clone(),
        }))
    }
}

struct ErrorDelegateEndpoint {
    create_consumer_calls: Arc<AtomicUsize>,
    consumer_error_after: usize,
    consumer_error: Option<CamelError>,
    first_exit_signal: Arc<Mutex<Option<watch::Receiver<()>>>>,
    first_consumer_fault: Option<ConsumerFault>,
    probes: FakeProbeOptions,
}

impl Endpoint for ErrorDelegateEndpoint {
    fn uri(&self) -> &str {
        "errdelegate:delegate"
    }

    fn create_consumer(
        &self,
        _rt: std::sync::Arc<dyn camel_component_api::RuntimeObservability>,
    ) -> Result<Box<dyn Consumer>, CamelError> {
        let call_idx = self.create_consumer_calls.fetch_add(1, Ordering::SeqCst) + 1;
        if call_idx <= self.consumer_error_after {
            return Err(self
                .consumer_error
                .clone()
                .unwrap_or_else(|| CamelError::ProcessorError("default error".to_string())));
        }
        // The one-shot exit signal is scoped to create ordinal 1: the
        // first consumer self-exits on the signal, later consumers run
        // until cancelled.
        let exit_signal = if call_idx == 1 {
            self.first_exit_signal
                .lock()
                .expect("mutex poisoned: delegate exit signal")
                .take()
        } else {
            None
        };
        let fault = if call_idx == 1 {
            self.first_consumer_fault.clone()
        } else {
            None
        };
        Ok(Box::new(SuccessDelegateConsumer {
            exit_signal,
            fault,
            exit_probe: self.probes.consumer_exit_probe.clone(),
            cancel_probe: if call_idx == 1 {
                self.probes.first_consumer_cancel_probe.clone()
            } else {
                None
            },
            start_probe: self.probes.consumer_start_probe.clone(),
            observability: self.probes.observability.clone(),
        }))
    }

    fn create_producer(
        &self,
        _rt: std::sync::Arc<dyn camel_component_api::RuntimeObservability>,
        _ctx: &ProducerContext,
    ) -> Result<BoxProcessor, CamelError> {
        Err(CamelError::EndpointCreationFailed("not used".to_string()))
    }
}

/// A delegate consumer that starts, sends one message, then cancels.
/// With a one-shot `exit_signal` (dead-delegate test), it exits on its
/// own when the signal fires instead — the task handle finishes without
/// any teardown, so the supervision tick observes a dead Active delegate.
struct SuccessDelegateConsumer {
    exit_signal: Option<watch::Receiver<()>>,
    fault: Option<ConsumerFault>,
    exit_probe: Option<Arc<Notify>>,
    cancel_probe: Option<Arc<(Notify, Notify, AtomicU64)>>,
    start_probe: Option<Arc<(Notify, AtomicU64)>>,
    observability: Option<Arc<Observability>>,
}

#[async_trait]
impl Consumer for SuccessDelegateConsumer {
    async fn start(&mut self, context: ConsumerContext) -> Result<(), CamelError> {
        if let Some(probe) = &self.start_probe {
            let tag = self
                .observability
                .as_ref()
                .expect("start probe requires fixture observability")
                .tick_arm_seq
                .load(Ordering::Relaxed);
            probe.1.store(tag, Ordering::Relaxed);
            probe.0.notify_one();
        }
        let result = self.start_body(context).await;
        if let Some(probe) = &self.exit_probe {
            probe.notify_one();
        }
        result
    }

    async fn stop(&mut self) -> Result<(), CamelError> {
        Ok(())
    }
}

impl SuccessDelegateConsumer {
    async fn start_body(&mut self, context: ConsumerContext) -> Result<(), CamelError> {
        let on_cancel = match self.fault.take() {
            Some(ConsumerFault::StartError(err)) => return Err(err),
            Some(ConsumerFault::ErrorOnCancel(err)) => Some(err),
            None => None,
        };
        context.send(Exchange::new(Message::new("ok"))).await?;
        if let Some(err) = on_cancel {
            context.cancelled().await;
            if let Some(probe) = &self.cancel_probe {
                let tag = self
                    .observability
                    .as_ref()
                    .expect("cancel probe requires fixture observability")
                    .tick_arm_seq
                    .load(Ordering::Relaxed);
                probe.2.store(tag, Ordering::Relaxed);
                probe.0.notify_one();
                probe.1.notified().await;
            }
            return Err(err);
        }
        match self.exit_signal.as_mut() {
            Some(exit) => {
                let _ = exit.changed().await;
            }
            None => context.cancelled().await,
        }
        Ok(())
    }
}

fn build_error_delegate_master(
    platform_service: Arc<dyn PlatformService>,
    create_endpoint_calls: Arc<AtomicUsize>,
    create_consumer_calls: Arc<AtomicUsize>,
    endpoint_error: Option<CamelError>,
    consumer_error_after: usize,
    consumer_error: Option<CamelError>,
    max_attempts: u32,
) -> MasterConsumer {
    build_error_delegate_master_with_metrics(
        platform_service,
        create_endpoint_calls,
        create_consumer_calls,
        endpoint_error,
        consumer_error_after,
        consumer_error,
        max_attempts,
        Arc::new(NoOpMetrics),
    )
}

// ── MST-001 metrics wiring tests (master-metrics-wiring Task 1.2) ──

const METRICS_TEST_LOCK: &str = "lock-err";

const METRICS_TEST_ROUTE: &str = "master-test-route";

/// Per-fixture tick/consult/drain observability (cfg(test)-only; master-lease-step-down
/// Task 1.3). Each fixture owns a fresh `Arc<Observability>`; no process-wide statics.
/// All fields are zero-initialized.
pub(crate) struct Observability {
    /// Retry-tick arm sequence; incremented as the first statement of the tick arm.
    pub(crate) tick_arm_seq: AtomicU64,
    /// `tick_arm_seq` observed at `stop_delegate_classified` entry.
    pub(crate) drain_tick: AtomicU64,
    /// Attempts count observed at `stop_delegate_classified` entry.
    pub(crate) drain_attempts: AtomicU32,
    /// Count of consult entries (counted before the retry verdict).
    pub(crate) consult_entries: AtomicUsize,
    /// `tick_arm_seq` observed at the latest consult entry.
    pub(crate) consult_last_tick: AtomicU64,
}

impl Default for Observability {
    fn default() -> Self {
        Self {
            tick_arm_seq: AtomicU64::new(0),
            drain_tick: AtomicU64::new(0),
            drain_attempts: AtomicU32::new(0),
            consult_entries: AtomicUsize::new(0),
            consult_last_tick: AtomicU64::new(0),
        }
    }
}

/// Exported family name of the leadership state gauge. The recording
/// collector logs gauge edges into the shared observation log under this
/// name so gauge and counter emissions share one global insertion order.
const LEADERSHIP_GAUGE_METRIC: &str = "camel_master_is_leader";

/// One recorded counter observation: (metric name, value, owned labels).
type RecordedCounter = (String, f64, Vec<(String, String)>);

/// Metrics collector that records every `record_counter` observation as an
/// owned `(name, value, labels)` tuple. The five classic methods are no-ops;
/// the master component emits counters plus the `camel_master_is_leader`
/// state gauge, whose edges are logged into the same observation log.
struct RecordingMetricsCollector {
    events: Mutex<Vec<RecordedCounter>>,
}

impl RecordingMetricsCollector {
    /// Filtered, order-preserving view of all observations for one metric.
    fn counters_named(&self, name: &str) -> Vec<(f64, Vec<(String, String)>)> {
        self.events
            .lock()
            .expect("mutex poisoned: recording metrics collector")
            .iter()
            .filter(|(recorded, _, _)| recorded == name)
            .map(|(_, value, labels)| (*value, labels.clone()))
            .collect()
    }

    /// Position of the nth (0-based) observation of `name` in the GLOBAL
    /// insertion order (across all metric names). `None` when fewer than
    /// n+1 observations exist. Used to assert cross-metric emission
    /// ordering; `Option` forces callers to handle absence explicitly.
    fn nth_global_index_of(&self, name: &str, n: usize) -> Option<usize> {
        self.events
            .lock()
            .expect("mutex poisoned: recording metrics collector")
            .iter()
            .enumerate()
            .filter(|(_, (recorded, _, _))| recorded == name)
            .nth(n)
            .map(|(idx, _)| idx)
    }

    /// Last observed value of the leadership state gauge for `lock`
    /// (gauge semantics: the most recent edge wins). `None` before the
    /// first edge.
    fn leadership_gauge(&self, lock: &str) -> Option<f64> {
        self.events
            .lock()
            .expect("mutex poisoned: recording metrics collector")
            .iter()
            .rev()
            .find(|(recorded, _, labels)| {
                recorded == LEADERSHIP_GAUGE_METRIC
                    && labels.iter().any(|(k, v)| k == "lock" && v == lock)
            })
            .map(|(_, value, _)| *value)
    }
}

impl MetricsCollector for RecordingMetricsCollector {
    fn record_exchange_duration(&self, _route_id: &str, _duration: Duration) {}
    fn increment_errors(&self, _route_id: &str, _error_type: &str) {}
    fn increment_exchanges(&self, _route_id: &str) {}
    fn set_queue_depth(&self, _route_id: &str, _depth: usize) {}
    fn record_circuit_breaker_change(&self, _route_id: &str, _from: &str, _to: &str) {}
    fn record_counter(&self, name: &str, value: f64, labels: &[(&str, &str)]) {
        self.events
            .lock()
            .expect("mutex poisoned: recording metrics collector")
            .push((
                name.to_string(),
                value,
                labels
                    .iter()
                    .map(|(key, label_value)| (key.to_string(), label_value.to_string()))
                    .collect(),
            ));
    }

    fn set_master_leadership(&self, lock: &str, leader: bool) {
        self.events
            .lock()
            .expect("mutex poisoned: recording metrics collector")
            .push((
                LEADERSHIP_GAUGE_METRIC.to_string(),
                if leader { 1.0 } else { 0.0 },
                vec![("lock".to_string(), lock.to_string())],
            ));
    }
}

/// Transient per `is_retryable_camel_error` (`Io(_)` is always retryable).
fn transient_io_error() -> CamelError {
    CamelError::Io("boom".to_string())
}

/// Expected complete label set of a `master_delegate_lifecycle_total`
/// observation for the lock/route pair used by the metrics tests.
fn expected_lifecycle_labels(event: &str, reason: &str) -> Vec<(String, String)> {
    vec![
        ("lock".to_string(), METRICS_TEST_LOCK.to_string()),
        ("route_id".to_string(), METRICS_TEST_ROUTE.to_string()),
        ("event".to_string(), event.to_string()),
        ("reason".to_string(), reason.to_string()),
    ]
}

/// Count of lifecycle observations whose labels match `event` with the
/// default reason (`"none"`) for the lock/route pair used by the metrics
/// tests. `create_error` observations never match (different reason).
fn lifecycle_events(metrics: &RecordingMetricsCollector, event: &str) -> usize {
    metrics
        .counters_named("master_delegate_lifecycle_total")
        .iter()
        .filter(|(_, labels)| *labels == expected_lifecycle_labels(event, "none"))
        .count()
}

/// Count of `start_error` lifecycle observations with `reason` for the
/// lock/route pair used by the metrics tests.
fn start_error_events(metrics: &RecordingMetricsCollector, reason: &str) -> usize {
    metrics
        .counters_named("master_delegate_lifecycle_total")
        .iter()
        .filter(|(_, labels)| *labels == expected_lifecycle_labels("start_error", reason))
        .count()
}

/// Start a master over `build_start_error_master` with a fresh leader fake.
fn start_error_fixture(
    fault: ConsumerFault,
    max_attempts: u32,
) -> (
    MasterConsumer,
    Arc<FakeLeadershipService>,
    Arc<RecordingMetricsCollector>,
    Arc<AtomicUsize>,
    Arc<AtomicUsize>,
) {
    let (master, leadership, metrics, create_endpoint_calls, create_consumer_calls, _observability) =
        start_error_fixture_with_probes(fault, max_attempts, FakeProbeOptions::default());
    (
        master,
        leadership,
        metrics,
        create_endpoint_calls,
        create_consumer_calls,
    )
}

/// Like [`start_error_fixture`], with probe injection and the fixture's
/// per-fixture `Observability` returned so tests can assert tick identity
/// (master-lease-step-down Task 1.4). The fixture owns the `Observability`
/// and assigns the same Arc to both the master and the probe options.
#[allow(clippy::type_complexity)] // fixture tuple mandated by plan Task 1.4
fn start_error_fixture_with_probes(
    fault: ConsumerFault,
    max_attempts: u32,
    probes: FakeProbeOptions,
) -> (
    MasterConsumer,
    Arc<FakeLeadershipService>,
    Arc<RecordingMetricsCollector>,
    Arc<AtomicUsize>,
    Arc<AtomicUsize>,
    Arc<Observability>,
) {
    let leadership = Arc::new(FakeLeadershipService::new(Some(
        LeadershipEvent::StartedLeading,
    )));
    let leadership_dyn: Arc<dyn LeadershipService> = leadership.clone();
    let platform_service = Arc::new(FakePlatformService::new(leadership_dyn));
    let create_endpoint_calls = Arc::new(AtomicUsize::new(0));
    let create_consumer_calls = Arc::new(AtomicUsize::new(0));
    let metrics = Arc::new(RecordingMetricsCollector {
        events: Mutex::new(Vec::new()),
    });
    let observability = Arc::new(Observability::default());
    let probes = FakeProbeOptions {
        observability: Some(Arc::clone(&observability)),
        ..probes
    };
    let master = build_start_error_master(
        platform_service,
        Arc::clone(&create_endpoint_calls),
        Arc::clone(&create_consumer_calls),
        Some(fault),
        max_attempts,
        Arc::clone(&metrics) as Arc<dyn MetricsCollector>,
        probes,
    );
    (
        master,
        leadership,
        metrics,
        create_endpoint_calls,
        create_consumer_calls,
        observability,
    )
}

/// Like [`build_error_delegate_master_with_metrics`], but injects a fault
/// into the consumer created at ordinal 1 (rc-77wln).
fn build_start_error_master(
    platform_service: Arc<dyn PlatformService>,
    create_endpoint_calls: Arc<AtomicUsize>,
    create_consumer_calls: Arc<AtomicUsize>,
    first_consumer_fault: Option<ConsumerFault>,
    max_attempts: u32,
    metrics: Arc<dyn MetricsCollector>,
    probes: FakeProbeOptions,
) -> MasterConsumer {
    let reconnect = NetworkRetryPolicy {
        max_attempts,
        initial_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(5),
        multiplier: 1.0,
        ..NetworkRetryPolicy::default()
    };
    let observability = probes.observability.clone();
    let mut master = MasterConsumer::new(
        METRICS_TEST_LOCK.to_string(),
        "errdelegate:delegate".to_string(),
        Arc::new(ErrorDelegateComponent {
            create_endpoint_calls,
            create_consumer_calls,
            endpoint_error: None,
            endpoint_error_seq: Mutex::new(VecDeque::new()),
            consumer_error_after: 0,
            consumer_error: None,
            first_exit_signal: Arc::new(Mutex::new(None)),
            first_consumer_fault,
            probes,
        }),
        metrics,
        platform_service,
        Duration::from_millis(500),
        reconnect,
        Arc::new(PanicRuntimeObservability) as Arc<dyn camel_component_api::RuntimeObservability>,
    );
    if let Some(observability) = observability {
        master.observability = observability;
    }
    master
}

/// Expected complete label set of a `master_leadership_transitions_total`
/// observation for the lock/route pair used by the metrics tests.
fn expected_transition_labels(event: &str) -> Vec<(String, String)> {
    vec![
        ("lock".to_string(), METRICS_TEST_LOCK.to_string()),
        ("route_id".to_string(), METRICS_TEST_ROUTE.to_string()),
        ("event".to_string(), event.to_string()),
    ]
}

/// Sibling of [`build_error_delegate_master`] that injects a metrics
/// collector so tests observe every counter the supervision loop emits.
/// Recording-collector access is always through this builder.
#[allow(clippy::too_many_arguments)] // harness signature mandated by Task 1.2
fn build_error_delegate_master_with_metrics(
    platform_service: Arc<dyn PlatformService>,
    create_endpoint_calls: Arc<AtomicUsize>,
    create_consumer_calls: Arc<AtomicUsize>,
    endpoint_error: Option<CamelError>,
    consumer_error_after: usize,
    consumer_error: Option<CamelError>,
    max_attempts: u32,
    metrics: Arc<dyn MetricsCollector>,
) -> MasterConsumer {
    let reconnect = NetworkRetryPolicy {
        max_attempts,
        initial_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(5),
        multiplier: 1.0,
        ..NetworkRetryPolicy::default()
    };
    MasterConsumer::new(
        METRICS_TEST_LOCK.to_string(),
        "errdelegate:delegate".to_string(),
        Arc::new(ErrorDelegateComponent {
            create_endpoint_calls,
            create_consumer_calls,
            endpoint_error,
            endpoint_error_seq: Mutex::new(VecDeque::new()),
            consumer_error_after,
            consumer_error,
            first_exit_signal: Arc::new(Mutex::new(None)),
            first_consumer_fault: None,
            probes: FakeProbeOptions::default(),
        }),
        metrics,
        platform_service,
        Duration::from_millis(500),
        reconnect,
        Arc::new(PanicRuntimeObservability) as Arc<dyn camel_component_api::RuntimeObservability>,
    )
}

/// Build a master with a per-endpoint-call error sequence, returning the
/// fixture handles owned by the running fixture. The sequence is popped by
/// `create_endpoint` call ordinal; `endpoint_error` stays `None`, so once
/// the sequence is exhausted creates succeed.
#[allow(clippy::type_complexity)] // fixture tuple mandated by plan Task 1.2
fn build_endpoint_error_seq_master(
    leadership: Arc<FakeLeadershipService>,
    endpoint_error_seq: Vec<Option<CamelError>>,
    max_attempts: u32,
    metrics: Arc<RecordingMetricsCollector>,
) -> (
    MasterConsumer,
    Arc<FakeLeadershipService>,
    Arc<RecordingMetricsCollector>,
    Arc<AtomicUsize>,
    Arc<AtomicUsize>,
    Arc<Notify>,
) {
    let platform_service = Arc::new(FakePlatformService::new(
        Arc::clone(&leadership) as Arc<dyn LeadershipService>
    ));
    let create_endpoint_calls = Arc::new(AtomicUsize::new(0));
    let create_consumer_calls = Arc::new(AtomicUsize::new(0));
    let exit_probe = Arc::new(Notify::new());
    let reconnect = NetworkRetryPolicy {
        max_attempts,
        initial_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(5),
        multiplier: 1.0,
        ..NetworkRetryPolicy::default()
    };
    let master = MasterConsumer::new(
        METRICS_TEST_LOCK.to_string(),
        "errdelegate:delegate".to_string(),
        Arc::new(ErrorDelegateComponent {
            create_endpoint_calls: Arc::clone(&create_endpoint_calls),
            create_consumer_calls: Arc::clone(&create_consumer_calls),
            endpoint_error: None,
            endpoint_error_seq: Mutex::new(VecDeque::from(endpoint_error_seq)),
            consumer_error_after: 0,
            consumer_error: None,
            first_exit_signal: Arc::new(Mutex::new(None)),
            first_consumer_fault: None,
            probes: FakeProbeOptions {
                consumer_exit_probe: Some(Arc::clone(&exit_probe)),
                ..FakeProbeOptions::default()
            },
        }),
        Arc::clone(&metrics) as Arc<dyn MetricsCollector>,
        platform_service,
        Duration::from_millis(500),
        reconnect,
        Arc::new(PanicRuntimeObservability) as Arc<dyn camel_component_api::RuntimeObservability>,
    );
    (
        master,
        leadership,
        metrics,
        create_endpoint_calls,
        create_consumer_calls,
        exit_probe,
    )
}

/// Poll the recording collector until `name` has at least `count`
/// observations. Retries advance on the 200 ms `DELEGATE_RETRY_INTERVAL`
/// tick, so the 5 s bound covers every retry-consuming config below
/// (worst case 4 attempts x 200 ms = 800 ms).
async fn await_counter_observations(
    metrics: &RecordingMetricsCollector,
    name: &str,
    count: usize,
) -> bool {
    timeout(Duration::from_secs(5), async {
        loop {
            if metrics.counters_named(name).len() >= count {
                break;
            }
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .is_ok()
}

/// Poll the recording collector until the leadership state gauge for the
/// metrics-test lock reads `leader` (1.0 held / 0.0 lost). Same 5 ms poll
/// pattern and 5 s bound as [`await_counter_observations`].
async fn await_leadership_gauge(metrics: &RecordingMetricsCollector, leader: bool) -> bool {
    let expected = if leader { 1.0 } else { 0.0 };
    timeout(Duration::from_secs(5), async {
        loop {
            if metrics.leadership_gauge(METRICS_TEST_LOCK) == Some(expected) {
                break;
            }
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .is_ok()
}

/// Poll the leadership task for completion (task failure or
/// budget-exhaustion shutdown) using the existing 5 ms poll pattern.
async fn await_leadership_task_exit(master: &MasterConsumer) -> bool {
    timeout(Duration::from_secs(5), async {
        loop {
            if master
                .leadership_task
                .as_ref()
                .is_some_and(tokio::task::JoinHandle::is_finished)
            {
                break;
            }
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .is_ok()
}

struct FailingDelegateComponent {
    create_endpoint_calls: Arc<AtomicUsize>,
}

impl Component for FailingDelegateComponent {
    fn scheme(&self) -> &str {
        "failing"
    }

    fn create_endpoint(
        &self,
        _uri: &str,
        _ctx: &dyn ComponentContext,
    ) -> Result<Box<dyn Endpoint>, CamelError> {
        self.create_endpoint_calls.fetch_add(1, Ordering::SeqCst);
        Err(CamelError::EndpointCreationFailed(
            "delegate endpoint creation failed".to_string(),
        ))
    }
}

#[async_trait]
impl Consumer for FakeDelegateConsumer {
    async fn start(&mut self, context: ConsumerContext) -> Result<(), CamelError> {
        self.start_calls.fetch_add(1, Ordering::SeqCst);
        context
            .send(Exchange::new(Message::new(format!("epoch-{}", self.epoch))))
            .await?;

        loop {
            tokio::select! {
                _ = context.cancelled() => {
                    break;
                }
                _ = sleep(Duration::from_millis(20)) => {
                    context
                        .send(Exchange::new(Message::new(format!("epoch-{}", self.epoch))))
                        .await?;
                }
            }
        }

        Ok(())
    }

    async fn stop(&mut self) -> Result<(), CamelError> {
        Ok(())
    }
}

#[cfg(test)]
mod acquisition_budget;
#[cfg(test)]
mod delegate_errors;
#[cfg(test)]
mod explicit_delegate;
#[cfg(test)]
mod leadership_lifecycle;
#[cfg(test)]
mod leadership_state_gauge;
#[cfg(test)]
mod leadership_transition_edge;
#[cfg(test)]
mod lease_step_down;
#[cfg(test)]
mod master_uri;
#[cfg(test)]
mod metrics_wiring;
#[cfg(test)]
mod producer_passthrough;
#[cfg(test)]
mod regressions;
#[cfg(test)]
mod security_forwarding;
#[cfg(test)]
mod stale_stamp;
