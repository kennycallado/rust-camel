//! Dispatch gate tests (bd rc-4y3th): assertions folded from the deleted
//! `tests/dispatch_gate_readiness_probe.rs` against the PRODUCTION
//! [`DispatchPlanGateService`]. The probe's forwarding/clone DEFECT-shape
//! gates retire as evidence-only — the production gate is isolating by
//! construction, so those shapes are inexpressible against it; their
//! protective properties are carried by the direct `poll_ready` assertion and
//! the circuit-breaker admitted-path test (`gate_admitted_call_preserves_cb_half_open_probe_reservation`)
//! plus its mutation transcript.

use super::*;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use crate::lifecycle::adapters::route_controller::DefaultRouteController;
use crate::lifecycle::application::route_definition::BuilderStep;
use crate::shared::components::domain::Registry;
use camel_api::CircuitBreakerConfig;
use camel_api::{OpaqueProcessor, RouteController};
use camel_auth::AuthenticatedPrincipal;
use camel_auth::TokenAuthenticator;
use camel_auth::credential_source::ExtractedToken;
use camel_component_api::{
    Component, ComponentContext, Consumer, ConsumerContext, Endpoint, ProducerContext,
    RuntimeObservability,
};
use camel_processor::circuit_breaker::CircuitBreakerLayer;
use tokio::sync::Notify;
use tower::ServiceExt;

struct StubAuth;

#[async_trait::async_trait]
impl TokenAuthenticator for StubAuth {
    async fn authenticate_bearer(
        &self,
        _token: &str,
    ) -> Result<camel_api::security_policy::Principal, CamelError> {
        Ok(camel_api::security_policy::Principal {
            subject: "tester".into(),
            issuer: "test".into(),
            audience: vec![],
            scopes: vec![],
            roles: vec![],
            claims: serde_json::Value::Null,
        })
    }
}

fn authenticated_plan(provider_ref: &str) -> RouteSecurityPlan {
    RouteSecurityPlan {
        access_mode: AccessMode::Authenticated,
        provider_ref: Some(provider_ref.to_string()),
        transport: TransportId::Http,
        credential_sources: vec![CredentialSource::AuthorizationHeader],
        audience_binding: None,
    }
}

fn providers() -> ProviderRegistry {
    let registry = ProviderRegistry::new();
    registry.register(
        "idp-a",
        ProviderEntry {
            authenticator: Arc::new(StubAuth),
            audience_binding: None,
        },
    );
    registry
}

/// Mint a valid kernel carrier for `plan` and install it on a fresh exchange.
async fn carrier_exchange(plan: &RouteSecurityPlan) -> Exchange {
    let principal = camel_auth::kernel_authenticate(
        plan,
        &providers(),
        &ExtractedToken {
            token: "test-token".to_string(),
            source: CredentialSource::AuthorizationHeader,
        },
    )
    .await
    .expect("stub provider must mint a principal");
    let mut exchange = Exchange::default();
    camel_auth::install_carrier(&mut exchange, &principal);
    exchange
}

fn other_error() -> CamelError {
    CamelError::ProcessorError("gate-test: inner readiness failure".to_string())
}

/// Inner whose `poll_ready` never becomes ready (backpressure shape).
#[derive(Clone)]
struct NeverReadyStep {
    polled: Arc<AtomicBool>,
}

impl Service<Exchange> for NeverReadyStep {
    type Response = Exchange;
    type Error = CamelError;
    type Future = std::future::Pending<Result<Exchange, CamelError>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), CamelError>> {
        self.polled.store(true, Ordering::SeqCst);
        Poll::Pending
    }

    fn call(&mut self, _req: Exchange) -> Self::Future {
        unreachable!("never ready; call must not run")
    }
}

/// Inner whose `poll_ready` fails with an unrelated error (readiness Err).
#[derive(Clone)]
struct ErrReadyStep {
    polled: Arc<AtomicBool>,
    called: Arc<AtomicBool>,
}

impl Service<Exchange> for ErrReadyStep {
    type Response = Exchange;
    type Error = CamelError;
    type Future = std::future::Ready<Result<Exchange, CamelError>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), CamelError>> {
        self.polled.store(true, Ordering::SeqCst);
        Poll::Ready(Err(other_error()))
    }

    fn call(&mut self, _req: Exchange) -> Self::Future {
        self.called.store(true, Ordering::SeqCst);
        std::future::ready(Ok(Exchange::default()))
    }
}

fn assert_unauthenticated(err: CamelError, label: &str) {
    assert!(
        matches!(err, CamelError::Unauthenticated(_)),
        "{label}: expected the raw Unauthenticated denial, got: {err}"
    );
}

#[tokio::test]
async fn gate_denies_carrierless_before_inner_readiness() {
    let polled = Arc::new(AtomicBool::new(false));
    let gate = DispatchPlanGate::new(authenticated_plan("idp-a")).layer(NeverReadyStep {
        polled: Arc::clone(&polled),
    });
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        tower::ServiceExt::oneshot(gate, Exchange::default()),
    )
    .await
    .expect("denial must surface within the bound");
    assert_unauthenticated(result.expect_err("must deny"), "gate/never-ready");
    assert!(
        !polled.load(Ordering::SeqCst),
        "the inner step must not be polled on denial"
    );
}

#[tokio::test]
async fn gate_denies_carrierless_before_inner_error() {
    let polled = Arc::new(AtomicBool::new(false));
    let called = Arc::new(AtomicBool::new(false));
    let gate = DispatchPlanGate::new(authenticated_plan("idp-a")).layer(ErrReadyStep {
        polled: Arc::clone(&polled),
        called: Arc::clone(&called),
    });
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        tower::ServiceExt::oneshot(gate, Exchange::default()),
    )
    .await
    .expect("denial must surface within the bound");
    let err = result.expect_err("must deny");
    assert_unauthenticated(err, "gate/err-ready");
    assert!(
        !polled.load(Ordering::SeqCst) && !called.load(Ordering::SeqCst),
        "inner step must be neither polled nor called on denial"
    );
}

#[test]
fn gate_poll_ready_isolates_downstream_readiness() {
    let waker = futures::task::noop_waker();
    let mut cx = Context::from_waker(&waker);

    // Pending inner readiness: the gate still reports ready without polling it.
    let polled = Arc::new(AtomicBool::new(false));
    let mut gate = DispatchPlanGate::new(authenticated_plan("idp-a")).layer(NeverReadyStep {
        polled: Arc::clone(&polled),
    });
    assert!(
        matches!(gate.poll_ready(&mut cx), Poll::Ready(Ok(()))),
        "gate must isolate pending downstream readiness"
    );
    assert!(
        !polled.load(Ordering::SeqCst),
        "gate must not poll the inner readiness"
    );

    // Error inner readiness: the gate still reports ready (the error is not
    // surfaced here; admitted calls observe it through `call`'s readiness).
    let polled = Arc::new(AtomicBool::new(false));
    let called = Arc::new(AtomicBool::new(false));
    let mut gate = DispatchPlanGate::new(authenticated_plan("idp-a")).layer(ErrReadyStep {
        polled: Arc::clone(&polled),
        called: Arc::clone(&called),
    });
    assert!(
        matches!(gate.poll_ready(&mut cx), Poll::Ready(Ok(()))),
        "gate must isolate erroring downstream readiness"
    );
    assert!(
        !polled.load(Ordering::SeqCst),
        "gate must not poll the inner readiness"
    );
}

/// Clone-counting inner: every instance carries its own id (a fresh id is
/// assigned on clone), recording the id into `readied` when ITS `poll_ready`
/// runs and into `called` when ITS `call` runs.
struct CloneCountingStep {
    id: usize,
    next_id: Arc<AtomicUsize>,
    readied: Arc<Mutex<Vec<usize>>>,
    called: Arc<Mutex<Vec<usize>>>,
}

impl CloneCountingStep {
    fn new(readied: Arc<Mutex<Vec<usize>>>, called: Arc<Mutex<Vec<usize>>>) -> Self {
        let next_id = Arc::new(AtomicUsize::new(2));
        Self {
            id: 1,
            next_id,
            readied,
            called,
        }
    }
}

impl Clone for CloneCountingStep {
    fn clone(&self) -> Self {
        Self {
            id: self.next_id.fetch_add(1, Ordering::SeqCst),
            next_id: Arc::clone(&self.next_id),
            readied: Arc::clone(&self.readied),
            called: Arc::clone(&self.called),
        }
    }
}

impl Service<Exchange> for CloneCountingStep {
    type Response = Exchange;
    type Error = CamelError;
    type Future = std::future::Ready<Result<Exchange, CamelError>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), CamelError>> {
        self.readied
            .lock()
            .expect("readied registry lock")
            .push(self.id);
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, _req: Exchange) -> Self::Future {
        self.called
            .lock()
            .expect("called registry lock")
            .push(self.id);
        std::future::ready(Ok(Exchange::default()))
    }
}

#[tokio::test]
async fn gate_admitted_call_readies_the_exact_instance_it_calls() {
    let plan = authenticated_plan("idp-a");
    let readied = Arc::new(Mutex::new(Vec::new()));
    let called = Arc::new(Mutex::new(Vec::new()));
    let gate = DispatchPlanGate::new(plan.clone()).layer(CloneCountingStep::new(
        Arc::clone(&readied),
        Arc::clone(&called),
    ));
    let exchange = carrier_exchange(&plan).await;
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        tower::ServiceExt::oneshot(gate, exchange),
    )
    .await
    .expect("admitted call must resolve within the bound");
    assert!(result.is_ok(), "admitted call must succeed: {result:?}");

    let readied_ids = readied.lock().expect("readied registry lock").clone();
    let called_ids = called.lock().expect("called registry lock").clone();
    assert_eq!(
        readied_ids.len(),
        1,
        "exactly one instance must be readied: {readied_ids:?}"
    );
    let readied_id = *readied_ids
        .first()
        .expect("the admitted instance's readied id must exist");
    assert_eq!(
        called_ids.len(),
        1,
        "exactly one instance must be called: {called_ids:?}"
    );
    let called_id = *called_ids
        .first()
        .expect("the admitted instance's called id must exist");
    assert_eq!(
        readied_id, called_id,
        "the gate must ready the EXACT instance it calls (readying clone A and calling clone B fails)"
    );
}

/// Inner step counting calls, optionally failing (to trip the breaker) or
/// holding the first call in flight on a `Notify` (no wall-clock sleeps).
#[derive(Clone)]
struct LatchStep {
    calls: Arc<AtomicUsize>,
    fail: Arc<AtomicBool>,
    hold: Arc<AtomicBool>,
    release: Arc<Notify>,
}

impl LatchStep {
    fn new() -> Self {
        Self {
            calls: Arc::new(AtomicUsize::new(0)),
            fail: Arc::new(AtomicBool::new(true)), // trips the breaker (threshold 1)
            hold: Arc::new(AtomicBool::new(false)),
            release: Arc::new(Notify::new()),
        }
    }
}

impl Service<Exchange> for LatchStep {
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), CamelError>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, _req: Exchange) -> Self::Future {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let fail = Arc::clone(&self.fail);
        let hold = Arc::clone(&self.hold);
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            if fail.load(Ordering::SeqCst) {
                return Err(CamelError::ProcessorError("gate-test: trip failure".into()));
            }
            if hold.load(Ordering::SeqCst) {
                release.notified().await;
            }
            Ok(Exchange::default())
        })
    }
}

fn half_open_breaker() -> (
    camel_processor::circuit_breaker::CircuitBreakerService<LatchStep>,
    LatchStep,
) {
    let step = LatchStep::new();
    let config = CircuitBreakerConfig {
        failure_threshold: 1,
        success_threshold: 1,
        open_duration: Duration::ZERO, // half-open on the very next poll/call
        fallback: None,
    };
    let layer = CircuitBreakerLayer::new(config, Arc::from("gate-test-route"), None);
    let breaker = layer.layer(step.clone());
    (breaker, step)
}

#[tokio::test]
async fn gate_admitted_call_preserves_cb_half_open_probe_reservation() {
    let plan = authenticated_plan("idp-a");
    let (breaker, step) = half_open_breaker();
    let gate = DispatchPlanGate::new(plan.clone()).layer(breaker);

    // Trip the breaker with one failing admitted call (threshold 1) — no
    // sleeps. The call carries a valid carrier so it passes the gate.
    let trip_exchange = carrier_exchange(&plan).await;
    let trip = tokio::time::timeout(
        Duration::from_secs(5),
        tower::ServiceExt::oneshot(gate.clone(), trip_exchange),
    )
    .await
    .expect("trip call must resolve");
    assert!(
        trip.is_err(),
        "trip call must fail to open the breaker: {trip:?}"
    );

    // hold=true BEFORE any admitted call; exclude the trip call from the count.
    step.fail.store(false, Ordering::SeqCst);
    step.hold.store(true, Ordering::SeqCst);
    step.calls.store(0, Ordering::SeqCst);

    // T1 readies its owned instance (claiming the half-open probe slot),
    // calls inner, and parks there.
    let ex1 = carrier_exchange(&plan).await;
    let mut gate1 = gate.clone();
    let t1 = tokio::spawn(async move { gate1.call(ex1).await });

    // Bounded wait for T1 to enter the inner step.
    tokio::time::timeout(Duration::from_secs(5), async {
        while step.calls.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("T1 must enter the inner step within the bound");

    // While T1 is held: T2 is denied CircuitOpen and inner sees ONE call.
    let ex2 = carrier_exchange(&plan).await;
    let mut gate2 = gate.clone();
    let t2 = tokio::spawn(async move { gate2.call(ex2).await });
    let r2 = tokio::time::timeout(Duration::from_secs(5), t2)
        .await
        .expect("second call must resolve without a stall")
        .expect("task join must not fail");
    match r2 {
        Err(CamelError::CircuitOpen(_)) => {}
        other => panic!(
            "second concurrent call must fail CircuitOpen without reaching inner, got {other:?}"
        ),
    }
    assert_eq!(
        step.calls.load(Ordering::SeqCst),
        1,
        "exactly one admitted call reaches the inner step while the probe is in flight"
    );

    // Release; the probe call completes.
    step.release.notify_waiters();
    let r1 = tokio::time::timeout(Duration::from_secs(5), t1)
        .await
        .expect("first call must resolve after release")
        .expect("task join must not fail");
    assert!(r1.is_ok(), "the probe call completes: {r1:?}");
    assert_eq!(step.calls.load(Ordering::SeqCst), 1);
}

// ── Swap regression (bd rc-4y3th, ruling 831 test 2) ──
//
// The internal hot-reload swap constructors (`compile_route_definition_pipeline`,
// `compile_route_definition_dry_pipeline`) stay gate-free (`DispatchEnforcement::Managed`):
// they feed `apply_swap`, which replaces a running route's processor WITHOUT
// replacing the managed plan, so a pipeline-carried gate would check the NEW
// definition's plan while the controller dispatch check enforces the OLD
// managed plan. The controller dispatch check remains the sole swap-path
// denial point; the public embedding constructors remain gated.

/// Recording step shared by the swap regression fixtures.
#[derive(Clone)]
struct SwapRecordingStep {
    calls: Arc<AtomicUsize>,
}

impl Service<Exchange> for SwapRecordingStep {
    type Response = Exchange;
    type Error = CamelError;
    type Future = std::future::Ready<Result<Exchange, CamelError>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, exchange: Exchange) -> Self::Future {
        self.calls.fetch_add(1, Ordering::SeqCst);
        std::future::ready(Ok(exchange))
    }
}

fn recording_first_step(calls: &Arc<AtomicUsize>) -> BuilderStep {
    BuilderStep::Processor(OpaqueProcessor(BoxProcessor::new(SwapRecordingStep {
        calls: Arc::clone(calls),
    })))
}

fn named_providers(names: &[&str]) -> Arc<ProviderRegistry> {
    let registry = ProviderRegistry::new();
    for &name in names {
        registry.register(
            name,
            ProviderEntry {
                authenticator: Arc::new(StubAuth),
                audience_binding: None,
            },
        );
    }
    Arc::new(registry)
}

/// Mint a carrier for `provider_ref` through the stub provider of the same
/// name.
async fn carrier_for(provider_ref: &str, token: &str) -> AuthenticatedPrincipal {
    let providers = named_providers(&["idp-a", "idp-b"]);
    let plan = authenticated_plan(provider_ref);
    camel_auth::kernel_authenticate(
        &plan,
        providers.as_ref(),
        &ExtractedToken {
            token: token.to_string(),
            source: CredentialSource::AuthorizationHeader,
        },
    )
    .await
    .expect("stub provider must mint a principal")
}

/// `Authenticated` route naming `provider` over a registry holding both named
/// providers, carrying a recording step.
fn swap_def(route_id: &str, provider: &str, calls: &Arc<AtomicUsize>) -> RouteDefinition {
    RouteDefinition::new(
        "http://127.0.0.1:18097/secured",
        vec![recording_first_step(calls)],
    )
    .with_route_id(route_id)
    .with_security_authenticator(Arc::new(StubAuth))
    .with_security_provider(provider)
    .with_provider_registry(named_providers(&["idp-a", "idp-b"]))
}

fn swap_controller(registry: Arc<Mutex<Registry>>) -> DefaultRouteController {
    DefaultRouteController::new(
        registry,
        Arc::new(camel_api::NoopPlatformService::default()),
    )
}

type ProbeOutcome = Arc<Mutex<Vec<Result<Exchange, CamelError>>>>;

/// Notify-gated `DispatchProbeConsumer` variant: retains its `ConsumerContext`,
/// then dispatches one exchange per release through `send_and_wait`.
struct SwapProbeConsumer {
    context_slot: Arc<Mutex<Option<ConsumerContext>>>,
    started: Arc<Notify>,
    release_first: Arc<Notify>,
    release_second: Arc<Notify>,
    first_carrier: AuthenticatedPrincipal,
    second_carrier: AuthenticatedPrincipal,
    outcomes: ProbeOutcome,
    outcome_ready: Arc<Notify>,
}

impl SwapProbeConsumer {
    async fn dispatch(
        ctx: &ConsumerContext,
        carrier: &AuthenticatedPrincipal,
    ) -> Result<Exchange, CamelError> {
        let mut exchange = Exchange::default();
        camel_auth::install_carrier(&mut exchange, carrier);
        ctx.send_and_wait(exchange).await
    }
}

#[async_trait::async_trait]
impl Consumer for SwapProbeConsumer {
    async fn start(&mut self, ctx: ConsumerContext) -> Result<(), CamelError> {
        *self.context_slot.lock().expect("probe context slot lock") = Some(ctx.clone());
        self.started.notify_one();

        self.release_first.notified().await;
        let first = Self::dispatch(&ctx, &self.first_carrier).await;
        self.outcomes
            .lock()
            .expect("probe outcomes lock")
            .push(first);
        self.outcome_ready.notify_one();

        self.release_second.notified().await;
        let second = Self::dispatch(&ctx, &self.second_carrier).await;
        self.outcomes
            .lock()
            .expect("probe outcomes lock")
            .push(second);
        self.outcome_ready.notify_one();

        ctx.cancelled().await;
        Ok(())
    }

    async fn stop(&mut self) -> Result<(), CamelError> {
        Ok(())
    }
}

struct SwapProbeEndpoint {
    uri: String,
    context_slot: Arc<Mutex<Option<ConsumerContext>>>,
    started: Arc<Notify>,
    release_first: Arc<Notify>,
    release_second: Arc<Notify>,
    first_carrier: AuthenticatedPrincipal,
    second_carrier: AuthenticatedPrincipal,
    outcomes: ProbeOutcome,
    outcome_ready: Arc<Notify>,
}

impl Endpoint for SwapProbeEndpoint {
    fn uri(&self) -> &str {
        &self.uri
    }

    fn create_consumer(
        &self,
        _rt: Arc<dyn RuntimeObservability>,
    ) -> Result<Box<dyn Consumer>, CamelError> {
        Ok(Box::new(SwapProbeConsumer {
            context_slot: Arc::clone(&self.context_slot),
            started: Arc::clone(&self.started),
            release_first: Arc::clone(&self.release_first),
            release_second: Arc::clone(&self.release_second),
            first_carrier: self.first_carrier.clone(),
            second_carrier: self.second_carrier.clone(),
            outcomes: Arc::clone(&self.outcomes),
            outcome_ready: Arc::clone(&self.outcome_ready),
        }))
    }

    fn create_producer(
        &self,
        _rt: Arc<dyn RuntimeObservability>,
        _ctx: &ProducerContext,
    ) -> Result<BoxProcessor, CamelError> {
        Err(CamelError::ProcessorError(
            "swap probe does not support producers".into(),
        ))
    }
}

/// Component vending [`SwapProbeEndpoint`] under the `http` scheme (scheme
/// choice matters: plan compilation classifies server schemes only).
struct SwapProbeComponent {
    context_slot: Arc<Mutex<Option<ConsumerContext>>>,
    started: Arc<Notify>,
    release_first: Arc<Notify>,
    release_second: Arc<Notify>,
    first_carrier: AuthenticatedPrincipal,
    second_carrier: AuthenticatedPrincipal,
    outcomes: ProbeOutcome,
    outcome_ready: Arc<Notify>,
}

impl Component for SwapProbeComponent {
    fn scheme(&self) -> &str {
        "http"
    }

    fn create_endpoint(
        &self,
        uri: &str,
        _ctx: &dyn ComponentContext,
    ) -> Result<Box<dyn Endpoint>, CamelError> {
        Ok(Box::new(SwapProbeEndpoint {
            uri: uri.to_string(),
            context_slot: Arc::clone(&self.context_slot),
            started: Arc::clone(&self.started),
            release_first: Arc::clone(&self.release_first),
            release_second: Arc::clone(&self.release_second),
            first_carrier: self.first_carrier.clone(),
            second_carrier: self.second_carrier.clone(),
            outcomes: Arc::clone(&self.outcomes),
            outcome_ready: Arc::clone(&self.outcome_ready),
        }))
    }
}

#[tokio::test]
async fn swap_started_route_idp_a_to_idp_b_keeps_managed_dispatch() {
    let carrier_a = carrier_for("idp-a", "token-a").await;
    let carrier_b = carrier_for("idp-b", "token-b").await;

    let context_slot: Arc<Mutex<Option<ConsumerContext>>> = Arc::new(Mutex::new(None));
    let started = Arc::new(Notify::new());
    let release_first = Arc::new(Notify::new());
    let release_second = Arc::new(Notify::new());
    let outcomes: ProbeOutcome = Arc::new(Mutex::new(Vec::new()));
    let outcome_ready = Arc::new(Notify::new());

    let registry = Arc::new(Mutex::new(Registry::new()));
    registry
        .lock()
        .expect("registry lock")
        .register(Arc::new(SwapProbeComponent {
            context_slot: Arc::clone(&context_slot),
            started: Arc::clone(&started),
            release_first: Arc::clone(&release_first),
            release_second: Arc::clone(&release_second),
            first_carrier: carrier_a,
            second_carrier: carrier_b,
            outcomes: Arc::clone(&outcomes),
            outcome_ready: Arc::clone(&outcome_ready),
        }));
    let mut controller = swap_controller(registry);

    let original_calls = Arc::new(AtomicUsize::new(0));
    let replacement_calls = Arc::new(AtomicUsize::new(0));
    let route_id = "swap-route";

    controller
        .add_route(swap_def(route_id, "idp-a", &original_calls))
        .await
        .expect("add_route must accept the idp-a route");
    controller
        .start_route(route_id)
        .await
        .expect("start_route must start the probe route");
    controller.activate_cohort();

    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("probe consumer must enter start within the bound");
    assert!(
        context_slot
            .lock()
            .expect("probe context slot lock")
            .is_some(),
        "probe consumer must retain its ConsumerContext before release"
    );

    let compiled_b = controller
        .compile_route_definition_pipeline(swap_def(route_id, "idp-b", &replacement_calls), 1)
        .expect("internal Managed compile must succeed");
    controller
        .swap_pipeline(route_id, compiled_b.processor)
        .expect("checked stateless swap must succeed");

    release_first.notify_one();
    tokio::time::timeout(Duration::from_secs(5), outcome_ready.notified())
        .await
        .expect("first probe dispatch must complete within the bound");
    let first = outcomes
        .lock()
        .expect("probe outcomes lock")
        .remove(0)
        .expect("an idp-a carrier must still execute after the swap");
    let _ = first;
    assert_eq!(
        replacement_calls.load(Ordering::SeqCst),
        1,
        "the swapped, gate-free pipeline must run the replacement step for the idp-a carrier"
    );
    assert_eq!(
        original_calls.load(Ordering::SeqCst),
        0,
        "the original pipeline must not run after the swap"
    );

    release_second.notify_one();
    tokio::time::timeout(Duration::from_secs(5), outcome_ready.notified())
        .await
        .expect("second probe dispatch must complete within the bound");
    let second = outcomes.lock().expect("probe outcomes lock").remove(0);
    match second {
        Err(CamelError::Unauthenticated(message)) => {
            assert!(
                message.contains("idp-a"),
                "managed dispatch denial must name the managed plan provider: {message}"
            );
            assert!(
                message.contains("idp-b"),
                "managed dispatch denial must name the carrier provider: {message}"
            );
        }
        other => panic!(
            "controller dispatch against the managed plan must deny the wrong-provider carrier, got: {other:?}"
        ),
    }
    assert_eq!(
        replacement_calls.load(Ordering::SeqCst),
        1,
        "a denied dispatch must not reach the replacement step"
    );
    assert_eq!(
        original_calls.load(Ordering::SeqCst),
        0,
        "a denied dispatch must not reach the original step either"
    );

    controller
        .stop_route(route_id)
        .await
        .expect("stop_route must stop the probe route");
}

#[tokio::test]
async fn swap_constructor_companions_internal_gate_free_public_gated() {
    let controller = swap_controller(Arc::new(Mutex::new(Registry::new())));

    // Internal swap constructor: gate-free, so an idp-a carrier executes the
    // idp-b definition's step.
    let internal_calls = Arc::new(AtomicUsize::new(0));
    let compiled = controller
        .compile_route_definition_pipeline(
            swap_def("companion-internal", "idp-b", &internal_calls),
            1,
        )
        .expect("internal Managed compile must succeed");
    let carrier_a = carrier_for("idp-a", "token-a").await;
    let mut internal_exchange = Exchange::default();
    camel_auth::install_carrier(&mut internal_exchange, &carrier_a);
    let internal_result = tower::ServiceExt::oneshot(compiled.processor, internal_exchange).await;
    assert!(
        internal_result.is_ok(),
        "the internal Managed pipeline must be gate-free: {internal_result:?}"
    );
    assert_eq!(
        internal_calls.load(Ordering::SeqCst),
        1,
        "the gate-free internal pipeline must run the route step with an idp-a carrier"
    );

    // The SAME def_b through the PUBLIC constructor is gated: an idp-a carrier
    // is denied before the step.
    let public_calls = Arc::new(AtomicUsize::new(0));
    let public_pipeline = controller
        .compile_route_definition(swap_def("companion-public", "idp-b", &public_calls))
        .expect("public compile must succeed");
    let carrier_a_for_public = carrier_for("idp-a", "token-a").await;
    let mut public_exchange = Exchange::default();
    camel_auth::install_carrier(&mut public_exchange, &carrier_a_for_public);
    let public_result = public_pipeline.oneshot(public_exchange).await;
    match public_result {
        Err(CamelError::Unauthenticated(message)) => {
            assert!(
                message.contains("idp-b"),
                "public gate denial must name the route provider: {message}"
            );
            assert!(
                message.contains("idp-a"),
                "public gate denial must name the carrier provider: {message}"
            );
        }
        other => panic!(
            "the public constructor's gate must deny an idp-a carrier for the idp-b route, got: {other:?}"
        ),
    }
    assert_eq!(
        public_calls.load(Ordering::SeqCst),
        0,
        "the public gate must deny before the route step"
    );
}

#[tokio::test]
async fn managed_pipeline_compile_skips_classification() {
    let controller = swap_controller(Arc::new(Mutex::new(Registry::new())));
    let calls = Arc::new(AtomicUsize::new(0));
    let unresolvable_def = RouteDefinition::new(
        "http://127.0.0.1:18098/secured",
        vec![recording_first_step(&calls)],
    )
    .with_route_id("managed-unresolvable")
    .with_security_authenticator(Arc::new(StubAuth))
    .with_security_provider("idp-missing")
    .with_provider_registry(named_providers(&["idp-a"]));

    let _compiled = controller
        .compile_route_definition_pipeline(unresolvable_def, 1)
        .expect("Managed mode must not classify, so an unresolvable provider must not fail it");
}

#[cfg(test)]
#[path = "route_security_cross_binding_tests.rs"]
mod cross_binding_dispatch;
