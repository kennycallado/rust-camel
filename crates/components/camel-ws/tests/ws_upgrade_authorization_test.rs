//! Upgrade-time authorization tests for the server-mode WS consumer
//! (`ws-upgrade-authorization`, Task 1.1).
//!
//! T1-T4 / G1-G3: an `Authorized` plan evaluates its own policy at upgrade
//! after authentication and before the protocol upgrade; a denied or
//! role-less principal is rejected 403 with no connection registered; an
//! `Authenticated` plan performs no policy evaluation; and admission order
//! holds: origin → authenticate (401/503) → authorize (403) → upgrade.

use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::extract::ws::Message as ServerWsMessage;
use camel_api::CamelError;
use camel_api::security_policy::{
    AccessMode, AuthContext, AuthPrincipal, AuthorizationDecision, Principal, RouteSecurityPlan,
    SecurityPolicy, TransportId,
};
use camel_auth::native_auth::{NativeCredential, NativeCredentialSecret, NativeCredentialStore};
use camel_auth::{
    CredentialSource, ProviderEntry, ProviderRegistry, RolePolicy, StaticTokenAuthenticator,
    TokenAuthenticator, read_carrier,
};
use camel_component_api::test_support::NoopRuntimeObservability;
use camel_component_api::{
    Body as CamelBody, Component, Consumer, ConsumerContext, Exchange, ExchangeEnvelope,
    Message as CamelMessage, NoOpComponentContext, ProducerContext, SecurityContext,
};
use camel_component_ws::{
    ServerRegistry, WsAppState, WsComponent, WsConnectionRegistry, WsConsumer, WsEndpointConfig,
    WsPathConfig, dispatch_handler,
};
use futures::{FutureExt, StreamExt};
use tokio::sync::{RwLock, mpsc};
use tokio_tungstenite::MaybeTlsStream;
use tokio_tungstenite::tungstenite::ClientRequestBuilder;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::protocol::Message as ClientMessage;
use tower::ServiceExt;

const PATH: &str = "/ws/authz";
const PROVIDER: &str = "idp-ws-authz";
const TOKEN_NO_ROLE: &str = "SENTINEL_AUTHZ_NOROLE";
const TOKEN_ROLE: &str = "SENTINEL_AUTHZ_OTRO";
const SUBJECT: &str = "svc-authz";
const ROUTE_ID: &str = "ws-authz-test-route";

fn principal_with_roles(roles: Vec<&str>) -> Principal {
    Principal {
        subject: SUBJECT.into(),
        issuer: "ws-authz-test".into(),
        audience: vec![],
        scopes: vec![],
        roles: roles.into_iter().map(str::to_string).collect(),
        claims: serde_json::Value::Null,
    }
}

fn provider_registry() -> Arc<ProviderRegistry> {
    let store = NativeCredentialStore::try_new(vec![
        NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: TOKEN_NO_ROLE.to_string().into(),
            },
            principal: principal_with_roles(vec![]),
        },
        NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: TOKEN_ROLE.to_string().into(),
            },
            principal: principal_with_roles(vec!["otro"]),
        },
    ])
    .unwrap();
    let registry = ProviderRegistry::new();
    registry.register(
        PROVIDER,
        ProviderEntry {
            authenticator: Arc::new(StaticTokenAuthenticator::new(store)),
            audience_binding: None,
        },
    );
    Arc::new(registry)
}

fn cookie_sources() -> Vec<CredentialSource> {
    vec![CredentialSource::Cookie {
        name: "session".into(),
    }]
}

fn authorized_plan_with(policy: Arc<dyn SecurityPolicy>) -> RouteSecurityPlan {
    RouteSecurityPlan {
        access_mode: AccessMode::Authorized(policy),
        provider_ref: Some(PROVIDER.into()),
        transport: TransportId::Ws,
        credential_sources: cookie_sources(),
        audience_binding: None,
    }
}

fn authorized_role_plan() -> RouteSecurityPlan {
    authorized_plan_with(Arc::new(RolePolicy::new(vec!["otro".into()], true)))
}

#[allow(dead_code)]
fn authorized_counting_plan(calls: Arc<AtomicUsize>) -> RouteSecurityPlan {
    authorized_plan_with(Arc::new(CountingPolicy { calls }))
}

fn authenticated_plan() -> RouteSecurityPlan {
    RouteSecurityPlan {
        access_mode: AccessMode::Authenticated,
        provider_ref: Some(PROVIDER.into()),
        transport: TransportId::Ws,
        credential_sources: cookie_sources(),
        audience_binding: None,
    }
}

fn public_plan() -> RouteSecurityPlan {
    RouteSecurityPlan {
        access_mode: AccessMode::Public,
        provider_ref: None,
        transport: TransportId::Ws,
        credential_sources: vec![],
        audience_binding: None,
    }
}

fn sec_ctx(
    plan: RouteSecurityPlan,
    providers: Arc<ProviderRegistry>,
    policy: Arc<dyn SecurityPolicy>,
) -> SecurityContext {
    SecurityContext::from_arc(policy)
        .with_plan(plan)
        .with_providers(providers)
}

fn plan_only_sec_ctx(plan: RouteSecurityPlan, providers: Arc<ProviderRegistry>) -> SecurityContext {
    SecurityContext::from_plan(plan).with_providers(providers)
}

struct CountingPolicy {
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl SecurityPolicy for CountingPolicy {
    async fn evaluate(
        &self,
        _exchange: &mut Exchange,
        _auth: &AuthContext<'_>,
    ) -> Result<AuthorizationDecision, CamelError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(AuthorizationDecision::Granted {
            principal: principal_with_roles(vec!["otro"]),
        })
    }
}

struct CountingProvider {
    calls: Arc<AtomicUsize>,
    principal: Principal,
}

#[async_trait]
impl TokenAuthenticator for CountingProvider {
    async fn authenticate_bearer(&self, _token: &str) -> Result<Principal, CamelError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.principal.clone())
    }
}

struct UnavailableProvider;

#[async_trait]
impl TokenAuthenticator for UnavailableProvider {
    async fn authenticate_bearer(&self, _token: &str) -> Result<Principal, CamelError> {
        Err(CamelError::AuthProviderUnavailable(
            "fixture: idp unreachable".into(),
        ))
    }
}

struct GatedAuthenticator {
    entered: mpsc::UnboundedSender<()>,
    release: Arc<tokio::sync::Semaphore>,
    principal: Principal,
}

#[async_trait]
impl TokenAuthenticator for GatedAuthenticator {
    async fn authenticate_bearer(&self, _token: &str) -> Result<Principal, CamelError> {
        let _ = self.entered.send(());
        let _permit = self
            .release
            .acquire()
            .await
            .expect("release semaphore open");
        Ok(self.principal.clone())
    }
}

fn ws_state_with(
    sec_ctx: SecurityContext,
    registry: Arc<WsConnectionRegistry>,
) -> (WsAppState, mpsc::Receiver<ExchangeEnvelope>) {
    let (tx, rx) = mpsc::channel::<ExchangeEnvelope>(16);
    let dispatch: Arc<RwLock<HashMap<String, mpsc::Sender<ExchangeEnvelope>>>> =
        Arc::new(RwLock::new([(PATH.to_string(), tx)].into_iter().collect()));
    let path_configs = Arc::new(dashmap::DashMap::new());
    path_configs.insert(
        PATH.to_string(),
        WsPathConfig {
            max_connections: 100,
            max_message_size: 65536,
            heartbeat_interval: Duration::ZERO,
            idle_timeout: Duration::ZERO,
            allow_origin: "*".into(),
        },
    );
    let path_policies = Arc::new(dashmap::DashMap::new());
    path_policies.insert(PATH.to_string(), sec_ctx);
    let registries = Arc::new(dashmap::DashMap::new());
    registries.insert(PATH.to_string(), registry);
    (
        WsAppState {
            dispatch,
            path_configs,
            path_policies,
            registries,
            server_error: Arc::new(AtomicBool::new(false)),
            runtime: Arc::new(NoopRuntimeObservability),
            route_id: ROUTE_ID.to_string(),
            in_flight: Arc::default(),
        },
        rx,
    )
}

struct CapturedAdmission {
    body_is_empty: bool,
    headers: HashMap<String, serde_json::Value>,
    carrier_subject: Option<String>,
}

struct DenyingShapePolicy {
    captured: Arc<Mutex<Option<CapturedAdmission>>>,
}

#[async_trait]
impl SecurityPolicy for DenyingShapePolicy {
    async fn evaluate(
        &self,
        exchange: &mut Exchange,
        _auth: &AuthContext<'_>,
    ) -> Result<AuthorizationDecision, CamelError> {
        let capture = CapturedAdmission {
            body_is_empty: matches!(exchange.input.body, CamelBody::Empty),
            headers: exchange.input.headers.clone(),
            carrier_subject: read_carrier(exchange).map(|c| c.principal().subject.clone()),
        };
        *self.captured.lock().expect("denial capture mutex poisoned") = Some(capture);
        if exchange.input.body.as_text() == Some("allow-fixture") {
            return Ok(AuthorizationDecision::Granted {
                principal: principal_with_roles(vec!["otro"]),
            });
        }
        Ok(AuthorizationDecision::Denied {
            reason: "denied by admission stub".into(),
            required: vec!["otro".into()],
            actual: vec![],
        })
    }
}

struct UnavailablePolicy;

#[async_trait]
impl SecurityPolicy for UnavailablePolicy {
    async fn evaluate(
        &self,
        _exchange: &mut Exchange,
        _auth: &AuthContext<'_>,
    ) -> Result<AuthorizationDecision, CamelError> {
        Err(CamelError::AuthProviderUnavailable(
            "fixture: policy backend unreachable".into(),
        ))
    }
}

struct StubAuth {
    principal: Principal,
}

impl AuthPrincipal for StubAuth {
    fn principal(&self) -> &Principal {
        &self.principal
    }

    fn provider_id(&self) -> &str {
        PROVIDER
    }
}

type ClientStream = tokio_tungstenite::WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

struct Harness {
    uri: String,
    consumer: WsConsumer,
    path_registry: Arc<WsConnectionRegistry>,
    _route_rx: mpsc::Receiver<ExchangeEnvelope>,
    _server_registry: Arc<ServerRegistry>,
}

async fn start_harness_with(
    mutate: impl FnOnce(&mut WsEndpointConfig),
    ctx: SecurityContext,
) -> Harness {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let uri = format!("ws://127.0.0.1:{port}{PATH}");
    let mut ep_cfg = WsEndpointConfig::from_uri(&uri).unwrap();
    mutate(&mut ep_cfg);
    let server_registry = Arc::new(ServerRegistry::new());
    let mut consumer = WsConsumer::with_server_registry(
        ep_cfg.server_config(),
        Arc::new(NoopRuntimeObservability),
        Arc::clone(&server_registry),
    );
    consumer.set_security_context(ctx);
    let (route_tx, route_rx) = mpsc::channel(16);
    let cctx = ConsumerContext::new(
        route_tx,
        tokio_util::sync::CancellationToken::new(),
        ROUTE_ID.to_string(),
    );
    consumer.start_with_listener(cctx, listener).await.unwrap();
    let (state, _h, _c) = server_registry
        .get_or_spawn(
            "127.0.0.1",
            port,
            None,
            Arc::new(NoopRuntimeObservability),
            ROUTE_ID.to_string(),
        )
        .await
        .unwrap();
    let path_registry = state
        .registries
        .get(PATH)
        .map(|e| Arc::clone(e.value()))
        .expect("path registry published");
    Harness {
        uri,
        consumer,
        path_registry,
        _route_rx: route_rx,
        _server_registry: server_registry,
    }
}

async fn start_harness(ctx: SecurityContext) -> Harness {
    start_harness_with(|_| {}, ctx).await
}

async fn connect_with(uri: &str, headers: &[(&str, &str)]) -> Result<(ClientStream, u16), u16> {
    let mut builder = ClientRequestBuilder::new(uri.parse().unwrap());
    for &(key, value) in headers {
        builder = builder.with_header(key, value);
    }
    let outcome = tokio::time::timeout(
        Duration::from_secs(2),
        tokio_tungstenite::connect_async(builder),
    )
    .await
    .expect("handshake finished in time");
    match outcome {
        Ok((stream, response)) => Ok((stream, response.status().as_u16())),
        Err(WsError::Http(response)) => Err(response.status().as_u16()),
        Err(e) => panic!("unexpected WS connect error: {e}"),
    }
}

async fn wait_registry_len(reg: &WsConnectionRegistry, expected: usize) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if reg.len() == expected {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("registry reached expected length");
}

async fn send_broadcast(uri: &str, text: &str) {
    let producer = WsComponent::new()
        .create_endpoint(uri, &NoOpComponentContext)
        .unwrap()
        .create_producer(
            Arc::new(NoopRuntimeObservability),
            &ProducerContext::default(),
        )
        .unwrap();
    let mut exchange = Exchange::new(CamelMessage::new(CamelBody::Text(text.to_string())));
    exchange
        .input
        .set_header("CamelWsSendToAll", serde_json::Value::Bool(true));
    tokio::time::timeout(Duration::from_secs(2), producer.oneshot(exchange))
        .await
        .expect("broadcast finished in time")
        .unwrap();
}

async fn recv_text(stream: &mut ClientStream) -> String {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match stream.next().await {
                Some(Ok(ClientMessage::Text(t))) => break t.to_string(),
                Some(Ok(ClientMessage::Ping(_))) | Some(Ok(ClientMessage::Pong(_))) => continue,
                Some(Ok(ClientMessage::Close(_))) => panic!("client closed before broadcast"),
                None => panic!("client stream ended"),
                Some(Err(e)) => panic!("client read error: {e}"),
                Some(Ok(_)) => continue,
            }
        }
    })
    .await
    .expect("broadcast received in time")
}

fn cookie_header(token: &str) -> String {
    format!("session={token}")
}

#[tokio::test]
async fn ws_authorized_request_dependent_policy_denies_403() {
    let captured = Arc::new(Mutex::new(None));
    let policy = Arc::new(DenyingShapePolicy {
        captured: Arc::clone(&captured),
    });
    assert!(
        !policy.is_request_independent(),
        "fixture must stay request-dependent"
    );
    let plan = authorized_plan_with(policy.clone());
    let ctx = sec_ctx(
        plan,
        provider_registry(),
        Arc::new(RolePolicy::new(vec!["otro".into()], true)),
    );
    let mut h = start_harness(ctx).await;
    let cookie = cookie_header(TOKEN_ROLE);
    match connect_with(
        &h.uri,
        &[
            ("Cookie", &cookie),
            ("X-Client-Choose", "resource=anything"),
        ],
    )
    .await
    {
        Err(status) => {
            assert_eq!(status, 403, "request-dependent denial must map to 403")
        }
        Ok((_stream, status)) => panic!("expected 403 rejection, got Ok({status})"),
    }
    assert_eq!(h.path_registry.len(), 0);
    let admission = captured
        .lock()
        .expect("denial capture mutex poisoned")
        .take()
        .expect("policy evaluate must have captured the admission");
    assert!(
        admission.body_is_empty,
        "upgrade evaluation must see an empty body"
    );
    assert_eq!(
        admission.headers.keys().cloned().collect::<HashSet<_>>(),
        HashSet::from([
            "CamelWsPath".to_string(),
            "CamelWsRemoteAddress".to_string(),
        ]),
        "upgrade headers must expose only path and remote address"
    );
    assert_eq!(
        admission.headers["CamelWsPath"],
        serde_json::Value::String(PATH.into())
    );
    assert!(
        admission.headers["CamelWsRemoteAddress"].is_string(),
        "remote address header must be a string"
    );
    assert_eq!(
        admission.carrier_subject,
        Some(SUBJECT.to_string()),
        "carrier must carry the authenticated subject"
    );
    let mut probe = Exchange::new(CamelMessage::new(CamelBody::Text("allow-fixture".into())));
    let stub = StubAuth {
        principal: principal_with_roles(vec!["otro"]),
    };
    let decision = policy
        .evaluate(
            &mut probe,
            &AuthContext {
                principal: &stub,
                transport: TransportId::Ws,
            },
        )
        .await
        .unwrap();
    assert!(
        matches!(decision, AuthorizationDecision::Granted { .. }),
        "fixture must grant for the nonempty fixture body"
    );
    h.consumer.stop().await.unwrap();
}

#[tokio::test]
async fn ws_authorized_policy_provider_unavailable_maps_503() {
    let plan = authorized_plan_with(Arc::new(UnavailablePolicy));
    let ctx = sec_ctx(
        plan,
        provider_registry(),
        Arc::new(RolePolicy::new(vec!["otro".into()], true)),
    );
    let mut h = start_harness(ctx).await;
    let cookie = cookie_header(TOKEN_ROLE);
    match connect_with(&h.uri, &[("Cookie", &cookie)]).await {
        Err(status) => assert_eq!(status, 503, "policy unavailability must map to 503"),
        Ok((_stream, status)) => panic!("expected 503 rejection, got Ok({status})"),
    }
    assert_eq!(h.path_registry.len(), 0);
    h.consumer.stop().await.unwrap();
}

#[tokio::test]
async fn ws_authorized_role_missing_rejected_403_no_broadcast() {
    let mut h = start_harness(plan_only_sec_ctx(
        authorized_role_plan(),
        provider_registry(),
    ))
    .await;
    let cookie = cookie_header(TOKEN_NO_ROLE);
    match connect_with(&h.uri, &[("Cookie", &cookie)]).await {
        Err(status) => assert_eq!(status, 403, "role-less principal must be rejected with 403"),
        Ok((_stream, status)) => panic!("expected 403 rejection, got Ok({status})"),
    }
    assert_eq!(
        h.path_registry.len(),
        0,
        "role-rejected client must not register"
    );
    send_broadcast(&h.uri, "authz-broadcast").await;
    assert_eq!(
        h.path_registry.len(),
        0,
        "broadcast must not create or reach a rejected connection"
    );
    h.consumer.stop().await.unwrap();
}

#[tokio::test]
async fn ws_authorized_role_present_upgrades_and_receives_broadcast() {
    let mut h = start_harness(plan_only_sec_ctx(
        authorized_role_plan(),
        provider_registry(),
    ))
    .await;
    let cookie = cookie_header(TOKEN_ROLE);
    let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
        .await
        .expect("role-bearing principal must upgrade");
    assert_eq!(status, 101, "expected 101 upgrade");
    wait_registry_len(&h.path_registry, 1).await;
    send_broadcast(&h.uri, "authz-broadcast").await;
    assert_eq!(recv_text(&mut client).await, "authz-broadcast");
    h.consumer.stop().await.unwrap();
}

#[tokio::test]
async fn ws_authorized_mixed_clients_broadcast_reaches_admitted_only() {
    let mut h = start_harness(plan_only_sec_ctx(
        authorized_role_plan(),
        provider_registry(),
    ))
    .await;
    let rejected_cookie = cookie_header(TOKEN_NO_ROLE);
    match connect_with(&h.uri, &[("Cookie", &rejected_cookie)]).await {
        Err(status) => assert_eq!(status, 403, "role-less client must be rejected 403"),
        Ok((_stream, status)) => panic!("expected 403 rejection, got Ok({status})"),
    }
    let admitted_cookie = cookie_header(TOKEN_ROLE);
    let (mut admitted, status) = connect_with(&h.uri, &[("Cookie", &admitted_cookie)])
        .await
        .expect("role-bearing client must upgrade");
    assert_eq!(status, 101, "expected 101 upgrade");
    wait_registry_len(&h.path_registry, 1).await;
    send_broadcast(&h.uri, "mixed-broadcast").await;
    assert_eq!(recv_text(&mut admitted).await, "mixed-broadcast");
    assert_eq!(h.path_registry.len(), 1);
    h.consumer.stop().await.unwrap();
}

#[tokio::test]
async fn ws_authenticated_plan_without_roles_still_upgrades() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut h = start_harness(sec_ctx(
        authenticated_plan(),
        provider_registry(),
        Arc::new(CountingPolicy {
            calls: Arc::clone(&calls),
        }),
    ))
    .await;
    let cookie = cookie_header(TOKEN_NO_ROLE);
    let (_stream, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
        .await
        .expect("Authenticated plan must upgrade without roles");
    assert_eq!(status, 101, "expected 101 upgrade");
    wait_registry_len(&h.path_registry, 1).await;
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "Authenticated plan must not evaluate a policy at upgrade"
    );
    h.consumer.stop().await.unwrap();
}

#[tokio::test]
async fn ws_authorized_plan_missing_providers_fails_closed_401() {
    let mut h = start_harness(SecurityContext::from_plan(authorized_role_plan())).await;
    let cookie = cookie_header(TOKEN_ROLE);
    match connect_with(&h.uri, &[("Cookie", &cookie)]).await {
        Err(status) => assert_eq!(
            status, 401,
            "non-Public plan without providers must fail closed with 401"
        ),
        Ok((_stream, status)) => panic!("expected 401 rejection, got Ok({status})"),
    }
    assert_eq!(
        h.path_registry.len(),
        0,
        "missing-providers rejection must not register a connection"
    );
    h.consumer.stop().await.unwrap();
}

#[tokio::test]
async fn ws_public_plan_missing_providers_still_upgrades() {
    let mut h = start_harness(SecurityContext::from_plan(public_plan())).await;
    let (_stream, status) = connect_with(&h.uri, &[])
        .await
        .expect("Public plan without providers must still upgrade");
    assert_eq!(status, 101, "expected 101 upgrade");
    wait_registry_len(&h.path_registry, 1).await;
    h.consumer.stop().await.unwrap();
}

#[tokio::test]
async fn ws_origin_rejected_before_authentication_and_policy() {
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let providers = ProviderRegistry::new();
    providers.register(
        PROVIDER,
        ProviderEntry {
            authenticator: Arc::new(CountingProvider {
                calls: Arc::clone(&provider_calls),
                principal: principal_with_roles(vec!["otro"]),
            }),
            audience_binding: None,
        },
    );
    let policy_calls = Arc::new(AtomicUsize::new(0));
    let counting = Arc::new(CountingPolicy {
        calls: Arc::clone(&policy_calls),
    });
    let plan = authorized_plan_with(counting.clone());
    let ctx = sec_ctx(plan, Arc::new(providers), counting);
    let mut h = start_harness_with(
        |cfg| cfg.allow_origin = "https://allowed.example".into(),
        ctx,
    )
    .await;
    let cookie = cookie_header(TOKEN_ROLE);
    match connect_with(
        &h.uri,
        &[("Origin", "http://evil.example"), ("Cookie", &cookie)],
    )
    .await
    {
        Err(status) => assert_eq!(status, 403, "disallowed origin must be rejected 403"),
        Ok((_stream, status)) => panic!("expected 403 rejection, got Ok({status})"),
    }
    assert_eq!(
        provider_calls.load(Ordering::SeqCst),
        0,
        "origin rejection must precede authentication"
    );
    assert_eq!(
        policy_calls.load(Ordering::SeqCst),
        0,
        "origin rejection must precede authorization policy evaluation"
    );
    assert_eq!(h.path_registry.len(), 0);
    h.consumer.stop().await.unwrap();
}

#[tokio::test]
async fn ws_authorized_missing_credential_rejected_401_no_policy_eval() {
    let policy_calls = Arc::new(AtomicUsize::new(0));
    let counting = Arc::new(CountingPolicy {
        calls: Arc::clone(&policy_calls),
    });
    let plan = authorized_plan_with(counting.clone());
    let ctx = sec_ctx(plan, provider_registry(), counting);
    let mut h = start_harness(ctx).await;
    match connect_with(&h.uri, &[]).await {
        Err(status) => assert_eq!(status, 401, "missing credential must be rejected 401"),
        Ok((_stream, status)) => panic!("expected 401 rejection, got Ok({status})"),
    }
    match connect_with(&h.uri, &[("Cookie", "session=SENTINEL_NOT_A_TOKEN")]).await {
        Err(status) => assert_eq!(status, 401, "invalid credential must be rejected 401"),
        Ok((_stream, status)) => panic!("expected 401 rejection, got Ok({status})"),
    }
    assert_eq!(
        policy_calls.load(Ordering::SeqCst),
        0,
        "credential rejection must precede authorization policy evaluation"
    );
    assert_eq!(h.path_registry.len(), 0);
    h.consumer.stop().await.unwrap();
}

#[tokio::test]
async fn ws_authorized_authenticate_unavailable_maps_503_no_policy_eval() {
    let providers = ProviderRegistry::new();
    providers.register(
        PROVIDER,
        ProviderEntry {
            authenticator: Arc::new(UnavailableProvider),
            audience_binding: None,
        },
    );
    let policy_calls = Arc::new(AtomicUsize::new(0));
    let counting = Arc::new(CountingPolicy {
        calls: Arc::clone(&policy_calls),
    });
    let plan = authorized_plan_with(counting.clone());
    let ctx = sec_ctx(plan, Arc::new(providers), counting);
    let mut h = start_harness(ctx).await;
    let cookie = cookie_header(TOKEN_ROLE);
    match connect_with(&h.uri, &[("Cookie", &cookie)]).await {
        Err(status) => assert_eq!(status, 503, "provider unavailability must map to 503"),
        Ok((_stream, status)) => panic!("expected 503 rejection, got Ok({status})"),
    }
    assert_eq!(
        policy_calls.load(Ordering::SeqCst),
        0,
        "provider unavailability must precede authorization policy evaluation"
    );
    assert_eq!(h.path_registry.len(), 0);
    h.consumer.stop().await.unwrap();
}

#[tokio::test]
async fn ws_stale_upgrade_does_not_register_into_replacement_binding() {
    let (entered_tx, mut entered_rx) = mpsc::unbounded_channel::<()>();
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let registry = ProviderRegistry::new();
    registry.register(
        PROVIDER,
        ProviderEntry {
            authenticator: Arc::new(GatedAuthenticator {
                entered: entered_tx,
                release: Arc::clone(&release),
                principal: principal_with_roles(vec!["otro"]),
            }),
            audience_binding: None,
        },
    );
    let gated_provider_registry = Arc::new(registry);

    let old_registry = Arc::new(WsConnectionRegistry::new());
    let (old_tx, _old_rx) = mpsc::channel::<ExchangeEnvelope>(16);
    let (state, _rx) = ws_state_with(
        sec_ctx(
            authorized_role_plan(),
            Arc::clone(&gated_provider_registry),
            Arc::new(RolePolicy::new(vec!["otro".into()], true)),
        ),
        Arc::clone(&old_registry),
    );
    let mut table = tokio::time::timeout(Duration::from_secs(2), state.dispatch.write())
        .await
        .expect("dispatch write guard available");
    table.insert(PATH.to_string(), old_tx);
    drop(table);

    let app = Router::new()
        .fallback(dispatch_handler)
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let builder =
        ClientRequestBuilder::new(format!("ws://127.0.0.1:{port}{PATH}").parse().unwrap())
            .with_header("Cookie", cookie_header(TOKEN_ROLE));
    let connect_task = tokio::spawn(async move { tokio_tungstenite::connect_async(builder).await });

    // Bounded wait until the upgrade has reached the authentication gate and
    // is paused inside `authenticate_bearer`.
    tokio::time::timeout(Duration::from_secs(2), entered_rx.recv())
        .await
        .expect("auth reached gate")
        .expect("entered signal");

    // Hold the test-only dispatch write guard while authentication is paused.
    let mut table = tokio::time::timeout(Duration::from_secs(2), state.dispatch.write())
        .await
        .expect("dispatch write guard available");

    // Release authentication while holding the guard; wait for the HTTP 101
    // admission response while the guard is still held.
    release.add_permits(1);
    let joined = tokio::time::timeout(Duration::from_secs(2), connect_task)
        .await
        .expect("connect finished")
        .expect("task join");
    let (mut stream, response) = joined.expect("upgrade handshake accepted");
    assert_eq!(response.status(), 101);

    // The replacement happens AFTER admission (HTTP 101), when the baseline's
    // read guard held across `kernel_authenticate().await` is already released.
    // Replace ALL FOUR binding entries (remove all, then insert in production
    // order — registry, config, path_policies, dispatch last) while STILL
    // holding the dispatch write guard.
    let new_registry = Arc::new(WsConnectionRegistry::new());
    let (new_tx, _new_rx) = mpsc::channel::<ExchangeEnvelope>(16);
    let new_config = WsPathConfig {
        max_connections: 7,
        max_message_size: 65536,
        heartbeat_interval: Duration::ZERO,
        idle_timeout: Duration::ZERO,
        allow_origin: "*".into(),
    };
    let new_policy_calls = Arc::new(AtomicUsize::new(0));
    let new_ctx = sec_ctx(
        authorized_counting_plan(Arc::clone(&new_policy_calls)),
        Arc::clone(&gated_provider_registry),
        Arc::new(RolePolicy::new(vec!["otro".into()], true)),
    );
    table.remove(PATH);
    state.path_configs.remove(PATH);
    state.path_policies.remove(PATH);
    state.registries.remove(PATH);
    state
        .registries
        .insert(PATH.to_string(), Arc::clone(&new_registry));
    state.path_configs.insert(PATH.to_string(), new_config);
    state.path_policies.insert(PATH.to_string(), new_ctx);
    table.insert(PATH.to_string(), new_tx);
    drop(table);

    // One bounded concurrent check that observes both socket closure and
    // replacement-registry population.
    let outcome = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let senders = new_registry.snapshot_senders();
            if !senders.is_empty() {
                for tx in senders {
                    let _ = tx.try_send(ServerWsMessage::Text("stale-broadcast".into()));
                }
                break Err(format!(
                    "stale upgrade registered in replacement registry: new_registry.len()={} old_registry.len()={}",
                    new_registry.len(),
                    old_registry.len()
                ));
            }
            match stream.next().now_or_never() {
                Some(Some(Ok(ClientMessage::Text(t)))) => {
                    break Err(format!(
                        "received replacement-registry broadcast text: {t}; new_registry.len()={} old_registry.len()={}",
                        new_registry.len(),
                        old_registry.len()
                    ));
                }
                Some(Some(Ok(ClientMessage::Close(_)))) | Some(None) => break Ok(()),
                Some(Some(Err(_))) => break Ok(()),
                Some(Some(Ok(_))) => continue,
                None => tokio::task::yield_now().await,
            }
        }
    })
    .await
    .unwrap_or_else(|_| Err("socket stayed open (no close within 2s)".to_string()));
    assert!(
        outcome.is_ok(),
        "stale upgrade must close and receive no broadcast: {outcome:?}; new_registry.len()={} old_registry.len()={}",
        new_registry.len(),
        old_registry.len()
    );
    assert_eq!(
        new_registry.len(),
        0,
        "stale upgrade must not register in the replacement registry (old_registry.len()={})",
        old_registry.len()
    );
    assert_eq!(
        old_registry.len(),
        0,
        "stale upgrade must not register in the old registry"
    );
    server_handle.abort();
}
