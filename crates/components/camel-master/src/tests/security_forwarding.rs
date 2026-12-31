//! Task 2.1 (master-security-forwarding): red-first unit tests for
//! SecurityContext forwarding from `MasterConsumer` to the delegate
//! consumer. Shared mocks/helpers live in the tests module root.

use super::*;
use camel_api::security_policy::{
    AccessMode, AuthContext, AuthorizationDecision, Principal, RouteSecurityPlan, SecurityPolicy,
    TransportId,
};
use camel_component_api::SecurityContext;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq)]
struct RecordedContext {
    access_mode: Option<String>,
    transport: Option<TransportId>,
    has_policy: bool,
}

impl From<&SecurityContext> for RecordedContext {
    fn from(ctx: &SecurityContext) -> Self {
        Self {
            access_mode: ctx.plan.as_ref().map(|p| format!("{:?}", p.access_mode)),
            transport: ctx.plan.as_ref().map(|p| p.transport),
            has_policy: ctx.policy.is_some(),
        }
    }
}

#[derive(Clone, Default)]
struct DelegateRecord {
    events: Vec<String>,
    setter_context: Option<RecordedContext>,
    start_context: Option<RecordedContext>,
}

struct RecordingSecurityDelegateComponent {
    records: Arc<Mutex<Vec<DelegateRecord>>>,
    create_consumer_calls: Arc<AtomicUsize>,
    set_context_calls: Arc<AtomicUsize>,
    start_calls: Arc<AtomicUsize>,
    fail_first_start_remaining: Arc<Mutex<Option<usize>>>,
}

impl RecordingSecurityDelegateComponent {
    fn new() -> Self {
        Self {
            records: Arc::new(Mutex::new(Vec::new())),
            create_consumer_calls: Arc::new(AtomicUsize::new(0)),
            set_context_calls: Arc::new(AtomicUsize::new(0)),
            start_calls: Arc::new(AtomicUsize::new(0)),
            fail_first_start_remaining: Arc::new(Mutex::new(None)),
        }
    }
}

impl Component for RecordingSecurityDelegateComponent {
    fn scheme(&self) -> &str {
        "record"
    }

    fn create_endpoint(
        &self,
        _uri: &str,
        _ctx: &dyn ComponentContext,
    ) -> Result<Box<dyn Endpoint>, CamelError> {
        Ok(Box::new(RecordingSecurityDelegateEndpoint {
            records: Arc::clone(&self.records),
            create_consumer_calls: Arc::clone(&self.create_consumer_calls),
            set_context_calls: Arc::clone(&self.set_context_calls),
            start_calls: Arc::clone(&self.start_calls),
            fail_first_start_remaining: Arc::clone(&self.fail_first_start_remaining),
        }))
    }
}

struct RecordingSecurityDelegateEndpoint {
    records: Arc<Mutex<Vec<DelegateRecord>>>,
    create_consumer_calls: Arc<AtomicUsize>,
    set_context_calls: Arc<AtomicUsize>,
    start_calls: Arc<AtomicUsize>,
    fail_first_start_remaining: Arc<Mutex<Option<usize>>>,
}

impl Endpoint for RecordingSecurityDelegateEndpoint {
    fn uri(&self) -> &str {
        "record:delegate"
    }

    fn create_consumer(
        &self,
        _rt: Arc<dyn camel_component_api::RuntimeObservability>,
    ) -> Result<Box<dyn Consumer>, CamelError> {
        let ordinal = {
            let mut records = self.records.lock().expect("records lock");
            records.push(DelegateRecord::default());
            self.create_consumer_calls.fetch_add(1, Ordering::SeqCst) + 1
        };
        Ok(Box::new(RecordingSecurityDelegateConsumer {
            ordinal,
            context: None,
            records: Arc::clone(&self.records),
            set_context_calls: Arc::clone(&self.set_context_calls),
            start_calls: Arc::clone(&self.start_calls),
            fail_first_start_remaining: Arc::clone(&self.fail_first_start_remaining),
        }))
    }

    fn create_producer(
        &self,
        _rt: Arc<dyn camel_component_api::RuntimeObservability>,
        _ctx: &ProducerContext,
    ) -> Result<BoxProcessor, CamelError> {
        Err(CamelError::EndpointCreationFailed("not used".to_string()))
    }
}

struct RecordingSecurityDelegateConsumer {
    ordinal: usize,
    context: Option<SecurityContext>,
    records: Arc<Mutex<Vec<DelegateRecord>>>,
    set_context_calls: Arc<AtomicUsize>,
    start_calls: Arc<AtomicUsize>,
    fail_first_start_remaining: Arc<Mutex<Option<usize>>>,
}

#[async_trait]
impl Consumer for RecordingSecurityDelegateConsumer {
    async fn start(&mut self, context: ConsumerContext) -> Result<(), CamelError> {
        {
            let mut records = self.records.lock().expect("records lock");
            let record = records.get_mut(self.ordinal - 1).expect("delegate record");
            record.start_context = self.context.as_ref().map(RecordedContext::from);
            record.events.push("start".to_string());
        }
        self.start_calls.fetch_add(1, Ordering::SeqCst);
        let should_fail = {
            let mut knob = self
                .fail_first_start_remaining
                .lock()
                .expect("fail knob lock");
            if *knob == Some(1) {
                *knob = None;
                true
            } else {
                false
            }
        };
        if should_fail {
            return Err(CamelError::Io("transient".to_string()));
        }
        context.send(Exchange::new(Message::new("record"))).await?;
        context.cancelled().await;
        Ok(())
    }

    async fn stop(&mut self) -> Result<(), CamelError> {
        Ok(())
    }

    fn set_security_context(&mut self, ctx: SecurityContext) {
        self.context = Some(ctx.clone());
        self.set_context_calls.fetch_add(1, Ordering::SeqCst);
        let recorded = RecordedContext::from(&ctx);
        let mut records = self.records.lock().expect("records lock");
        let record = records.get_mut(self.ordinal - 1).expect("delegate record");
        record.events.push("set-context".to_string());
        record.setter_context = Some(recorded);
    }
}

impl Drop for RecordingSecurityDelegateConsumer {
    fn drop(&mut self) {
        drop(self.context.take());
        let mut records = self.records.lock().expect("records lock");
        if let Some(record) = records.get_mut(self.ordinal - 1) {
            record.events.push("drop".to_string());
        }
    }
}

async fn wait_until<F: Fn() -> bool>(label: &str, condition: F) {
    timeout(Duration::from_secs(5), async {
        loop {
            if condition() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect(label);
}

fn build_master_with_delegate(
    leadership: Arc<FakeLeadershipService>,
    delegate: Arc<RecordingSecurityDelegateComponent>,
    lock: &str,
) -> MasterConsumer {
    let platform = FakePlatformService::new(leadership.clone());
    MasterConsumer::new(
        lock.to_string(),
        "record:delegate".to_string(),
        delegate,
        Arc::new(NoOpMetrics),
        Arc::new(platform),
        Duration::from_millis(500),
        NetworkRetryPolicy {
            max_attempts: 0,
            ..Default::default()
        },
        Arc::new(PanicRuntimeObservability) as Arc<dyn camel_component_api::RuntimeObservability>,
    )
}

fn authenticated_context() -> SecurityContext {
    SecurityContext::from_plan(RouteSecurityPlan {
        access_mode: AccessMode::Authenticated,
        provider_ref: Some("idp-a".into()),
        transport: TransportId::Http,
        credential_sources: vec![],
        audience_binding: None,
    })
}

fn authenticated_recorded_context() -> RecordedContext {
    RecordedContext {
        access_mode: Some("Authenticated".to_string()),
        transport: Some(TransportId::Http),
        has_policy: false,
    }
}

async fn stop_master_bounded(master: &mut MasterConsumer) {
    timeout(Duration::from_secs(5), master.stop())
        .await
        .expect("master stop bounded")
        .expect("master stop");
}

#[tokio::test]
async fn delegate_receives_context_before_start() {
    let leadership = Arc::new(FakeLeadershipService::new(None));
    let delegate = Arc::new(RecordingSecurityDelegateComponent::new());
    let records = Arc::clone(&delegate.records);
    let set_context_calls = Arc::clone(&delegate.set_context_calls);
    let mut master = build_master_with_delegate(
        Arc::clone(&leadership),
        delegate,
        "lock-fwd-receive-before-start",
    );

    master.set_security_context(authenticated_context());
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let cancel = CancellationToken::new();
    let ctx = ConsumerContext::new(tx, cancel.clone(), "master-test-route".to_string());
    master.start(ctx).await.expect("master start");
    leadership.emit(LeadershipEvent::StartedLeading).await;

    wait_until("delegate 0 start", || {
        records
            .lock()
            .expect("records lock")
            .first()
            .is_some_and(|r| r.events.iter().any(|e| e == "start"))
    })
    .await;

    let record = records
        .lock()
        .expect("records lock")
        .first()
        .expect("delegate 0 record")
        .clone();
    assert_eq!(
        record.events,
        vec!["set-context".to_string(), "start".to_string()]
    );
    assert_eq!(
        record.setter_context,
        Some(authenticated_recorded_context())
    );
    assert_eq!(record.start_context, Some(authenticated_recorded_context()));
    assert_eq!(set_context_calls.load(Ordering::SeqCst), 1);

    cancel.cancel();
    stop_master_bounded(&mut master).await;
}

#[tokio::test]
async fn delegate_without_context_has_no_setter_call() {
    let leadership = Arc::new(FakeLeadershipService::new(None));
    let delegate = Arc::new(RecordingSecurityDelegateComponent::new());
    let records = Arc::clone(&delegate.records);
    let set_context_calls = Arc::clone(&delegate.set_context_calls);
    let mut master =
        build_master_with_delegate(Arc::clone(&leadership), delegate, "lock-fwd-no-context");

    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let cancel = CancellationToken::new();
    let ctx = ConsumerContext::new(tx, cancel.clone(), "master-test-route".to_string());
    master.start(ctx).await.expect("master start");
    leadership.emit(LeadershipEvent::StartedLeading).await;

    wait_until("delegate 0 start", || {
        records
            .lock()
            .expect("records lock")
            .first()
            .is_some_and(|r| r.events.iter().any(|e| e == "start"))
    })
    .await;

    assert_eq!(set_context_calls.load(Ordering::SeqCst), 0);
    let record = records
        .lock()
        .expect("records lock")
        .first()
        .expect("delegate 0 record")
        .clone();
    assert_eq!(record.events, vec!["start".to_string()]);
    assert_eq!(record.start_context, None);

    cancel.cancel();
    stop_master_bounded(&mut master).await;
}

#[tokio::test]
async fn no_delegate_created_before_leadership() {
    let leadership = Arc::new(FakeLeadershipService::new(None));
    let delegate = Arc::new(RecordingSecurityDelegateComponent::new());
    let records = Arc::clone(&delegate.records);
    let create_consumer_calls = Arc::clone(&delegate.create_consumer_calls);
    let set_context_calls = Arc::clone(&delegate.set_context_calls);
    let mut master =
        build_master_with_delegate(Arc::clone(&leadership), delegate, "lock-fwd-no-leadership");

    master.set_security_context(authenticated_context());
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let cancel = CancellationToken::new();
    let ctx = ConsumerContext::new(tx, cancel.clone(), "master-test-route".to_string());
    master.start(ctx).await.expect("master start");

    wait_until("two supervision ticks", || {
        master.observability.tick_arm_seq.load(Ordering::Relaxed) >= 2
    })
    .await;
    assert_eq!(create_consumer_calls.load(Ordering::SeqCst), 0);
    assert_eq!(set_context_calls.load(Ordering::SeqCst), 0);

    leadership.emit(LeadershipEvent::StartedLeading).await;
    wait_until("delegate 0 start", || {
        records
            .lock()
            .expect("records lock")
            .first()
            .is_some_and(|r| r.events.iter().any(|e| e == "start"))
    })
    .await;

    let record = records
        .lock()
        .expect("records lock")
        .first()
        .expect("delegate 0 record")
        .clone();
    assert_eq!(
        record.events,
        vec!["set-context".to_string(), "start".to_string()]
    );
    assert_eq!(
        record.setter_context,
        Some(authenticated_recorded_context())
    );

    cancel.cancel();
    stop_master_bounded(&mut master).await;
}

#[tokio::test]
async fn failover_creates_fresh_delegate_with_context() {
    let leadership = Arc::new(FakeLeadershipService::new(None));
    let delegate = Arc::new(RecordingSecurityDelegateComponent::new());
    let records = Arc::clone(&delegate.records);
    let create_consumer_calls = Arc::clone(&delegate.create_consumer_calls);
    let set_context_calls = Arc::clone(&delegate.set_context_calls);
    let mut master =
        build_master_with_delegate(Arc::clone(&leadership), delegate, "lock-fwd-failover");

    master.set_security_context(authenticated_context());
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let cancel = CancellationToken::new();
    let ctx = ConsumerContext::new(tx, cancel.clone(), "master-test-route".to_string());
    master.start(ctx).await.expect("master start");
    leadership.emit(LeadershipEvent::StartedLeading).await;
    wait_until("delegate 0 start", || {
        records
            .lock()
            .expect("records lock")
            .first()
            .is_some_and(|r| r.events.iter().any(|e| e == "start"))
    })
    .await;

    leadership.emit(LeadershipEvent::StoppedLeading).await;
    wait_until("delegate 0 drop", || {
        records
            .lock()
            .expect("records lock")
            .first()
            .is_some_and(|r| r.events.iter().any(|e| e == "drop"))
    })
    .await;

    leadership.emit(LeadershipEvent::StartedLeading).await;
    wait_until("delegate 1 start", || {
        records
            .lock()
            .expect("records lock")
            .get(1)
            .is_some_and(|r| r.events.iter().any(|e| e == "start"))
    })
    .await;

    assert_eq!(create_consumer_calls.load(Ordering::SeqCst), 2);
    let (record0, record1) = {
        let guard = records.lock().expect("records lock");
        (
            guard.first().expect("delegate 0 record").clone(),
            guard.get(1).expect("delegate 1 record").clone(),
        )
    };
    assert_eq!(
        record0.events,
        vec![
            "set-context".to_string(),
            "start".to_string(),
            "drop".to_string()
        ]
    );
    assert_eq!(
        record1.events,
        vec!["set-context".to_string(), "start".to_string()]
    );
    assert_eq!(
        record0.start_context,
        Some(authenticated_recorded_context())
    );
    assert_eq!(
        record1.start_context,
        Some(authenticated_recorded_context())
    );
    assert_eq!(set_context_calls.load(Ordering::SeqCst), 2);

    cancel.cancel();
    stop_master_bounded(&mut master).await;
}

#[tokio::test]
async fn transient_failure_retry_receives_context() {
    let leadership = Arc::new(FakeLeadershipService::new(None));
    let delegate = Arc::new(RecordingSecurityDelegateComponent::new());
    let records = Arc::clone(&delegate.records);
    let set_context_calls = Arc::clone(&delegate.set_context_calls);
    *delegate
        .fail_first_start_remaining
        .lock()
        .expect("fail knob lock") = Some(1);
    let mut master =
        build_master_with_delegate(Arc::clone(&leadership), delegate, "lock-fwd-retry");

    master.set_security_context(authenticated_context());
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let cancel = CancellationToken::new();
    let ctx = ConsumerContext::new(tx, cancel.clone(), "master-test-route".to_string());
    master.start(ctx).await.expect("master start");
    leadership.emit(LeadershipEvent::StartedLeading).await;

    wait_until("delegate 1 start", || {
        records
            .lock()
            .expect("records lock")
            .get(1)
            .is_some_and(|r| r.events.iter().any(|e| e == "start"))
    })
    .await;

    let (record0, record1) = {
        let guard = records.lock().expect("records lock");
        (
            guard.first().expect("delegate 0 record").clone(),
            guard.get(1).expect("delegate 1 record").clone(),
        )
    };
    assert_eq!(
        record0.events,
        vec![
            "set-context".to_string(),
            "start".to_string(),
            "drop".to_string()
        ]
    );
    assert_eq!(
        record1.events,
        vec!["set-context".to_string(), "start".to_string()]
    );
    assert_eq!(
        record0.start_context,
        Some(authenticated_recorded_context())
    );
    assert_eq!(
        record1.start_context,
        Some(authenticated_recorded_context())
    );
    assert_eq!(set_context_calls.load(Ordering::SeqCst), 2);

    cancel.cancel();
    stop_master_bounded(&mut master).await;
}

#[tokio::test]
async fn epoch_replacement_delegate_receives_context() {
    let leadership = Arc::new(FakeLeadershipService::new(None));
    let delegate = Arc::new(RecordingSecurityDelegateComponent::new());
    let records = Arc::clone(&delegate.records);
    let mut master =
        build_master_with_delegate(Arc::clone(&leadership), delegate, "lock-fwd-epoch");

    master.set_security_context(authenticated_context());
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let cancel = CancellationToken::new();
    let ctx = ConsumerContext::new(tx, cancel.clone(), "master-test-route".to_string());
    master.start(ctx).await.expect("master start");
    leadership.emit(LeadershipEvent::StartedLeading).await;
    wait_until("delegate 0 start", || {
        records
            .lock()
            .expect("records lock")
            .first()
            .is_some_and(|r| r.events.iter().any(|e| e == "start"))
    })
    .await;

    leadership.leader_epoch().store(2, Ordering::SeqCst);
    wait_until("delegate 1 start", || {
        records
            .lock()
            .expect("records lock")
            .get(1)
            .is_some_and(|r| r.events.iter().any(|e| e == "start"))
    })
    .await;

    let record1 = records
        .lock()
        .expect("records lock")
        .get(1)
        .expect("delegate 1 record")
        .clone();
    assert_eq!(
        record1.events,
        vec!["set-context".to_string(), "start".to_string()]
    );
    assert_eq!(
        record1.start_context,
        Some(authenticated_recorded_context())
    );

    cancel.cancel();
    stop_master_bounded(&mut master).await;
}

struct ProbePolicy;

#[async_trait]
impl SecurityPolicy for ProbePolicy {
    async fn evaluate(
        &self,
        _exchange: &mut Exchange,
        _auth: &AuthContext<'_>,
    ) -> Result<AuthorizationDecision, CamelError> {
        Ok(AuthorizationDecision::Granted {
            principal: Principal {
                subject: "tester".into(),
                issuer: "test".into(),
                audience: vec![],
                scopes: vec![],
                roles: vec![],
                claims: serde_json::Value::Null,
            },
        })
    }
}

#[tokio::test]
async fn stopped_delegate_releases_context_value() {
    let leadership = Arc::new(FakeLeadershipService::new(None));
    let delegate = Arc::new(RecordingSecurityDelegateComponent::new());
    let records = Arc::clone(&delegate.records);
    let mut master =
        build_master_with_delegate(Arc::clone(&leadership), delegate, "lock-fwd-release");

    let policy: Arc<dyn SecurityPolicy> = Arc::new(ProbePolicy);
    assert_eq!(
        Arc::strong_count(&policy),
        1,
        "baseline: test holds the only Arc"
    );
    let sec = SecurityContext::from_arc(Arc::clone(&policy));

    master.set_security_context(sec);
    assert_eq!(
        Arc::strong_count(&policy),
        2,
        "master stores the forwarded context"
    );

    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let cancel = CancellationToken::new();
    let ctx = ConsumerContext::new(tx, cancel.clone(), "master-test-route".to_string());
    master.start(ctx).await.expect("master start");
    wait_until("reconciliation context clone", || {
        Arc::strong_count(&policy) == 3
    })
    .await;
    assert_eq!(
        Arc::strong_count(&policy),
        3,
        "reconciliation context holds a clone"
    );

    leadership.emit(LeadershipEvent::StartedLeading).await;
    wait_until("delegate 0 start", || {
        records
            .lock()
            .expect("records lock")
            .first()
            .is_some_and(|r| r.events.iter().any(|e| e == "start"))
    })
    .await;
    assert_eq!(
        Arc::strong_count(&policy),
        4,
        "active delegate retains its own context value"
    );

    leadership.emit(LeadershipEvent::StoppedLeading).await;
    wait_until("delegate 0 drop", || {
        records
            .lock()
            .expect("records lock")
            .first()
            .is_some_and(|r| r.events.iter().any(|e| e == "drop"))
    })
    .await;
    assert_eq!(
        Arc::strong_count(&policy),
        3,
        "delegate context released on drop"
    );

    cancel.cancel();
    stop_master_bounded(&mut master).await;
    assert_eq!(
        Arc::strong_count(&policy),
        2,
        "reconciliation context released on master stop"
    );
}
