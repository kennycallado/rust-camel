//! Embedding-API dispatch authentication (bd rc-4y3th).
//!
//! The public embedding entry points
//! [`DefaultRouteController::compile_route_definition`] and
//! [`DefaultRouteController::compile_route_definition_with_generation`] must
//! return pipelines that enforce the route's dispatch plan: an
//! `Authenticated` route (authenticator declared, provider registry attached,
//! no `security_policy`) denies an exchange that carries no kernel-minted
//! carrier — the same fail-closed contract the controller dispatch path
//! enforces through `strict_dispatch_denies`.
//!
//! Expected behavior (post-fix): deny with `CamelError::Unauthenticated`.
//! Observed on main (bd rc-4y3th probe): the pipeline runs the steps.

use camel_api::error_handler::ErrorHandlerConfig;
use camel_api::security_policy::{
    AccessMode, AuthContext, AuthorizationDecision, CredentialSource, Principal, RouteSecurityPlan,
    SecurityPolicy, SecurityPolicyConfig, TransportId,
};
use camel_api::{BoxProcessor, CamelError, Exchange, OpaqueProcessor};
use camel_auth::credential_source::ExtractedToken;
use camel_auth::{ProviderEntry, ProviderRegistry, TokenAuthenticator};
use camel_core::{BuilderStep, DefaultRouteController, RouteDefinition};
use std::future::Ready;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use tower::{Service, ServiceExt};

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

/// Recording step: counts invocations so a denied dispatch can be proven not
/// to have run any route step.
#[derive(Clone)]
struct RecordingStep {
    calls: Arc<AtomicUsize>,
}

impl Service<Exchange> for RecordingStep {
    type Response = Exchange;
    type Error = CamelError;
    type Future = Ready<Result<Exchange, CamelError>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, exchange: Exchange) -> Self::Future {
        self.calls.fetch_add(1, Ordering::SeqCst);
        std::future::ready(Ok(exchange))
    }
}

/// Recording security policy: counts evaluations and grants when evaluated.
struct RecordingPolicy {
    evaluations: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl SecurityPolicy for RecordingPolicy {
    async fn evaluate(
        &self,
        _exchange: &mut Exchange,
        _auth: &AuthContext<'_>,
    ) -> Result<AuthorizationDecision, CamelError> {
        self.evaluations.fetch_add(1, Ordering::SeqCst);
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

fn recording_step(calls: &Arc<AtomicUsize>) -> BuilderStep {
    BuilderStep::Processor(OpaqueProcessor(BoxProcessor::new(RecordingStep {
        calls: Arc::clone(calls),
    })))
}

fn providers(names: &[&str]) -> Arc<ProviderRegistry> {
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

/// An `Authenticated` route: authenticator declared, provider registry
/// attached, NO `security_policy`. Classifies `AccessMode::Authenticated`
/// under `compile_route_security_plan`.
fn authenticated_route(id: &str) -> RouteDefinition {
    RouteDefinition::new("http://127.0.0.1:18091/api", vec![])
        .with_route_id(id)
        .with_security_authenticator(Arc::new(StubAuth))
        .with_provider_registry(providers(&["idp-a"]))
}

/// An `Authenticated` route naming `provider` over a registry holding both
/// named providers, with a recording step.
fn authed_def(provider: &str, calls: Arc<AtomicUsize>) -> RouteDefinition {
    RouteDefinition::new("http://127.0.0.1:18091/api", vec![recording_step(&calls)])
        .with_route_id("embed-authed")
        .with_security_authenticator(Arc::new(StubAuth))
        .with_security_provider(provider)
        .with_provider_registry(providers(&["idp-a", "idp-b"]))
}

/// A wrapped (`master:lock:`) `Authenticated` route with a recording step.
///
/// Built fresh per call because `RouteDefinition` is not `Clone`.
fn wrapped_authed_def(calls: Arc<AtomicUsize>) -> RouteDefinition {
    RouteDefinition::new(
        "master:lock:http://127.0.0.1:18091/api",
        vec![recording_step(&calls)],
    )
    .with_route_id("embed-wrapped-authed")
    .with_security_authenticator(Arc::new(StubAuth))
    .with_security_provider("idp-a")
    .with_provider_registry(providers(&["idp-a"]))
}

/// A server-consumer route with NO security declarations (`Public`).
fn public_def(calls: Arc<AtomicUsize>) -> RouteDefinition {
    RouteDefinition::new("http://127.0.0.1:18093/api", vec![recording_step(&calls)])
        .with_route_id("embed-public")
}

/// A non-consumer (`direct:`) route with NO security declarations.
fn direct_def(calls: Arc<AtomicUsize>) -> RouteDefinition {
    RouteDefinition::new("direct:in", vec![recording_step(&calls)]).with_route_id("embed-direct")
}

/// An `Authorized` route naming `provider` whose policy records evaluations.
fn authorized_def(
    provider: &str,
    evaluations: Arc<AtomicUsize>,
    calls: Arc<AtomicUsize>,
) -> RouteDefinition {
    RouteDefinition::new("http://127.0.0.1:18094/api", vec![recording_step(&calls)])
        .with_route_id("embed-authorized")
        .with_security_policy(SecurityPolicyConfig::new(RecordingPolicy { evaluations }))
        .with_security_provider(provider)
        .with_provider_registry(providers(&["idp-a", "idp-b"]))
}

/// An authenticated definition naming a provider absent from its registry.
fn invalid_def() -> RouteDefinition {
    RouteDefinition::new("http://127.0.0.1:18096/api", vec![])
        .with_route_id("embed-invalid")
        .with_security_authenticator(Arc::new(StubAuth))
        .with_security_provider("idp-missing")
        .with_provider_registry(providers(&["idp-a"]))
}

fn controller() -> DefaultRouteController {
    DefaultRouteController::new(
        Arc::new(Mutex::new(camel_core::Registry::new())),
        Arc::new(camel_api::NoopPlatformService::default()),
    )
}

/// Controller with a registered mock component and a WORKING dead-letter
/// channel (`mock:dlq`), so any handler-absorbed denial would be observable.
fn controller_with_mock_dlq() -> (DefaultRouteController, camel_component_mock::MockComponent) {
    let registry = Arc::new(Mutex::new(camel_core::Registry::new()));
    let mock = camel_component_mock::MockComponent::new();
    registry
        .lock()
        .expect("registry lock")
        .register(Arc::new(mock.clone()));
    let mut controller = DefaultRouteController::new(
        registry,
        Arc::new(camel_api::NoopPlatformService::default()),
    );
    controller.set_error_handler(ErrorHandlerConfig::dead_letter_channel("mock:dlq"));
    (controller, mock)
}

/// An exchange carrying an `Authorization: Bearer <token>` header.
fn bearer_exchange(token: &str) -> Exchange {
    let mut exchange = Exchange::default();
    exchange
        .input
        .set_header("Authorization", format!("Bearer {token}"));
    exchange
}

/// Mint a kernel carrier for `provider_ref` from the exchange's
/// `Authorization: Bearer <token>` header.
async fn mint_carrier(
    provider_ref: &str,
    exchange: &Exchange,
) -> camel_auth::AuthenticatedPrincipal {
    let authorization = exchange
        .input
        .header_ic("Authorization")
        .and_then(|value| value.as_str())
        .expect("exchange must carry an Authorization header");
    let token = authorization
        .strip_prefix("Bearer ")
        .expect("Authorization header must use the Bearer scheme")
        .to_string();
    let plan = RouteSecurityPlan {
        access_mode: AccessMode::Authenticated,
        provider_ref: Some(provider_ref.to_string()),
        transport: TransportId::Http,
        credential_sources: vec![CredentialSource::AuthorizationHeader],
        audience_binding: None,
    };
    camel_auth::kernel_authenticate(
        &plan,
        providers(&["idp-a", "idp-b"]).as_ref(),
        &ExtractedToken {
            token,
            source: CredentialSource::AuthorizationHeader,
        },
    )
    .await
    .expect("stub provider must mint a principal")
}

fn assert_dispatch_denied(result: Result<Exchange, CamelError>, api: &str) {
    match result {
        Err(CamelError::Unauthenticated(_)) => { /* the expected denial */ }
        Err(other) => {
            panic!("{api}: expected Unauthenticated denial, got a different error: {other}")
        }
        Ok(_) => panic!(
            "{api}: the compiled pipeline RAN an exchange with no kernel carrier \
             — dispatch authentication is not enforced on the embedding path"
        ),
    }
}

#[tokio::test]
async fn embedding_compile_denies_carrierless_exchange() {
    let controller = controller();
    let pipeline = controller
        .compile_route_definition(authenticated_route("embed-deny"))
        .expect("compile must succeed for a declared route");

    let result = pipeline.oneshot(Exchange::default()).await;
    assert_dispatch_denied(result, "compile_route_definition");
}

#[tokio::test]
async fn embedding_compile_with_generation_denies_carrierless_exchange() {
    let controller = controller();
    let pipeline = controller
        .compile_route_definition_with_generation(authenticated_route("embed-deny-gen"), 1)
        .expect("compile-with-generation must succeed for a declared route");

    let result = pipeline.oneshot(Exchange::default()).await;
    assert_dispatch_denied(result, "compile_route_definition_with_generation");
}

#[tokio::test]
async fn embedding_compile_wrapped_http_security_denies_carrierless() {
    let controller = controller();
    let calls = Arc::new(AtomicUsize::new(0));

    let pipeline = controller
        .compile_route_definition(wrapped_authed_def(Arc::clone(&calls)))
        .expect("compile_route_definition must accept a wrapped http authenticated route");
    let result = pipeline.oneshot(Exchange::default()).await;
    assert_dispatch_denied(result, "compile_route_definition/wrapped");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "the recording step must not run on a denied dispatch"
    );

    let pipeline = controller
        .compile_route_definition_with_generation(wrapped_authed_def(Arc::clone(&calls)), 1)
        .expect(
            "compile_route_definition_with_generation must accept a wrapped http authenticated route",
        );
    let result = pipeline.oneshot(Exchange::default()).await;
    assert_dispatch_denied(result, "compile_route_definition_with_generation/wrapped");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "the recording step must not run on a denied dispatch"
    );
}

#[tokio::test]
async fn embedding_denies_carrierless_with_sentinel() {
    let controller = controller();
    let calls = Arc::new(AtomicUsize::new(0));
    let pipeline = controller
        .compile_route_definition(authed_def("idp-a", Arc::clone(&calls)))
        .expect("compile must succeed");

    let result = pipeline.oneshot(Exchange::default()).await;
    assert_dispatch_denied(result, "compile_route_definition/sentinel");
    // The raw Err returned to the caller proves no error handler absorbed the
    // denial (a handler-absorbed denial would surface as Ok); the untouched
    // step counter proves no route step ran.
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "the recording step must not run on a denied dispatch"
    );
}

#[tokio::test]
async fn embedding_with_generation_denies_with_sentinel() {
    let controller = controller();
    let calls = Arc::new(AtomicUsize::new(0));
    let pipeline = controller
        .compile_route_definition_with_generation(authed_def("idp-a", Arc::clone(&calls)), 1)
        .expect("compile-with-generation must succeed");

    let result = pipeline.oneshot(Exchange::default()).await;
    assert_dispatch_denied(result, "compile_route_definition_with_generation/sentinel");
    // Same handler-not-invoked proof as `embedding_denies_carrierless_with_sentinel`.
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "the recording step must not run on a denied dispatch"
    );
}

#[tokio::test]
async fn embedding_denies_carrierless_even_with_working_error_handler() {
    let (controller, mock) = controller_with_mock_dlq();
    let calls = Arc::new(AtomicUsize::new(0));

    let pipeline = controller
        .compile_route_definition(authed_def("idp-a", Arc::clone(&calls)))
        .expect("compile must succeed with a working error handler");
    let result = pipeline.oneshot(Exchange::default()).await;
    assert_dispatch_denied(result, "compile_route_definition/error-handler");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "the recording step must not run on a denied dispatch"
    );
    let dlq = mock
        .get_endpoint("dlq")
        .expect("the working mock:dlq handler endpoint must be resolved at compile");
    assert_eq!(
        dlq.received_count().await,
        0,
        "the configured error handler must never be invoked by a dispatch denial"
    );

    let pipeline = controller
        .compile_route_definition_with_generation(authed_def("idp-a", Arc::clone(&calls)), 1)
        .expect("compile-with-generation must succeed with a working error handler");
    let result = pipeline.oneshot(Exchange::default()).await;
    assert_dispatch_denied(
        result,
        "compile_route_definition_with_generation/error-handler",
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "the recording step must not run on a denied dispatch"
    );
    assert_eq!(
        dlq.received_count().await,
        0,
        "the configured error handler must never be invoked by a dispatch denial"
    );
}

#[tokio::test]
async fn embedding_admits_route_provider_carrier() {
    let controller = controller();
    let calls = Arc::new(AtomicUsize::new(0));
    let pipeline = controller
        .compile_route_definition(authed_def("idp-a", Arc::clone(&calls)))
        .expect("compile must succeed");

    let mut exchange = bearer_exchange("token-a");
    let carrier = mint_carrier("idp-a", &exchange).await;
    camel_auth::install_carrier(&mut exchange, &carrier);

    let result = pipeline.oneshot(exchange).await;
    assert!(
        result.is_ok(),
        "an exchange carrying the route provider's carrier must be admitted: {result:?}"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "the route step must run exactly once on an admitted dispatch"
    );
}

#[tokio::test]
async fn embedding_denies_foreign_provider_carrier() {
    let controller = controller();
    let calls = Arc::new(AtomicUsize::new(0));
    let pipeline = controller
        .compile_route_definition(authed_def("idp-a", Arc::clone(&calls)))
        .expect("compile must succeed");

    let mut exchange = bearer_exchange("token-b");
    let carrier = mint_carrier("idp-b", &exchange).await;
    camel_auth::install_carrier(&mut exchange, &carrier);

    let result = pipeline.oneshot(exchange).await;
    match result {
        Err(CamelError::Unauthenticated(message)) => {
            assert!(
                message.contains("idp-a"),
                "denial must name the route provider: {message}"
            );
            assert!(
                message.contains("idp-b"),
                "denial must name the carrier provider: {message}"
            );
        }
        Err(other) => {
            panic!(
                "expected Unauthenticated provider-mismatch denial, got a different error: {other}"
            )
        }
        Ok(_) => panic!("a foreign provider's carrier must be denied"),
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "the recording step must not run on a denied dispatch"
    );
}

#[tokio::test]
async fn embedding_public_route_runs_without_carrier() {
    let controller = controller();
    let calls = Arc::new(AtomicUsize::new(0));
    let pipeline = controller
        .compile_route_definition(public_def(Arc::clone(&calls)))
        .expect("compile must succeed for a Public route");

    let result = pipeline.oneshot(Exchange::default()).await;
    assert!(
        result.is_ok(),
        "a Public route must run a carrier-less exchange: {result:?}"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "the route step must run exactly once"
    );
}

#[tokio::test]
async fn embedding_non_consumer_route_runs_without_carrier() {
    let controller = controller();
    let calls = Arc::new(AtomicUsize::new(0));
    let pipeline = controller
        .compile_route_definition(direct_def(Arc::clone(&calls)))
        .expect("compile must succeed for a non-consumer route");

    let result = pipeline.oneshot(Exchange::default()).await;
    assert!(
        result.is_ok(),
        "a non-consumer route must run a carrier-less exchange: {result:?}"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "the route step must run exactly once"
    );
}

#[tokio::test]
async fn embedding_authorized_denies_carrierless_before_policy() {
    let controller = controller();
    let evaluations = Arc::new(AtomicUsize::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let pipeline = controller
        .compile_route_definition(authorized_def(
            "idp-a",
            Arc::clone(&evaluations),
            Arc::clone(&calls),
        ))
        .expect("compile must succeed");

    let result = pipeline.oneshot(Exchange::default()).await;
    assert_dispatch_denied(result, "authorized/carrierless");
    assert_eq!(
        evaluations.load(Ordering::SeqCst),
        0,
        "the policy must not be evaluated after a dispatch denial"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "the recording step must not run on a denied dispatch"
    );
}

#[tokio::test]
async fn embedding_authorized_denies_foreign_carrier_before_policy() {
    let controller = controller();
    let evaluations = Arc::new(AtomicUsize::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let pipeline = controller
        .compile_route_definition(authorized_def(
            "idp-a",
            Arc::clone(&evaluations),
            Arc::clone(&calls),
        ))
        .expect("compile must succeed");

    let mut exchange = bearer_exchange("token-b");
    let carrier = mint_carrier("idp-b", &exchange).await;
    camel_auth::install_carrier(&mut exchange, &carrier);

    let result = pipeline.oneshot(exchange).await;
    match result {
        Err(CamelError::Unauthenticated(message)) => {
            assert!(
                message.contains("idp-a"),
                "denial must name the Authorized route provider: {message}"
            );
            assert!(
                message.contains("idp-b"),
                "denial must name the carrier provider: {message}"
            );
        }
        Err(other) => {
            panic!(
                "expected Unauthenticated provider-mismatch denial, got a different error: {other}"
            )
        }
        Ok(_) => panic!("a foreign provider's carrier must be denied on an Authorized route"),
    }
    assert_eq!(
        evaluations.load(Ordering::SeqCst),
        0,
        "the policy must not be evaluated after a dispatch denial"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "the recording step must not run on a denied dispatch"
    );
}

#[tokio::test]
async fn embedding_classification_failure_matches_staging() {
    let embed_controller = controller();
    let compile_err = embed_controller
        .compile_route_definition(invalid_def())
        .expect_err("embedding compile must reject the unresolvable declared provider");
    assert!(
        matches!(&compile_err, CamelError::RouteError(_)),
        "expected RouteError from embedding compile, got: {compile_err}"
    );

    let mut staging_controller = controller();
    let staging_err = staging_controller
        .add_route(invalid_def())
        .await
        .expect_err("managed staging must reject the same definition");
    assert!(
        matches!(&staging_err, CamelError::RouteError(_)),
        "expected RouteError from managed staging, got: {staging_err}"
    );

    assert_eq!(
        compile_err.to_string(),
        staging_err.to_string(),
        "embedding compile and managed staging must classify through the same classifier with the same message"
    );
}
