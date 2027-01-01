//! Connection-lifetime integration tests for the server-mode WS consumer
//! (`ws-connection-lifetime`, Task 1.1).
//!
//! Red-first lifetime suite: an expired `exp` claim, a `maxConnectionLifetimeMs`
//! bound, an already-expired admission, the no-registry fallback, and a
//! deadline firing while the route channel is blocked must all close with
//! 1008; a principal with no deadline keeps its connection open and receives
//! broadcasts.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use camel_api::CamelError;
use camel_api::InFlightGauge;
use camel_api::security_policy::{
    AccessMode, AudienceBinding, AuthContext, AuthorizationDecision, Principal, RouteSecurityPlan,
    SecurityPolicy, TransportId,
};
use camel_auth::native_auth::{NativeCredential, NativeCredentialSecret, NativeCredentialStore};
use camel_auth::token_authenticator::AuthnRequest;
use camel_auth::{
    CredentialSource, ProviderEntry, ProviderRegistry, RolePolicy, StaticTokenAuthenticator,
    TokenAuthenticator,
};
use camel_component_api::test_support::NoopRuntimeObservability;
use camel_component_api::{
    Body as CamelBody, Component, Consumer, ConsumerContext, Exchange, ExchangeEnvelope,
    HealthCheckRegistry, Message as CamelMessage, NoOpComponentContext, NoOpHealthCheckRegistry,
    ProducerContext, RuntimeObservability, SecurityContext,
};
use camel_component_ws::{
    ServerRegistry, WsAppState, WsComponent, WsConnectionRegistry, WsConsumer, WsEndpointConfig,
    WsPathConfig, dispatch_handler,
};
use futures::FutureExt;
use futures::SinkExt;
use futures::StreamExt;
use tokio::sync::RwLock;
use tokio::sync::mpsc;
use tokio_tungstenite::MaybeTlsStream;
use tokio_tungstenite::tungstenite::ClientRequestBuilder;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::protocol::Message as ClientMessage;
use tower::ServiceExt;
use tracing::Subscriber;
use tracing_subscriber::Layer;
use tracing_subscriber::layer::SubscriberExt;

const PATH: &str = "/ws/lifetime";
const PROVIDER: &str = "idp-ws-lifetime";
const TOKEN: &str = "SENTINEL_LIFETIME_TOKEN";
const TOKEN_NO_ROLE: &str = "SENTINEL_LIFETIME_NOROLE";
const TOKEN_ROLE: &str = "SENTINEL_LIFETIME_ROLE_OTRO";
const SUBJECT: &str = "svc-lifetime";
const ROUTE_ID: &str = "ws-lifetime-test-route";

fn principal_with_claims(claims: serde_json::Value) -> Principal {
    Principal {
        subject: SUBJECT.into(),
        issuer: "iss".into(),
        audience: vec!["api".into(), "web".into()],
        scopes: vec![],
        roles: vec![],
        claims,
    }
}

fn token_with_exp(exp: u64) -> Principal {
    principal_with_claims(serde_json::json!({"exp": exp}))
}

fn principal_with_role(role: &str) -> Principal {
    Principal {
        subject: SUBJECT.into(),
        issuer: "iss".into(),
        audience: vec!["api".into(), "web".into()],
        scopes: vec![],
        roles: vec![role.to_string()],
        claims: serde_json::Value::Null,
    }
}

fn static_provider_registry(token: &str, principal: Principal) -> Arc<ProviderRegistry> {
    let store = NativeCredentialStore::try_new(vec![NativeCredential {
        secret: NativeCredentialSecret::Plaintext {
            value: token.to_string().into(),
        },
        principal,
    }])
    .expect("credential store");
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

fn provider_registry_with_tokens() -> Arc<ProviderRegistry> {
    let store = NativeCredentialStore::try_new(vec![
        NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: TOKEN_NO_ROLE.to_string().into(),
            },
            principal: principal_with_claims(serde_json::Value::Null),
        },
        NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: TOKEN_ROLE.to_string().into(),
            },
            principal: principal_with_role("otro"),
        },
    ])
    .expect("credential store");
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

fn provider_registry_with_audience(
    token: &str,
    principal: Principal,
    audience_binding: Option<AudienceBinding>,
) -> Arc<ProviderRegistry> {
    let store = NativeCredentialStore::try_new(vec![NativeCredential {
        secret: NativeCredentialSecret::Plaintext {
            value: token.to_string().into(),
        },
        principal,
    }])
    .expect("credential store");
    let registry = ProviderRegistry::new();
    registry.register(
        PROVIDER,
        ProviderEntry {
            authenticator: Arc::new(StaticTokenAuthenticator::new(store)),
            audience_binding,
        },
    );
    Arc::new(registry)
}

fn provider_registry_with_extra_provider(
    extra: &str,
    token: &str,
    principal: Principal,
) -> Arc<ProviderRegistry> {
    let registry = ProviderRegistry::new();
    for name in [PROVIDER, extra] {
        let store = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: token.to_string().into(),
            },
            principal: principal.clone(),
        }])
        .expect("credential store");
        registry.register(
            name,
            ProviderEntry {
                authenticator: Arc::new(StaticTokenAuthenticator::new(store)),
                audience_binding: None,
            },
        );
    }
    Arc::new(registry)
}

fn audience(audiences: &[&str], issuers: &[&str]) -> AudienceBinding {
    AudienceBinding {
        audiences: audiences.iter().map(|s| (*s).to_string()).collect(),
        issuers: issuers.iter().map(|s| (*s).to_string()).collect(),
    }
}

fn native_store(token: &str, principal: Principal) -> NativeCredentialStore {
    NativeCredentialStore::try_new(vec![NativeCredential {
        secret: NativeCredentialSecret::Plaintext {
            value: token.to_string().into(),
        },
        principal,
    }])
    .expect("credential store")
}

fn authenticated_plan() -> RouteSecurityPlan {
    RouteSecurityPlan {
        access_mode: AccessMode::Authenticated,
        provider_ref: Some(PROVIDER.into()),
        transport: TransportId::Ws,
        credential_sources: vec![CredentialSource::Cookie {
            name: "session".into(),
        }],
        audience_binding: None,
    }
}

fn plan_with_provider(provider: &str, audience: Option<AudienceBinding>) -> RouteSecurityPlan {
    RouteSecurityPlan {
        access_mode: AccessMode::Authenticated,
        provider_ref: Some(provider.into()),
        transport: TransportId::Ws,
        credential_sources: vec![CredentialSource::Cookie {
            name: "session".into(),
        }],
        audience_binding: audience,
    }
}

fn gated_provider_registry(
    provider: &str,
    authenticator: Arc<dyn TokenAuthenticator>,
    audience: Option<AudienceBinding>,
) -> Arc<ProviderRegistry> {
    let registry = ProviderRegistry::new();
    registry.register(
        provider,
        ProviderEntry {
            authenticator,
            audience_binding: audience,
        },
    );
    Arc::new(registry)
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

fn authorized_plan_with(policy: Arc<dyn SecurityPolicy>) -> RouteSecurityPlan {
    RouteSecurityPlan {
        access_mode: AccessMode::Authorized(policy),
        provider_ref: Some(PROVIDER.into()),
        transport: TransportId::Ws,
        credential_sources: vec![CredentialSource::Cookie {
            name: "session".into(),
        }],
        audience_binding: None,
    }
}

fn authorized_role_policy(required: &[&str]) -> RolePolicy {
    RolePolicy::new(required.iter().map(|s| (*s).to_string()).collect(), true)
}

fn authorized_role_plan(required: &[&str]) -> RouteSecurityPlan {
    authorized_plan_with(Arc::new(authorized_role_policy(required)))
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

fn unix_now_secs() -> u64 {
    camel_api::clock::wall_now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

type ClientStream = tokio_tungstenite::WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

struct Harness {
    uri: String,
    consumer: WsConsumer,
    path_registry: Arc<WsConnectionRegistry>,
    state: WsAppState,
    route_rx: mpsc::Receiver<ExchangeEnvelope>,
    _server_registry: Arc<ServerRegistry>,
}

async fn start_harness_with_runtime(
    uri_suffix: &str,
    mutate: impl FnOnce(&mut WsEndpointConfig),
    ctx: SecurityContext,
    runtime: Arc<dyn RuntimeObservability>,
) -> Harness {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let uri = format!("ws://127.0.0.1:{port}{PATH}{uri_suffix}");
    let mut ep_cfg = WsEndpointConfig::from_uri(&uri).unwrap();
    mutate(&mut ep_cfg);
    let server_registry = Arc::new(ServerRegistry::new());
    let mut consumer = WsConsumer::with_server_registry(
        ep_cfg.server_config(),
        Arc::clone(&runtime),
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
        .get_or_spawn("127.0.0.1", port, None, runtime, ROUTE_ID.to_string())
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
        state,
        route_rx,
        _server_registry: server_registry,
    }
}

async fn start_harness_with(
    uri_suffix: &str,
    mutate: impl FnOnce(&mut WsEndpointConfig),
    ctx: SecurityContext,
) -> Harness {
    start_harness_with_runtime(uri_suffix, mutate, ctx, Arc::new(NoopRuntimeObservability)).await
}

async fn start_harness(uri_suffix: &str, ctx: SecurityContext) -> Harness {
    start_harness_with(uri_suffix, |_| {}, ctx).await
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

async fn wait_registry_len_paused(reg: &WsConnectionRegistry, expected: usize) {
    for _ in 0..10_000 {
        if reg.len() == expected {
            return;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        reg.len(),
        expected,
        "registry length did not become {expected} under paused time"
    );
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

async fn recv_close(stream: &mut ClientStream) -> u16 {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match stream.next().await {
                Some(Ok(ClientMessage::Close(frame))) => {
                    break frame.map(|f| u16::from(f.code)).unwrap_or(1005);
                }
                Some(Ok(ClientMessage::Ping(_))) | Some(Ok(ClientMessage::Pong(_))) => continue,
                Some(Ok(ClientMessage::Frame(_))) => continue,
                Some(Ok(ClientMessage::Text(t))) => {
                    panic!("unexpected text before close frame: {t}")
                }
                Some(Ok(ClientMessage::Binary(_))) => {
                    panic!("unexpected binary before close frame")
                }
                Some(Err(e)) => panic!("client read error while waiting for close: {e}"),
                None => panic!("client stream ended before close frame"),
            }
        }
    })
    .await
    .expect("close frame received in time")
}

/// Poll a client stream without awaiting for a close frame. Panics on
/// unexpected frames or stream end so a broken connection cannot look open.
fn poll_close_code(stream: &mut ClientStream) -> Option<u16> {
    loop {
        match stream.next().now_or_never() {
            None => return None,
            Some(Some(Ok(ClientMessage::Close(frame)))) => {
                return Some(frame.map(|f| u16::from(f.code)).unwrap_or(1005));
            }
            Some(Some(Ok(ClientMessage::Ping(_))))
            | Some(Some(Ok(ClientMessage::Pong(_))))
            | Some(Some(Ok(ClientMessage::Frame(_)))) => continue,
            Some(Some(Ok(ClientMessage::Text(t)))) => {
                panic!("unexpected text while polling for close: {t}")
            }
            Some(Some(Ok(ClientMessage::Binary(_)))) => {
                panic!("unexpected binary while polling for close")
            }
            Some(Some(Err(e))) => panic!("client read error while polling for close: {e}"),
            Some(None) => panic!("client stream ended before close frame"),
        }
    }
}

/// Yield under paused time until a close frame is observed or the polling
/// budget is spent; a close before the expected point fails loudly.
async fn assert_socket_open_paused(stream: &mut ClientStream, context: &str) {
    for _ in 0..100 {
        if let Some(code) = poll_close_code(stream) {
            panic!("socket closed with {code} {context}");
        }
        tokio::task::yield_now().await;
    }
}

async fn recv_close_watch_len(
    stream: &mut ClientStream,
    reg: &WsConnectionRegistry,
) -> (u16, usize) {
    tokio::time::timeout(Duration::from_secs(2), async {
        let mut max_len = reg.len();
        loop {
            max_len = max_len.max(reg.len());
            match stream.next().now_or_never() {
                Some(Some(Ok(ClientMessage::Close(frame)))) => {
                    let code = frame.map(|f| u16::from(f.code)).unwrap_or(1005);
                    return (code, max_len.max(reg.len()));
                }
                Some(Some(Ok(ClientMessage::Ping(_)))) | Some(Some(Ok(ClientMessage::Pong(_)))) => {
                    continue;
                }
                Some(Some(Ok(ClientMessage::Frame(_)))) => continue,
                Some(Some(Ok(ClientMessage::Text(t)))) => {
                    panic!("unexpected text before close frame: {t}")
                }
                Some(Some(Ok(ClientMessage::Binary(_)))) => {
                    panic!("unexpected binary before close frame")
                }
                Some(Some(Err(e))) => panic!("client read error while waiting for close: {e}"),
                Some(None) => panic!("client stream ended before close frame"),
                None => tokio::task::yield_now().await,
            }
        }
    })
    .await
    .expect("close frame received in time")
}

fn cookie_header(token: &str) -> String {
    format!("session={token}")
}

fn real_time_watchdog() -> tokio::sync::oneshot::Receiver<()> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(15)); // allow-test-sleep: real-time watchdog independent of paused tokio clock
        let _ = tx.send(());
    });
    rx
}

async fn run_bounded(fut: impl Future<Output = ()>) {
    let mut watchdog_rx = real_time_watchdog();
    tokio::select! {
        _ = &mut watchdog_rx => panic!("connection test wall-clock timeout"),
        res = tokio::time::timeout(Duration::from_secs(180), fut) => {
            res.expect("connection test virtual timeout")
        }
    }
}

struct GatedTokenAuthenticator {
    entered: mpsc::UnboundedSender<()>,
    release: Arc<tokio::sync::Semaphore>,
    principal: Principal,
}

#[async_trait]
impl TokenAuthenticator for GatedTokenAuthenticator {
    async fn authenticate_bearer(&self, _token: &str) -> Result<Principal, CamelError> {
        let _ = self.entered.send(());
        let _permit = self
            .release
            .acquire()
            .await
            .expect("release semaphore open");
        Ok(self.principal.clone())
    }

    async fn authenticate(&self, req: AuthnRequest<'_>) -> Result<Principal, CamelError> {
        let principal = self.authenticate_bearer(req.token).await?;
        if !req.accepted_issuers.is_empty()
            && !req
                .accepted_issuers
                .iter()
                .any(|issuer| issuer == &principal.issuer)
        {
            return Err(CamelError::Unauthenticated(format!(
                "token issuer {:?} not in accepted set",
                principal.issuer
            )));
        }
        if !req.audiences.is_empty()
            && !principal
                .audience
                .iter()
                .any(|audience| req.audiences.contains(audience))
        {
            return Err(CamelError::Unauthenticated(format!(
                "token audience {:?} not in accepted set",
                principal.audience
            )));
        }
        Ok(principal)
    }
}

struct SignallingPolicy {
    tag: String,
    evaluated: mpsc::UnboundedSender<(String, AuthorizationDecision)>,
    inner: Arc<dyn SecurityPolicy>,
}

#[async_trait]
impl SecurityPolicy for SignallingPolicy {
    async fn evaluate(
        &self,
        exchange: &mut Exchange,
        auth: &AuthContext<'_>,
    ) -> Result<AuthorizationDecision, CamelError> {
        let result = self.inner.evaluate(exchange, auth).await;
        if let Ok(decision) = &result {
            let _ = self.evaluated.send((self.tag.clone(), decision.clone()));
        }
        result
    }
}

struct ContentPolicy;

#[async_trait]
impl SecurityPolicy for ContentPolicy {
    async fn evaluate(
        &self,
        exchange: &mut Exchange,
        auth: &AuthContext<'_>,
    ) -> Result<AuthorizationDecision, CamelError> {
        if exchange
            .input
            .body
            .as_text()
            .is_some_and(|text| !text.is_empty())
        {
            Ok(AuthorizationDecision::Denied {
                reason: "non-empty frame body denied by content policy".into(),
                required: vec!["empty body".into()],
                actual: vec![],
            })
        } else {
            Ok(AuthorizationDecision::Granted {
                principal: auth.principal.principal().clone(),
            })
        }
    }
}

struct GatedPolicy {
    tag: String,
    entered: mpsc::UnboundedSender<String>,
    release: Arc<tokio::sync::Semaphore>,
    decision: AuthorizationDecision,
}

#[async_trait]
impl SecurityPolicy for GatedPolicy {
    async fn evaluate(
        &self,
        _exchange: &mut Exchange,
        _auth: &AuthContext<'_>,
    ) -> Result<AuthorizationDecision, CamelError> {
        let _ = self.entered.send(self.tag.clone());
        let _permit = self
            .release
            .acquire()
            .await
            .expect("release semaphore open");
        Ok(self.decision.clone())
    }
}

struct FlipPolicy {
    allow: Arc<AtomicBool>,
    evaluated: mpsc::UnboundedSender<bool>,
}

#[async_trait]
impl SecurityPolicy for FlipPolicy {
    async fn evaluate(
        &self,
        _exchange: &mut Exchange,
        auth: &AuthContext<'_>,
    ) -> Result<AuthorizationDecision, CamelError> {
        let allowed = self.allow.load(Ordering::SeqCst);
        let _ = self.evaluated.send(allowed);
        if allowed {
            Ok(AuthorizationDecision::Granted {
                principal: auth.principal.principal().clone(),
            })
        } else {
            Ok(AuthorizationDecision::Denied {
                reason: "flip policy denied".into(),
                required: vec![],
                actual: vec![],
            })
        }
    }
}

struct RecordingMetrics {
    errors: Arc<Mutex<Vec<(String, String)>>>,
}

impl camel_api::MetricsCollector for RecordingMetrics {
    fn record_exchange_duration(&self, _route_id: &str, _duration: Duration) {}
    fn increment_errors(&self, route_id: &str, error_type: &str) {
        self.errors
            .lock()
            .expect("recording metrics lock")
            .push((route_id.to_string(), error_type.to_string()));
    }
    fn increment_exchanges(&self, _route_id: &str) {}
    fn set_queue_depth(&self, _queue: &str, _depth: usize) {}
    fn record_circuit_breaker_change(&self, _route_id: &str, _from: &str, _to: &str) {}
}

struct RecordingRuntime {
    metrics: Arc<RecordingMetrics>,
}

impl RuntimeObservability for RecordingRuntime {
    fn metrics(&self) -> Arc<dyn camel_api::MetricsCollector> {
        let collector: Arc<dyn camel_api::MetricsCollector> = self.metrics.clone();
        collector
    }
    fn health(&self) -> Arc<dyn HealthCheckRegistry> {
        Arc::new(NoOpHealthCheckRegistry)
    }
}

struct EventCaptureLayer {
    events: Arc<Mutex<Vec<String>>>,
}

impl<S: Subscriber> Layer<S> for EventCaptureLayer {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut buf = format!("{} ", event.metadata().level());
        let mut visitor = EventCaptureVisitor { fields: &mut buf };
        event.record(&mut visitor);
        if let Ok(mut events) = self.events.lock() {
            events.push(buf);
        }
    }
}

struct EventCaptureVisitor<'a> {
    fields: &'a mut String,
}

impl EventCaptureVisitor<'_> {
    fn record_field(&mut self, name: &str, value: &str) {
        write!(self.fields, " {name}={value}").ok();
    }
}

impl tracing::field::Visit for EventCaptureVisitor<'_> {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.record_field(field.name(), value);
    }
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.record_field(field.name(), &format!("{value:?}"));
    }
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.record_field(field.name(), &value.to_string());
    }
}

/// Extract a captured tracing event field's value up to the next whitespace
/// separator. Returns `None` when the field is absent.
fn captured_event_field<'a>(event: &'a str, name: &str) -> Option<&'a str> {
    let marker = format!(" {name}=");
    event
        .split_once(marker.as_str())
        .map(|(_, rest)| rest.split(' ').next().unwrap_or(""))
}

async fn remove_policy(state: &WsAppState, path: &str) {
    let guard = tokio::time::timeout(Duration::from_secs(2), state.dispatch.write())
        .await
        .expect("dispatch write guard available");
    state.path_policies.remove(path);
    drop(guard);
}

async fn swap_policy(state: &WsAppState, path: &str, ctx: SecurityContext) -> bool {
    state.publish_path_policy(path, ctx).await
}

async fn advance_paused(duration: Duration) {
    tokio::time::advance(duration).await;
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
}

fn granted_otro_decision() -> AuthorizationDecision {
    AuthorizationDecision::Granted {
        principal: principal_with_role("otro"),
    }
}

fn gated_ctx(
    tag: &str,
    entered: mpsc::UnboundedSender<String>,
    release: Arc<tokio::sync::Semaphore>,
    decision: AuthorizationDecision,
    providers: &Arc<ProviderRegistry>,
) -> SecurityContext {
    let policy: Arc<dyn SecurityPolicy> = Arc::new(GatedPolicy {
        tag: tag.to_string(),
        entered,
        release,
        decision,
    });
    sec_ctx(
        authorized_plan_with(Arc::clone(&policy)),
        Arc::clone(providers),
        policy,
    )
}

/// Advance paused time in `step` increments, yielding, until `rx` yields a
/// message matching `expected`, or panic after `max_steps`. Returns the total
/// advanced duration.
async fn wait_entered_paused(
    rx: &mut mpsc::UnboundedReceiver<String>,
    expected: &str,
    max_steps: usize,
    step: Duration,
) -> Duration {
    let mut elapsed = Duration::ZERO;
    for _ in 0..max_steps {
        advance_paused(step).await;
        elapsed += step;
        while let Ok(tag) = rx.try_recv() {
            if tag == expected {
                return elapsed;
            }
        }
    }
    panic!("gated policy '{expected}' was not entered within {max_steps} paused steps");
}

/// Poll the client stream for a close frame over at most `yields` paused
/// yields. Returns the close code when observed.
async fn poll_close_code_paused(client: &mut ClientStream, yields: usize) -> Option<u16> {
    for _ in 0..yields {
        if let Some(code) = poll_close_code(client) {
            return Some(code);
        }
        tokio::task::yield_now().await;
    }
    None
}

/// Manual legacy-style state: a dispatch entry and an unmanaged connection
/// registry with no `path_policies` entry ever published.
fn legacy_state_with_registry() -> (
    WsAppState,
    Arc<WsConnectionRegistry>,
    mpsc::Receiver<ExchangeEnvelope>,
) {
    let registry = Arc::new(WsConnectionRegistry::new());
    let (env_tx, route_rx) = mpsc::channel::<ExchangeEnvelope>(16);
    let dispatch: Arc<RwLock<HashMap<String, mpsc::Sender<ExchangeEnvelope>>>> = Arc::new(
        RwLock::new([(PATH.to_string(), env_tx)].into_iter().collect()),
    );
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
    let registries = Arc::new(dashmap::DashMap::new());
    registries.insert(PATH.to_string(), Arc::clone(&registry));
    let state = WsAppState {
        dispatch,
        path_configs,
        path_policies,
        registries,
        server_error: Arc::new(AtomicBool::new(false)),
        runtime: Arc::new(NoopRuntimeObservability),
        route_id: ROUTE_ID.to_string(),
        in_flight: Arc::default(),
    };
    (state, registry, route_rx)
}

async fn serve_state(state: &WsAppState) -> (String, tokio::task::JoinHandle<()>) {
    let app = Router::new()
        .fallback(dispatch_handler)
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("ws://127.0.0.1:{port}{PATH}"), server_handle)
}

#[tokio::test]
async fn ws_exp_deadline_closes_1008_and_removes_registry() {
    run_bounded(async {
        let ctx = SecurityContext::from_plan(authenticated_plan()).with_providers(
            static_provider_registry(TOKEN, token_with_exp(unix_now_secs() + 30)),
        );
        let mut h = start_harness("", ctx).await;
        let cookie = cookie_header(TOKEN);
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("exp-bearing principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(31)).await;
        wait_registry_len_paused(&h.path_registry, 0).await;
        tokio::time::resume();

        assert_eq!(
            recv_close(&mut client).await,
            1008,
            "exp deadline must close with policy violation 1008"
        );
        assert_eq!(h.path_registry.len(), 0, "registry entry must be removed");
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_max_connection_lifetime_closes_1008_before_exp() {
    run_bounded(async {
        let ctx = SecurityContext::from_plan(authenticated_plan()).with_providers(
            static_provider_registry(TOKEN, token_with_exp(unix_now_secs() + 600)),
        );
        let mut h = start_harness("?maxConnectionLifetimeMs=1000", ctx).await;
        let cookie = cookie_header(TOKEN);
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();
        tokio::time::advance(Duration::from_millis(1100)).await;
        wait_registry_len_paused(&h.path_registry, 0).await;
        tokio::time::resume();

        assert_eq!(
            recv_close(&mut client).await,
            1008,
            "max lifetime must close with policy violation 1008"
        );
        assert_eq!(h.path_registry.len(), 0, "registry entry must be removed");
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_no_deadline_keeps_connection_open() {
    run_bounded(async {
        let ctx = SecurityContext::from_plan(authenticated_plan()).with_providers(
            static_provider_registry(TOKEN, principal_with_claims(serde_json::Value::Null)),
        );
        let mut h = start_harness("", ctx).await;
        let cookie = cookie_header(TOKEN);
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(60)).await;
        wait_registry_len_paused(&h.path_registry, 1).await;
        tokio::time::resume();

        send_broadcast(&h.uri, "still-open").await;
        assert_eq!(recv_text(&mut client).await, "still-open");
        assert_eq!(
            h.path_registry.len(),
            1,
            "no-deadline connection must stay registered"
        );
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_already_expired_admission_not_registered_and_closes_1008() {
    run_bounded(async {
        let ctx = SecurityContext::from_plan(authenticated_plan()).with_providers(
            static_provider_registry(TOKEN, token_with_exp(unix_now_secs().saturating_sub(5))),
        );
        let mut h = start_harness("", ctx).await;
        let cookie = cookie_header(TOKEN);
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("already-expired admission must still upgrade");
        assert_eq!(status, 101, "already-expired admission must return 101");
        let (code, max_len) = recv_close_watch_len(&mut client, &h.path_registry).await;
        assert_eq!(code, 1008, "already-expired connection must close 1008");
        assert_eq!(
            max_len, 0,
            "already-expired admission must never be inserted into the registry"
        );
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_exp_deadline_without_registry_closes_1008() {
    run_bounded(async {
        let ctx = SecurityContext::from_plan(authenticated_plan()).with_providers(
            static_provider_registry(TOKEN, token_with_exp(unix_now_secs() + 30)),
        );
        let (env_tx, mut route_rx) = mpsc::channel::<ExchangeEnvelope>(16);
        let dispatch: Arc<RwLock<HashMap<String, mpsc::Sender<ExchangeEnvelope>>>> = Arc::new(
            RwLock::new([(PATH.to_string(), env_tx)].into_iter().collect()),
        );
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
        path_policies.insert(PATH.to_string(), ctx);
        let registries: Arc<dashmap::DashMap<String, Arc<WsConnectionRegistry>>> =
            Arc::new(dashmap::DashMap::new());
        let state = WsAppState {
            dispatch,
            path_configs,
            path_policies,
            registries,
            server_error: Arc::new(AtomicBool::new(false)),
            runtime: Arc::new(NoopRuntimeObservability),
            route_id: ROUTE_ID.to_string(),
            in_flight: Arc::default(),
        };
        let app = Router::new().fallback(dispatch_handler).with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server_handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let uri = format!("ws://127.0.0.1:{port}{PATH}");
        let cookie = cookie_header(TOKEN);
        let (mut client, status) = connect_with(&uri, &[("Cookie", &cookie)])
            .await
            .expect("principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        tokio::time::timeout(
            Duration::from_secs(2),
            client.send(ClientMessage::Text("readiness-frame".into())),
        )
        .await
        .expect("client frame sent in time")
        .expect("client frame send ok");
        tokio::time::timeout(Duration::from_secs(2), route_rx.recv())
            .await
            .expect("readiness frame delivered in time")
            .expect("dispatch channel open");

        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(31)).await;
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        tokio::time::resume();

        assert_eq!(
            recv_close(&mut client).await,
            1008,
            "no-registry fallback deadline must still close 1008"
        );
        server_handle.abort();
    })
    .await;
}

#[tokio::test]
async fn ws_exp_deadline_fires_while_route_channel_blocked() {
    run_bounded(async {
        let ctx = SecurityContext::from_plan(authenticated_plan()).with_providers(
            static_provider_registry(TOKEN, token_with_exp(unix_now_secs() + 30)),
        );
        let (env_tx, _env_rx) = mpsc::channel::<ExchangeEnvelope>(1);
        let seed = ExchangeEnvelope {
            exchange: Exchange::new(CamelMessage::new(CamelBody::Text("seed".into()))),
            reply_tx: None,
            in_flight_claim: None,
        };
        env_tx.try_send(seed).expect("dispatch channel prefill");
        let dispatch: Arc<RwLock<HashMap<String, mpsc::Sender<ExchangeEnvelope>>>> = Arc::new(
            RwLock::new([(PATH.to_string(), env_tx)].into_iter().collect()),
        );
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
        path_policies.insert(PATH.to_string(), ctx);
        let registry = Arc::new(WsConnectionRegistry::new());
        let registries = Arc::new(dashmap::DashMap::new());
        registries.insert(PATH.to_string(), Arc::clone(&registry));
        let state = WsAppState {
            dispatch,
            path_configs,
            path_policies,
            registries,
            server_error: Arc::new(AtomicBool::new(false)),
            runtime: Arc::new(NoopRuntimeObservability),
            route_id: ROUTE_ID.to_string(),
            in_flight: Arc::default(),
        };
        let counter = Arc::new(InFlightGauge::new());
        let _ = state.in_flight.set(Arc::clone(&counter));
        let app = Router::new()
            .fallback(dispatch_handler)
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server_handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let uri = format!("ws://127.0.0.1:{port}{PATH}");
        let cookie = cookie_header(TOKEN);
        let (mut client, status) = connect_with(&uri, &[("Cookie", &cookie)])
            .await
            .expect("principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&registry, 1).await;

        tokio::time::timeout(
            Duration::from_secs(2),
            client.send(ClientMessage::Text("blocked-frame".into())),
        )
        .await
        .expect("client frame sent in time")
        .expect("client frame send ok");
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if counter.total() == 1 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("in-flight claim attached after frame send");

        let dispatch_sender = {
            let table = tokio::time::timeout(Duration::from_secs(2), state.dispatch.read())
                .await
                .expect("dispatch read guard available");
            table.get(PATH).expect("dispatch entry present").clone()
        };
        assert_eq!(
            dispatch_sender.capacity(),
            0,
            "dispatch channel must remain full while the handler is parked"
        );

        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(31)).await;
        wait_registry_len_paused(&registry, 0).await;
        tokio::time::resume();

        assert_eq!(
            recv_close(&mut client).await,
            1008,
            "deadline must fire while the route channel is blocked"
        );
        assert_eq!(
            counter.total(),
            0,
            "dropping the pending dispatch send future must release its in-flight claim"
        );
        server_handle.abort();
    })
    .await;
}

#[tokio::test]
async fn ws_policy_swap_to_stricter_role_closes_1008() {
    run_bounded(async {
        let providers = provider_registry_with_tokens();
        let mut h = start_harness(
            "",
            sec_ctx(
                authorized_role_plan(&["otro"]),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let cookie = cookie_header(TOKEN_ROLE);
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("role-bearing principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        let (signal_tx, mut signal_rx) =
            mpsc::unbounded_channel::<(String, AuthorizationDecision)>();

        tokio::time::pause();
        assert!(
            swap_policy(
                &h.state,
                PATH,
                sec_ctx(
                    authorized_plan_with(Arc::new(SignallingPolicy {
                        tag: "align".into(),
                        evaluated: signal_tx.clone(),
                        inner: Arc::new(authorized_role_policy(&["otro"])),
                    })),
                    Arc::clone(&providers),
                    Arc::new(authorized_role_policy(&["otro"])),
                ),
            )
            .await,
            "align policy swap must publish"
        );

        // Anchor the tick boundary: advance in 100 ms steps until the real
        // RolePolicy behind the signalling wrapper evaluates Granted (T0).
        let mut aligned = false;
        for _ in 0..30 {
            tokio::time::advance(Duration::from_millis(100)).await;
            while let Ok((tag, decision)) = signal_rx.try_recv() {
                if tag == "align" && matches!(decision, AuthorizationDecision::Granted { .. }) {
                    aligned = true;
                }
            }
            if aligned {
                break;
            }
        }
        assert!(
            aligned,
            "equivalent signalling policy must be evaluated on the re-check tick"
        );
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }

        // Immediately swap to a stricter plan whose real RolePolicy requires
        // a role the token's principal does not hold.
        assert!(
            swap_policy(
                &h.state,
                PATH,
                sec_ctx(
                    authorized_plan_with(Arc::new(SignallingPolicy {
                        tag: "deny".into(),
                        evaluated: signal_tx,
                        inner: Arc::new(authorized_role_policy(&["admin"])),
                    })),
                    Arc::clone(&providers),
                    Arc::new(authorized_role_policy(&["admin"])),
                ),
            )
            .await,
            "stricter policy swap must publish"
        );

        // ONE deadline anchored at T0 covers the whole revocation episode:
        // deny signal, registry removal, and client close code 1008.
        const EPISODE_DEADLINE: Duration = Duration::from_millis(1500);
        let mut elapsed = Duration::ZERO;

        // Through T0 + 500 ms the connection stays open and no deny
        // evaluation has run yet. At each paused instant yield/poll ALL
        // observations first, then drain signals so a denial emitted during
        // those yields cannot escape the check.
        for _ in 0..5 {
            advance_paused(Duration::from_millis(100)).await;
            elapsed += Duration::from_millis(100);
            wait_registry_len_paused(&h.path_registry, 1).await;
            assert_socket_open_paused(&mut client, "through T0 + 500 ms").await;
            while let Ok((tag, decision)) = signal_rx.try_recv() {
                assert!(
                    tag != "deny",
                    "deny policy must not be evaluated before the next tick: {decision:?}"
                );
            }
        }

        // Keep stepping paused time until the Denied signal, registry removal,
        // AND close 1008 are all observed, all before the T0 + 1.5 s deadline.
        // Time is not resumed before observing close, and nothing observed
        // after the deadline is accepted.
        let mut deny_decision = None;
        let mut close_code = None;
        while elapsed < EPISODE_DEADLINE
            && (deny_decision.is_none() || !h.path_registry.is_empty() || close_code.is_none())
        {
            advance_paused(Duration::from_millis(100)).await;
            elapsed += Duration::from_millis(100);
            if close_code.is_none() {
                for _ in 0..100 {
                    close_code = poll_close_code(&mut client);
                    if close_code.is_some() {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            }
            while let Ok((tag, decision)) = signal_rx.try_recv() {
                if tag == "deny" {
                    deny_decision = Some(decision);
                }
            }
        }

        let deny_decision =
            deny_decision.expect("stricter policy must be evaluated and deny before T0 + 1.5 s");
        assert!(
            matches!(deny_decision, AuthorizationDecision::Denied { .. }),
            "real RolePolicy must deny the missing admin role: {deny_decision:?}"
        );
        assert_eq!(
            h.path_registry.len(),
            0,
            "registry entry must be removed before T0 + 1.5 s"
        );
        assert_eq!(
            close_code,
            Some(1008),
            "stricter role plan must close with policy violation 1008 before T0 + 1.5 s"
        );
        tokio::time::resume();
        assert_eq!(h.path_registry.len(), 0, "registry entry must be removed");
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_policy_swap_public_to_protected_closes_1008() {
    run_bounded(async {
        let providers = provider_registry_with_tokens();
        let mut h = start_harness("", SecurityContext::from_plan(public_plan())).await;
        let (mut client, status) = connect_with(&h.uri, &[])
            .await
            .expect("public client must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();
        assert!(
            swap_policy(
                &h.state,
                PATH,
                sec_ctx(
                    authenticated_plan(),
                    Arc::clone(&providers),
                    Arc::new(authorized_role_policy(&["otro"])),
                ),
            )
            .await,
            "protected policy swap must publish"
        );
        advance_paused(Duration::from_millis(1200)).await;
        wait_registry_len_paused(&h.path_registry, 0).await;
        tokio::time::resume();

        assert_eq!(
            recv_close(&mut client).await,
            1008,
            "public-to-protected swap must close with policy violation 1008"
        );
        assert_eq!(h.path_registry.len(), 0, "registry entry must be removed");
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_policy_binding_change_closes_1008() {
    run_bounded(async {
        // Case 1: provider_ref change closes with 1008.
        let providers = provider_registry_with_extra_provider(
            "other-provider",
            TOKEN_ROLE,
            principal_with_role("otro"),
        );
        let mut h = start_harness(
            "",
            sec_ctx(
                authenticated_plan(),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let cookie = cookie_header(TOKEN_ROLE);
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("authenticated principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        let mut other_provider_plan = authenticated_plan();
        other_provider_plan.provider_ref = Some("other-provider".into());
        tokio::time::pause();
        assert!(
            swap_policy(
                &h.state,
                PATH,
                sec_ctx(
                    other_provider_plan,
                    Arc::clone(&providers),
                    Arc::new(authorized_role_policy(&["otro"])),
                ),
            )
            .await,
            "provider_ref change must publish"
        );
        advance_paused(Duration::from_millis(1200)).await;
        wait_registry_len_paused(&h.path_registry, 0).await;
        tokio::time::resume();
        assert_eq!(
            recv_close(&mut client).await,
            1008,
            "provider_ref change must close with policy violation 1008"
        );
        assert_eq!(h.path_registry.len(), 0, "registry entry must be removed");
        h.consumer.stop().await.unwrap();

        // Case 2: audience_binding tightening from empty to non-empty closes
        // with 1008.
        let providers = provider_registry_with_tokens();
        let mut h = start_harness(
            "",
            sec_ctx(
                authenticated_plan(),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("authenticated principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        let mut tightened_plan = authenticated_plan();
        tightened_plan.audience_binding = Some(AudienceBinding {
            audiences: vec!["api".into()],
            issuers: vec!["iss".into()],
        });
        tokio::time::pause();
        assert!(
            swap_policy(
                &h.state,
                PATH,
                sec_ctx(
                    tightened_plan,
                    Arc::clone(&providers),
                    Arc::new(authorized_role_policy(&["otro"])),
                ),
            )
            .await,
            "audience tightening must publish"
        );
        advance_paused(Duration::from_millis(1200)).await;
        wait_registry_len_paused(&h.path_registry, 0).await;
        tokio::time::resume();
        assert_eq!(
            recv_close(&mut client).await,
            1008,
            "audience binding change must close with policy violation 1008"
        );
        assert_eq!(h.path_registry.len(), 0, "registry entry must be removed");
        h.consumer.stop().await.unwrap();

        // Case 3: order-only audience/issuer reordering closes with 1008
        // because dispatch compares the raw binding exactly.
        let providers = provider_registry_with_tokens();
        let mut initial_plan = authenticated_plan();
        initial_plan.audience_binding = Some(AudienceBinding {
            audiences: vec!["api".into(), "web".into()],
            issuers: vec!["iss-a".into(), "iss".into()],
        });
        let mut h = start_harness(
            "",
            sec_ctx(
                initial_plan,
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("authenticated principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        let mut reordered_plan = authenticated_plan();
        reordered_plan.audience_binding = Some(AudienceBinding {
            audiences: vec!["web".into(), "api".into()],
            issuers: vec!["iss".into(), "iss-a".into()],
        });
        tokio::time::pause();
        assert!(
            swap_policy(
                &h.state,
                PATH,
                sec_ctx(
                    reordered_plan,
                    Arc::clone(&providers),
                    Arc::new(authorized_role_policy(&["otro"])),
                ),
            )
            .await,
            "reordered audience plan must publish"
        );
        advance_paused(Duration::from_millis(1200)).await;
        wait_registry_len_paused(&h.path_registry, 0).await;
        tokio::time::resume();

        assert_eq!(
            recv_close(&mut client).await,
            1008,
            "order-only audience/issuer reordering must close with 1008"
        );
        assert_eq!(h.path_registry.len(), 0, "registry entry must be removed");
        h.consumer.stop().await.expect("consumer stop succeeds");
    })
    .await;
}

#[tokio::test]
async fn ws_effective_audience_binding_tightening_closes_1008() {
    run_bounded(async {
        let providers = provider_registry_with_audience(
            TOKEN_ROLE,
            principal_with_role("otro"),
            Some(audience(&["api", "web"], &["iss"])),
        );
        let mut h = start_harness(
            "",
            sec_ctx(
                plan_with_provider(PROVIDER, Some(audience(&["api", "web"], &["iss"]))),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let cookie = cookie_header(TOKEN_ROLE);
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("authenticated principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();
        assert!(
            swap_policy(
                &h.state,
                PATH,
                sec_ctx(
                    plan_with_provider(PROVIDER, Some(audience(&["api"], &["iss"]))),
                    Arc::clone(&providers),
                    Arc::new(authorized_role_policy(&["otro"])),
                ),
            )
            .await,
            "effective audience binding tightening must publish"
        );
        advance_paused(Duration::from_millis(1200)).await;
        wait_registry_len_paused(&h.path_registry, 0).await;
        tokio::time::resume();

        assert_eq!(
            recv_close(&mut client).await,
            1008,
            "effective audience binding tightening must close with policy violation 1008"
        );
        assert_eq!(h.path_registry.len(), 0, "registry entry must be removed");
        h.consumer.stop().await.expect("consumer stop succeeds");

        // Paired keep-open case: the replacement plan has byte-identical raw
        // binding fields and resolves to the same provider entry, so both the
        // plan fingerprint and authentication snapshot remain unchanged.
        let providers = provider_registry_with_audience(
            TOKEN_ROLE,
            principal_with_role("otro"),
            Some(audience(&["api", "web"], &["iss"])),
        );
        let mut h = start_harness(
            "",
            sec_ctx(
                plan_with_provider(PROVIDER, Some(audience(&["api", "web"], &["iss"]))),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("authenticated principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();
        assert!(
            swap_policy(
                &h.state,
                PATH,
                sec_ctx(
                    plan_with_provider(PROVIDER, Some(audience(&["api", "web"], &["iss"]))),
                    Arc::clone(&providers),
                    Arc::new(authorized_role_policy(&["otro"])),
                ),
            )
            .await,
            "identical audience binding replacement must publish"
        );
        advance_paused(Duration::from_millis(1200)).await;
        wait_registry_len_paused(&h.path_registry, 1).await;
        tokio::time::resume();

        assert_eq!(
            h.path_registry.len(),
            1,
            "identical raw audience binding must keep the connection registered"
        );
        send_broadcast(&h.uri, "identical-audience-open").await;
        assert_eq!(recv_text(&mut client).await, "identical-audience-open");
        h.consumer.stop().await.expect("consumer stop succeeds");
    })
    .await;
}

#[tokio::test]
async fn ws_inconsistent_plan_absent_with_bound_provider_fails_closed() {
    run_bounded(async {
        let providers = provider_registry_with_audience(
            TOKEN,
            principal_with_claims(serde_json::Value::Null),
            Some(audience(&["api", "web"], &["iss"])),
        );
        let mut h = start_harness(
            "",
            sec_ctx(
                plan_with_provider(PROVIDER, None),
                providers,
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let cookie = cookie_header(TOKEN);
        match connect_with(&h.uri, &[("Cookie", &cookie)]).await {
            Err(status) => assert_eq!(
                status, 401,
                "inconsistent security context must reject the upgrade with 401"
            ),
            Ok((_, status)) => {
                panic!("inconsistent security context must not upgrade, got status {status}")
            }
        }
        assert_eq!(
            h.path_registry.len(),
            0,
            "rejected inconsistent admission must not register a connection"
        );
        h.consumer.stop().await.expect("consumer stop succeeds");
    })
    .await;
}

#[tokio::test]
async fn ws_inconsistent_snapshot_with_disallowed_origin_returns_403() {
    run_bounded(async {
        let providers = provider_registry_with_audience(
            TOKEN,
            principal_with_claims(serde_json::Value::Null),
            Some(audience(&["api", "web"], &["iss"])),
        );
        let mut h = start_harness_with(
            "",
            |cfg| cfg.allow_origin = "https://allowed.example".into(),
            sec_ctx(
                plan_with_provider(PROVIDER, None),
                providers,
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let cookie = cookie_header(TOKEN);
        match connect_with(
            &h.uri,
            &[("Origin", "http://evil.example"), ("Cookie", &cookie)],
        )
        .await
        {
            Err(status) => assert_eq!(
                status, 403,
                "disallowed origin must be rejected before inconsistent snapshot authentication"
            ),
            Ok((_, status)) => {
                panic!("expected 403 origin rejection, got upgrade status {status}")
            }
        }
        assert_eq!(
            h.path_registry.len(),
            0,
            "origin-rejected inconsistent admission must not register a connection"
        );
        h.consumer.stop().await.expect("consumer stop succeeds");
    })
    .await;
}

#[tokio::test]
async fn ws_in_place_audience_reorder_closes_1008() {
    run_bounded(async {
        let providers = provider_registry_with_audience(
            TOKEN,
            principal_with_claims(serde_json::Value::Null),
            Some(audience(&["api", "web"], &["iss"])),
        );
        let mut h = start_harness(
            "",
            sec_ctx(
                plan_with_provider(PROVIDER, Some(audience(&["api", "web"], &["iss"]))),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let cookie = cookie_header(TOKEN);
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("consistent authenticated principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();
        assert!(
            swap_policy(
                &h.state,
                PATH,
                sec_ctx(
                    plan_with_provider(PROVIDER, Some(audience(&["web", "api"], &["iss"]))),
                    Arc::clone(&providers),
                    Arc::new(authorized_role_policy(&["otro"])),
                ),
            )
            .await,
            "reordered audience plan must publish"
        );
        advance_paused(Duration::from_millis(1200)).await;
        wait_registry_len_paused(&h.path_registry, 0).await;
        tokio::time::resume();

        assert_eq!(
            recv_close(&mut client).await,
            1008,
            "raw audience reordering must close with policy violation 1008"
        );
        assert_eq!(h.path_registry.len(), 0, "registry entry must be removed");
        h.consumer.stop().await.expect("consumer stop succeeds");
    })
    .await;
}

#[tokio::test]
async fn ws_reload_to_inconsistent_context_closes_1008() {
    run_bounded(async {
        let providers = provider_registry_with_audience(
            TOKEN,
            principal_with_claims(serde_json::Value::Null),
            Some(audience(&["api", "web"], &["iss"])),
        );
        let mut h = start_harness(
            "",
            sec_ctx(
                plan_with_provider(PROVIDER, Some(audience(&["api", "web"], &["iss"]))),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let cookie = cookie_header(TOKEN);
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("consistent authenticated principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();
        assert!(
            swap_policy(
                &h.state,
                PATH,
                sec_ctx(
                    plan_with_provider(PROVIDER, None),
                    Arc::clone(&providers),
                    Arc::new(authorized_role_policy(&["otro"])),
                ),
            )
            .await,
            "inconsistent context replacement must publish"
        );
        advance_paused(Duration::from_millis(1200)).await;
        wait_registry_len_paused(&h.path_registry, 0).await;
        tokio::time::resume();

        assert_eq!(
            recv_close(&mut client).await,
            1008,
            "reloading into an inconsistent security context must close with 1008"
        );
        assert_eq!(h.path_registry.len(), 0, "registry entry must be removed");
        h.consumer.stop().await.expect("consumer stop succeeds");
    })
    .await;
}

#[tokio::test]
async fn ws_protected_absent_protected_keeps_connection_open() {
    run_bounded(async {
        let providers = provider_registry_with_tokens();
        let initial_ctx = sec_ctx(
            authenticated_plan(),
            Arc::clone(&providers),
            Arc::new(authorized_role_policy(&["otro"])),
        );
        let restore_ctx = initial_ctx.clone();
        let mut h = start_harness("", initial_ctx).await;
        let cookie = cookie_header(TOKEN_ROLE);
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("authenticated principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();
        remove_policy(&h.state, PATH).await;
        advance_paused(Duration::from_millis(1200)).await;
        wait_registry_len_paused(&h.path_registry, 1).await;
        assert!(
            swap_policy(&h.state, PATH, restore_ctx).await,
            "identical protected context must restore"
        );
        advance_paused(Duration::from_millis(1200)).await;
        wait_registry_len_paused(&h.path_registry, 1).await;
        tokio::time::resume();

        assert_eq!(
            h.path_registry.len(),
            1,
            "protected-absent-protected must keep the established connection"
        );
        send_broadcast(&h.uri, "still-protected").await;
        assert_eq!(recv_text(&mut client).await, "still-protected");
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_equivalent_policy_swap_keeps_connection_open() {
    run_bounded(async {
        let providers = provider_registry_with_tokens();
        let mut h = start_harness(
            "",
            sec_ctx(
                authorized_role_plan(&["otro"]),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let cookie = cookie_header(TOKEN_ROLE);
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("role-bearing principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();
        assert!(
            swap_policy(
                &h.state,
                PATH,
                sec_ctx(
                    authorized_role_plan(&["otro"]),
                    Arc::clone(&providers),
                    Arc::new(authorized_role_policy(&["otro"])),
                ),
            )
            .await,
            "equivalent policy swap must publish"
        );
        advance_paused(Duration::from_millis(1200)).await;
        wait_registry_len_paused(&h.path_registry, 1).await;
        tokio::time::resume();

        assert_eq!(
            h.path_registry.len(),
            1,
            "equivalent policy replacement must keep the connection registered"
        );
        send_broadcast(&h.uri, "equiv-open").await;
        assert_eq!(recv_text(&mut client).await, "equiv-open");
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_absent_policy_entry_does_not_close() {
    run_bounded(async {
        let providers = provider_registry_with_tokens();
        let mut h = start_harness(
            "",
            sec_ctx(
                authenticated_plan(),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let cookie = cookie_header(TOKEN_ROLE);
        let (_client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("authenticated principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();
        remove_policy(&h.state, PATH).await;
        advance_paused(Duration::from_millis(1200)).await;
        wait_registry_len_paused(&h.path_registry, 1).await;
        tokio::time::resume();

        assert_eq!(
            h.path_registry.len(),
            1,
            "absent policy entry must leave the established connection open"
        );
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_per_frame_denial_keeps_socket_open() {
    run_bounded(async {
        let policy: Arc<dyn SecurityPolicy> = Arc::new(ContentPolicy);
        let providers = provider_registry_with_tokens();
        let mut h = start_harness(
            "",
            sec_ctx(
                authorized_plan_with(Arc::clone(&policy)),
                Arc::clone(&providers),
                Arc::clone(&policy),
            ),
        )
        .await;
        let cookie = cookie_header(TOKEN_ROLE);
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("role-bearing principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::timeout(
            Duration::from_secs(2),
            client.send(ClientMessage::Text("deny-me".into())),
        )
        .await
        .expect("client frame sent in time")
        .expect("client frame send ok");

        let envelope = tokio::time::timeout(Duration::from_secs(2), h.route_rx.recv())
            .await
            .expect("routed exchange arrived in time")
            .expect("route channel open");
        let ExchangeEnvelope {
            mut exchange,
            in_flight_claim,
            ..
        } = envelope;
        drop(in_flight_claim);
        assert_eq!(
            exchange.input.body.as_text(),
            Some("deny-me"),
            "routed exchange must carry the denied frame body"
        );
        let carrier = camel_auth::read_carrier(&exchange)
            .expect("routed exchange must carry the authenticated principal");
        let auth = AuthContext {
            principal: &carrier,
            transport: TransportId::Ws,
        };
        let decision = tokio::time::timeout(
            Duration::from_secs(2),
            policy.evaluate(&mut exchange, &auth),
        )
        .await
        .expect("policy evaluation finished in time")
        .expect("policy evaluation ok");
        assert!(
            matches!(decision, AuthorizationDecision::Denied { .. }),
            "content-dependent policy must deny the non-empty frame: {decision:?}"
        );

        send_broadcast(&h.uri, "after-denial").await;
        assert_eq!(recv_text(&mut client).await, "after-denial");
        assert_eq!(
            h.path_registry.len(),
            1,
            "per-frame denial must keep the socket registered"
        );
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_provider_only_change_identical_plan_closes_1008() {
    run_bounded(async {
        // Case (a): a fresh registry with byte-identical plan fields and a
        // tighter provider audience binding closes with 1008.
        let principal = principal_with_claims(serde_json::Value::Null);
        let plan = plan_with_provider(PROVIDER, Some(audience(&["api", "web"], &["iss"])));
        let r1 = provider_registry_with_audience(
            TOKEN,
            principal.clone(),
            Some(audience(&["api", "web"], &["iss"])),
        );
        let mut h = start_harness(
            "",
            sec_ctx(
                plan.clone(),
                Arc::clone(&r1),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let cookie = cookie_header(TOKEN);
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("authenticated principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        let r2 = provider_registry_with_audience(
            TOKEN,
            principal.clone(),
            Some(audience(&["api"], &["iss"])),
        );
        tokio::time::pause();
        assert!(
            swap_policy(
                &h.state,
                PATH,
                sec_ctx(
                    plan.clone(),
                    Arc::clone(&r2),
                    Arc::new(authorized_role_policy(&["otro"])),
                ),
            )
            .await,
            "identical-plan provider-only swap must publish"
        );
        advance_paused(Duration::from_millis(1200)).await;
        wait_registry_len_paused(&h.path_registry, 0).await;
        tokio::time::resume();
        assert_eq!(
            recv_close(&mut client).await,
            1008,
            "provider-only change behind identical plan fields must close with policy violation 1008"
        );
        assert_eq!(h.path_registry.len(), 0, "registry entry must be removed");
        h.consumer.stop().await.expect("consumer stop succeeds");

        // Case (b): in-place ProviderRegistry::register on the same registry
        // Arc, with no publication at all, closes with 1008.
        let r1 = provider_registry_with_audience(
            TOKEN,
            principal.clone(),
            Some(audience(&["api", "web"], &["iss"])),
        );
        let mut h = start_harness(
            "",
            sec_ctx(
                plan,
                Arc::clone(&r1),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("authenticated principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        r1.register(
            PROVIDER,
            ProviderEntry {
                authenticator: Arc::new(StaticTokenAuthenticator::new(native_store(
                    TOKEN, principal,
                ))),
                audience_binding: Some(audience(&["api"], &["iss"])),
            },
        );
        tokio::time::pause();
        advance_paused(Duration::from_millis(1200)).await;
        wait_registry_len_paused(&h.path_registry, 0).await;
        tokio::time::resume();
        assert_eq!(
            recv_close(&mut client).await,
            1008,
            "in-place provider entry replacement must close with policy violation 1008"
        );
        assert_eq!(h.path_registry.len(), 0, "registry entry must be removed");
        h.consumer.stop().await.expect("consumer stop succeeds");
    })
    .await;
}

#[tokio::test]
async fn ws_provider_change_during_auth_refuses_registration() {
    run_bounded(async {
        let principal = principal_with_claims(serde_json::Value::Null);
        let (entered_tx, mut entered_rx) = mpsc::unbounded_channel::<()>();
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        let providers = gated_provider_registry(
            PROVIDER,
            Arc::new(GatedTokenAuthenticator {
                entered: entered_tx,
                release: Arc::clone(&release),
                principal: principal.clone(),
            }),
            Some(audience(&["api", "web"], &["iss"])),
        );
        let mut h = start_harness(
            "",
            sec_ctx(
                plan_with_provider(PROVIDER, Some(audience(&["api", "web"], &["iss"]))),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let uri = h.uri.clone();
        let cookie = cookie_header(TOKEN);
        let connect_task =
            tokio::spawn(async move { connect_with(&uri, &[("Cookie", &cookie)]).await });

        tokio::time::timeout(Duration::from_secs(2), entered_rx.recv())
            .await
            .expect("auth reached gate")
            .expect("entered signal");

        let providers_now = {
            let ctx = h
                .state
                .path_policies
                .get(PATH)
                .expect("published policy context");
            Arc::clone(ctx.value().providers.as_ref().expect("published providers"))
        };
        providers_now.register(
            PROVIDER,
            ProviderEntry {
                authenticator: Arc::new(StaticTokenAuthenticator::new(native_store(
                    TOKEN, principal,
                ))),
                audience_binding: Some(audience(&["api"], &["iss"])),
            },
        );
        release.add_permits(1);
        let (mut stream, status) = tokio::time::timeout(Duration::from_secs(2), connect_task)
            .await
            .expect("connect finished in time")
            .expect("connect task join")
            .expect("provider replacement during auth must complete the 101 upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        let (code, max_len) = recv_close_watch_len(&mut stream, &h.path_registry).await;
        assert_eq!(
            code, 1008,
            "provider change during authentication must close with policy violation 1008"
        );
        assert_eq!(
            max_len, 0,
            "refused registration must never insert into the registry"
        );
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_legacy_path_publication_marks_managed() {
    run_bounded(async {
        let (state, registry, _route_rx) = legacy_state_with_registry();
        let (uri, server_handle) = serve_state(&state).await;

        let (mut client, status) = connect_with(&uri, &[])
            .await
            .expect("legacy path must pass through as Public");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&registry, 1).await;
        tokio::time::timeout(
            Duration::from_secs(2),
            client.send(ClientMessage::Close(None)),
        )
        .await
        .expect("client close frame sent in time")
        .expect("client close frame send ok");
        wait_registry_len(&registry, 0).await;
        drop(client);

        let providers =
            static_provider_registry(TOKEN, principal_with_claims(serde_json::Value::Null));
        let protected_ctx = sec_ctx(
            authenticated_plan(),
            Arc::clone(&providers),
            Arc::new(authorized_role_policy(&["otro"])),
        );
        assert!(
            swap_policy(&state, PATH, protected_ctx.clone()).await,
            "publication of protected plan must succeed"
        );
        assert!(
            !state
                .publish_path_policy("/no-such-path", protected_ctx)
                .await,
            "publication to an unbound path must return false"
        );
        assert!(
            state.path_policies.get("/no-such-path").is_none(),
            "unbound publication must not write a map entry"
        );
        remove_policy(&state, PATH).await;

        let cookie = cookie_header(TOKEN);
        match connect_with(&uri, &[("Cookie", &cookie)]).await {
            Err(status) => assert_eq!(
                status, 403,
                "managed path with missing plan must reject with 403"
            ),
            Ok((_stream, status)) => {
                panic!("expected 403 rejection after managed publication, got Ok({status})")
            }
        }
        assert_eq!(
            registry.len(),
            0,
            "refused admission must not register a connection"
        );

        server_handle.abort();
    })
    .await;
}

#[tokio::test]
async fn ws_managed_path_missing_plan_rejects_new_admission() {
    run_bounded(async {
        let providers =
            static_provider_registry(TOKEN, principal_with_claims(serde_json::Value::Null));
        let mut h = start_harness(
            "",
            sec_ctx(
                authenticated_plan(),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let cookie = cookie_header(TOKEN);
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("authenticated principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;
        tokio::time::timeout(
            Duration::from_secs(2),
            client.send(ClientMessage::Close(None)),
        )
        .await
        .expect("client close frame sent in time")
        .expect("client close frame send ok");
        wait_registry_len(&h.path_registry, 0).await;
        drop(client);

        remove_policy(&h.state, PATH).await;
        match connect_with(&h.uri, &[("Cookie", &cookie)]).await {
            Err(status) => assert_eq!(
                status, 403,
                "managed path with missing plan must reject with 403"
            ),
            Ok((_stream, status)) => {
                panic!("expected 403 rejection for managed missing plan, got Ok({status})")
            }
        }
        assert_eq!(
            h.path_registry.len(),
            0,
            "refused admission must not register a connection"
        );

        // Legacy control path: dispatch entry with an unmanaged registry and
        // no policy entry ever still passes through as Public.
        let (legacy_state, legacy_registry, _legacy_rx) = legacy_state_with_registry();
        let (legacy_uri, legacy_handle) = serve_state(&legacy_state).await;
        let (_legacy_client, legacy_status) = connect_with(&legacy_uri, &[])
            .await
            .expect("legacy control path must still pass through as Public");
        assert_eq!(legacy_status, 101, "legacy control path must upgrade");
        wait_registry_len(&legacy_registry, 1).await;
        legacy_handle.abort();

        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_policy_admission_snapshot_mismatch_refuses_registration() {
    run_bounded(async {
        let principal = principal_with_claims(serde_json::Value::Null);
        let (entered_tx, mut entered_rx) = mpsc::unbounded_channel::<()>();
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        let providers = gated_provider_registry(
            PROVIDER,
            Arc::new(GatedTokenAuthenticator {
                entered: entered_tx,
                release: Arc::clone(&release),
                principal,
            }),
            None,
        );
        let mut h = start_harness(
            "",
            sec_ctx(
                plan_with_provider(PROVIDER, None),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let uri = h.uri.clone();
        let cookie = cookie_header(TOKEN);
        let connect_task =
            tokio::spawn(async move { connect_with(&uri, &[("Cookie", &cookie)]).await });

        tokio::time::timeout(Duration::from_secs(2), entered_rx.recv())
            .await
            .expect("auth reached gate")
            .expect("entered signal");

        let stricter_ctx = sec_ctx(
            plan_with_provider(PROVIDER, Some(audience(&["api"], &["iss"]))),
            Arc::clone(&providers),
            Arc::new(authorized_role_policy(&["otro"])),
        );
        assert!(
            swap_policy(&h.state, PATH, stricter_ctx).await,
            "stricter plan swap must publish while auth is paused"
        );
        release.add_permits(1);
        let (mut stream, status) = tokio::time::timeout(Duration::from_secs(2), connect_task)
            .await
            .expect("connect finished in time")
            .expect("connect task join")
            .expect("policy replacement during auth must complete the 101 upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        let (code, max_len) = recv_close_watch_len(&mut stream, &h.path_registry).await;
        assert_eq!(
            code, 1008,
            "policy snapshot mismatch during authentication must close with 1008"
        );
        assert_eq!(
            max_len, 0,
            "refused registration must never insert into the registry"
        );
        h.consumer.stop().await.unwrap();
    })
    .await;
}

// ── Task 1.4: evaluation episode, supersession and revocation ──────────────

#[tokio::test]
async fn ws_policy_stale_grant_completing_before_superseding_tick_discarded() {
    run_bounded(async {
        let providers = provider_registry_with_tokens();
        let cookie = cookie_header(TOKEN_ROLE);
        let mut h = start_harness(
            "",
            sec_ctx(
                authorized_role_plan(&["otro"]),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("role-bearing principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();

        let (entered_tx, mut entered_rx) = mpsc::unbounded_channel::<String>();
        let a_release = Arc::new(tokio::sync::Semaphore::new(0));
        assert!(
            swap_policy(
                &h.state,
                PATH,
                gated_ctx(
                    "A",
                    entered_tx,
                    Arc::clone(&a_release),
                    granted_otro_decision(),
                    &providers,
                ),
            )
            .await,
            "gated plan A must publish"
        );
        let _ = wait_entered_paused(&mut entered_rx, "A", 30, Duration::from_millis(100)).await;

        let (signal_tx, mut signal_rx) =
            mpsc::unbounded_channel::<(String, AuthorizationDecision)>();
        assert!(
            swap_policy(
                &h.state,
                PATH,
                sec_ctx(
                    authorized_plan_with(Arc::new(SignallingPolicy {
                        tag: "B".into(),
                        evaluated: signal_tx,
                        inner: Arc::new(authorized_role_policy(&["admin"])),
                    })),
                    Arc::clone(&providers),
                    Arc::new(authorized_role_policy(&["admin"])),
                ),
            )
            .await,
            "superseding plan B must publish"
        );

        // Complete A's stale Granted decision after B was published but
        // before any next tick; the paused clock is NOT advanced.
        a_release.add_permits(1);

        let mut deny_decision = None;
        for _ in 0..10_000 {
            while let Ok((tag, decision)) = signal_rx.try_recv() {
                if tag == "B" {
                    deny_decision = Some(decision);
                }
            }
            if deny_decision.is_some() && h.path_registry.is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(
            matches!(deny_decision, Some(AuthorizationDecision::Denied { .. })),
            "plan B must be evaluated and deny without waiting for a tick: {deny_decision:?}"
        );
        // Assert registry removal while still on the frozen paused clock,
        // before reading the 1008 close frame.
        wait_registry_len_paused(&h.path_registry, 0).await;
        let close_code = poll_close_code_paused(&mut client, 200).await;
        assert_eq!(
            close_code,
            Some(1008),
            "stale grant discarded must close 1008 before any tick"
        );
        assert_eq!(
            h.path_registry.len(),
            0,
            "registry entry must be removed when the stale A grant is discarded"
        );
        tokio::time::resume();
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_policy_eval_timeout_closes_1008() {
    run_bounded(async {
        let providers = provider_registry_with_tokens();
        let cookie = cookie_header(TOKEN_ROLE);
        let mut h = start_harness(
            "",
            sec_ctx(
                authorized_role_plan(&["otro"]),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("role-bearing principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        let (entered_tx, mut entered_rx) = mpsc::unbounded_channel::<String>();
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        assert!(
            swap_policy(
                &h.state,
                PATH,
                gated_ctx(
                    "stuck",
                    entered_tx,
                    Arc::clone(&release),
                    granted_otro_decision(),
                    &providers,
                ),
            )
            .await,
            "stuck plan must publish"
        );
        tokio::time::timeout(Duration::from_secs(2), entered_rx.recv())
            .await
            .expect("stuck evaluator entered in time")
            .expect("entered signal");

        tokio::time::pause();
        advance_paused(Duration::from_millis(1500)).await;
        wait_registry_len_paused(&h.path_registry, 1).await;
        assert_socket_open_paused(&mut client, "inside the 2 s episode budget").await;

        for _ in 0..7 {
            if h.path_registry.is_empty() {
                break;
            }
            advance_paused(Duration::from_millis(100)).await;
        }
        wait_registry_len_paused(&h.path_registry, 0).await;
        let close_code = poll_close_code_paused(&mut client, 200).await;
        assert_eq!(
            close_code,
            Some(1008),
            "stuck evaluation must close 1008 by 2.2 s since the first differing tick"
        );
        release.add_permits(1);
        tokio::time::resume();
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_policy_swap_during_pending_eval_uses_latest_plan() {
    run_bounded(async {
        let providers = provider_registry_with_tokens();
        let cookie = cookie_header(TOKEN_ROLE);
        let mut h = start_harness(
            "",
            sec_ctx(
                authorized_role_plan(&["otro"]),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("role-bearing principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();

        let (entered_tx, mut entered_rx) = mpsc::unbounded_channel::<String>();
        let a_release = Arc::new(tokio::sync::Semaphore::new(0));
        assert!(
            swap_policy(
                &h.state,
                PATH,
                gated_ctx(
                    "A",
                    entered_tx.clone(),
                    Arc::clone(&a_release),
                    granted_otro_decision(),
                    &providers,
                ),
            )
            .await,
            "gated plan A must publish"
        );
        let _ = wait_entered_paused(&mut entered_rx, "A", 30, Duration::from_millis(100)).await;

        let b_release = Arc::new(tokio::sync::Semaphore::new(0));
        assert!(
            swap_policy(
                &h.state,
                PATH,
                gated_ctx(
                    "B",
                    entered_tx,
                    Arc::clone(&b_release),
                    AuthorizationDecision::Denied {
                        reason: "plan B denied".into(),
                        required: vec![],
                        actual: vec![],
                    },
                    &providers,
                ),
            )
            .await,
            "plan B must publish"
        );

        let mut b_entered = false;
        for _ in 0..11 {
            advance_paused(Duration::from_millis(100)).await;
            while let Ok(tag) = entered_rx.try_recv() {
                if tag == "B" {
                    b_entered = true;
                }
            }
            if b_entered {
                break;
            }
        }
        assert!(b_entered, "latest plan B must be entered after a tick");

        // Release A's stale grant and B's decision; a stale A grant must
        // never keep the socket open.
        a_release.add_permits(1);
        b_release.add_permits(1);

        for _ in 0..10_000 {
            while let Ok(tag) = entered_rx.try_recv() {
                if tag == "B" {
                    b_entered = true;
                }
            }
            if h.path_registry.is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
        wait_registry_len_paused(&h.path_registry, 0).await;
        let close_code = poll_close_code_paused(&mut client, 200).await;
        assert_eq!(
            close_code,
            Some(1008),
            "superseding plan B must close 1008 despite A's stale grant"
        );
        assert!(b_entered, "plan B entry must have been observed");
        tokio::time::resume();
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_provider_change_while_eval_pending_closes_1008() {
    run_bounded(async {
        let providers = provider_registry_with_tokens();
        let cookie = cookie_header(TOKEN_ROLE);
        let mut h = start_harness(
            "",
            sec_ctx(
                authorized_role_plan(&["otro"]),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("role-bearing principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();

        let (entered_tx, mut entered_rx) = mpsc::unbounded_channel::<String>();
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        assert!(
            swap_policy(
                &h.state,
                PATH,
                gated_ctx(
                    "A",
                    entered_tx,
                    Arc::clone(&release),
                    granted_otro_decision(),
                    &providers,
                ),
            )
            .await,
            "gated plan A must publish"
        );
        let _ = wait_entered_paused(&mut entered_rx, "A", 30, Duration::from_millis(100)).await;

        providers.register(
            PROVIDER,
            ProviderEntry {
                authenticator: Arc::new(StaticTokenAuthenticator::new(native_store(
                    TOKEN_ROLE,
                    principal_with_role("otro"),
                ))),
                audience_binding: None,
            },
        );
        release.add_permits(1);

        for _ in 0..12 {
            if h.path_registry.is_empty() {
                break;
            }
            advance_paused(Duration::from_millis(100)).await;
        }
        wait_registry_len_paused(&h.path_registry, 0).await;
        let close_code = poll_close_code_paused(&mut client, 200).await;
        assert_eq!(
            close_code,
            Some(1008),
            "provider change during pending evaluation must close 1008"
        );
        tokio::time::resume();
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_policy_episode_budget_not_extended_by_repeated_supersession() {
    run_bounded(async {
        let providers = provider_registry_with_tokens();
        let cookie = cookie_header(TOKEN_ROLE);
        let mut h = start_harness(
            "",
            sec_ctx(
                authorized_role_plan(&["otro"]),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("role-bearing principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();

        let (entered_tx, mut entered_rx) = mpsc::unbounded_channel::<String>();
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        assert!(
            swap_policy(
                &h.state,
                PATH,
                gated_ctx(
                    "A",
                    entered_tx.clone(),
                    Arc::clone(&release),
                    granted_otro_decision(),
                    &providers,
                ),
            )
            .await,
            "gated plan A must publish"
        );
        let _ = wait_entered_paused(
            &mut entered_rx,
            "A",
            30,
            Duration::from_millis(100),
        )
        .await;

        assert!(
            swap_policy(
                &h.state,
                PATH,
                gated_ctx(
                    "B",
                    entered_tx.clone(),
                    Arc::clone(&release),
                    granted_otro_decision(),
                    &providers,
                ),
            )
            .await,
            "gated plan B must publish"
        );
        assert!(
            swap_policy(
                &h.state,
                PATH,
                gated_ctx(
                    "C",
                    entered_tx.clone(),
                    Arc::clone(&release),
                    granted_otro_decision(),
                    &providers,
                ),
            )
            .await,
            "gated plan C must publish"
        );

        let mut elapsed = Duration::ZERO;
        let mut c_entered_at = None;
        for _ in 0..20 {
            advance_paused(Duration::from_millis(100)).await;
            elapsed += Duration::from_millis(100);
            while let Ok(tag) = entered_rx.try_recv() {
                if tag == "C" {
                    c_entered_at = Some(elapsed);
                }
            }
            if c_entered_at.is_some() {
                break;
            }
        }
        let c_entered_at =
            c_entered_at.expect("gated plan C must be entered on the next tick");
        assert!(
            c_entered_at < Duration::from_secs(2),
            "C must be entered strictly before T1+2s: {c_entered_at:?}"
        );

        assert!(
            swap_policy(
                &h.state,
                PATH,
                gated_ctx(
                    "D",
                    entered_tx,
                    Arc::clone(&release),
                    granted_otro_decision(),
                    &providers,
                ),
            )
            .await,
            "gated plan D must publish"
        );

        let mut elapsed_total = c_entered_at;
        while elapsed_total < Duration::from_millis(2300) && !h.path_registry.is_empty() {
            advance_paused(Duration::from_millis(100)).await;
            elapsed_total += Duration::from_millis(100);
        }
        // Assert registry removal while still on the frozen paused clock,
        // before reading the 1008 close frame.
        wait_registry_len_paused(&h.path_registry, 0).await;
        assert!(
            elapsed_total <= Duration::from_millis(2300),
            "close must occur within 2.3 s of T1: {elapsed_total:?}"
        );
        let close_code = poll_close_code_paused(&mut client, 200).await;
        assert_eq!(
            close_code,
            Some(1008),
            "shared episode budget must close 1008 within 2.3 s of T1 (not extended by supersession)"
        );
        assert_eq!(h.path_registry.len(), 0, "registry entry must be removed");
        tokio::time::resume();
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_absent_plan_during_pending_eval_keeps_socket_open() {
    run_bounded(async {
        let providers = provider_registry_with_tokens();
        let cookie = cookie_header(TOKEN_ROLE);
        let mut h = start_harness(
            "",
            sec_ctx(
                authorized_role_plan(&["otro"]),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("role-bearing principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();

        let (entered_tx, mut entered_rx) = mpsc::unbounded_channel::<String>();
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        assert!(
            swap_policy(
                &h.state,
                PATH,
                gated_ctx(
                    "A",
                    entered_tx,
                    Arc::clone(&release),
                    granted_otro_decision(),
                    &providers,
                ),
            )
            .await,
            "gated plan A must publish"
        );
        let _ = wait_entered_paused(&mut entered_rx, "A", 30, Duration::from_millis(100)).await;

        remove_policy(&h.state, PATH).await;
        advance_paused(Duration::from_millis(1100)).await;
        wait_registry_len_paused(&h.path_registry, 1).await;
        assert_socket_open_paused(&mut client, "after absent-plan tick").await;

        release.add_permits(1);
        advance_paused(Duration::from_millis(1100)).await;
        wait_registry_len_paused(&h.path_registry, 1).await;
        assert_socket_open_paused(&mut client, "after releasing parked evaluator").await;
        tokio::time::resume();

        send_broadcast(&h.uri, "absent-open").await;
        assert_eq!(recv_text(&mut client).await, "absent-open");
        assert_eq!(
            h.path_registry.len(),
            1,
            "absent plan during pending evaluation must keep the connection registered"
        );
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_lifetime_deadline_fires_during_pending_policy_eval() {
    run_bounded(async {
        let providers = provider_registry_with_tokens();
        let cookie = cookie_header(TOKEN_ROLE);
        let mut h = start_harness(
            "?maxConnectionLifetimeMs=2500",
            sec_ctx(
                authorized_role_plan(&["otro"]),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;

        // Bracket admission/registration with monotonic timestamps. The 2.5 s
        // lifetime deadline is anchored inside [t_admit_start, t_admit_end],
        // which completes before the clock pauses. Derive the earliest/latest
        // deadline relative to the pause from that measured bracket.
        let t_admit_start = tokio::time::Instant::now();
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("role-bearing principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;
        let t_admit_end = tokio::time::Instant::now();

        tokio::time::pause();
        let t_pause = tokio::time::Instant::now();
        assert!(
            t_admit_start <= t_admit_end && t_admit_end <= t_pause,
            "monotonic admission bracket must precede the pause"
        );
        let lifetime = Duration::from_millis(2500);
        let earliest_lifetime_deadline =
            lifetime.saturating_sub(t_pause.duration_since(t_admit_start));
        let latest_lifetime_deadline =
            lifetime.saturating_sub(t_pause.duration_since(t_admit_end));
        assert!(
            earliest_lifetime_deadline <= latest_lifetime_deadline,
            "measured admission bracket must yield an ordered deadline range: {earliest_lifetime_deadline:?}..={latest_lifetime_deadline:?}"
        );

        let mut elapsed_since_pause = Duration::ZERO;

        let (align_tx, mut align_rx) = mpsc::unbounded_channel::<(String, AuthorizationDecision)>();
        let align_policy: Arc<dyn SecurityPolicy> = Arc::new(SignallingPolicy {
            tag: "align".into(),
            evaluated: align_tx,
            inner: Arc::new(authorized_role_policy(&["otro"])),
        });
        assert!(
            swap_policy(
                &h.state,
                PATH,
                sec_ctx(
                    authorized_plan_with(Arc::clone(&align_policy)),
                    Arc::clone(&providers),
                    align_policy,
                ),
            )
            .await,
            "equivalent align plan must publish"
        );

        let mut aligned = false;
        for _ in 0..30 {
            advance_paused(Duration::from_millis(100)).await;
            elapsed_since_pause += Duration::from_millis(100);
            while let Ok((tag, decision)) = align_rx.try_recv() {
                if tag == "align" && matches!(decision, AuthorizationDecision::Granted { .. }) {
                    aligned = true;
                }
            }
            if aligned {
                break;
            }
        }
        assert!(
            aligned,
            "equivalent align policy must be evaluated Granted on a re-check tick"
        );

        let (entered_tx, mut entered_rx) = mpsc::unbounded_channel::<String>();
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        assert!(
            swap_policy(
                &h.state,
                PATH,
                gated_ctx(
                    "A",
                    entered_tx,
                    Arc::clone(&release),
                    granted_otro_decision(),
                    &providers,
                ),
            )
            .await,
            "gated plan A must publish"
        );
        let entry_advance =
            wait_entered_paused(&mut entered_rx, "A", 20, Duration::from_millis(100)).await;
        elapsed_since_pause += entry_advance;
        let episode_started_at = elapsed_since_pause;

        assert_socket_open_paused(&mut client, "immediately after plan A entered").await;
        wait_registry_len_paused(&h.path_registry, 1).await;
        assert!(
            episode_started_at < earliest_lifetime_deadline,
            "plan A entry must precede the earliest lifetime deadline: {episode_started_at:?} vs {earliest_lifetime_deadline:?}"
        );

        // The lifetime deadline cannot have elapsed before the earliest
        // possible deadline; assert the socket stays open up to just before it.
        let open_horizon = earliest_lifetime_deadline.saturating_sub(Duration::from_millis(10));
        while elapsed_since_pause < open_horizon {
            let step = (open_horizon - elapsed_since_pause).min(Duration::from_millis(50));
            advance_paused(step).await;
            elapsed_since_pause += step;
            wait_registry_len_paused(&h.path_registry, 1).await;
            assert_socket_open_paused(&mut client, "before the earliest lifetime deadline").await;
        }

        // Advance until the revocation decision removes the registry entry,
        // without reading the close frame yet. Registry removal stays on the
        // frozen paused clock. The configured deadline must fire no earlier
        // than the earliest admission-anchored deadline and no later than both
        // the latest deadline plus a 50 ms step slack and 1 s after evaluator
        // entry.
        let entry_close_bound = episode_started_at + Duration::from_secs(1);
        let latest_close_bound = latest_lifetime_deadline + Duration::from_millis(50);
        let close_upper_bound = entry_close_bound.min(latest_close_bound);
        while elapsed_since_pause < close_upper_bound && !h.path_registry.is_empty() {
            let step = (close_upper_bound - elapsed_since_pause).min(Duration::from_millis(50));
            advance_paused(step).await;
            elapsed_since_pause += step;
        }
        wait_registry_len_paused(&h.path_registry, 0).await;
        let removed_at = elapsed_since_pause;
        assert!(
            removed_at >= earliest_lifetime_deadline,
            "lifetime revocation must not occur before the earliest lifetime deadline: {removed_at:?} vs {earliest_lifetime_deadline:?}"
        );
        assert!(
            removed_at <= close_upper_bound,
            "lifetime close must be no later than min(latest deadline + 50 ms, entry + 1 s): {removed_at:?} vs {close_upper_bound:?} (latest deadline {latest_lifetime_deadline:?}, entry {episode_started_at:?})"
        );

        let close_code = poll_close_code_paused(&mut client, 200).await;
        assert_eq!(
            close_code,
            Some(1008),
            "lifetime deadline must close 1008 during the pending policy evaluation"
        );
        assert_eq!(
            elapsed_since_pause, removed_at,
            "close frame must be read on the frozen paused clock after registry removal"
        );
        tokio::time::resume();
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_policy_revocation_records_metric_and_warn() {
    run_bounded(async {
        static INIT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        if INIT.set(()).is_ok() {
            let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry());
        }
        let events = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::registry().with(EventCaptureLayer {
            events: Arc::clone(&events),
        });
        let _tracing_guard = tracing::subscriber::set_default(subscriber);

        const REVOCATION_SUBJECT: &str = "svc-revocation-secret-subject";
        const CLAIMS_CANARY: &str = "CANARY_SECRET_XYZ";
        let revocation_principal = Principal {
            subject: REVOCATION_SUBJECT.into(),
            issuer: "ws-lifetime-test".into(),
            audience: vec![],
            scopes: vec![],
            roles: vec!["otro".into()],
            claims: serde_json::json!({"canary": CLAIMS_CANARY}),
        };
        let providers = static_provider_registry(TOKEN_ROLE, revocation_principal);
        let errors: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let metrics = Arc::new(RecordingMetrics {
            errors: Arc::clone(&errors),
        });
        let runtime: Arc<dyn RuntimeObservability> = Arc::new(RecordingRuntime {
            metrics: Arc::clone(&metrics),
        });
        let cookie = cookie_header(TOKEN_ROLE);
        let mut h = start_harness_with_runtime(
            "",
            |_| {},
            sec_ctx(
                authorized_role_plan(&["otro"]),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
            runtime,
        )
        .await;
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("role-bearing principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();
        assert!(
            swap_policy(
                &h.state,
                PATH,
                sec_ctx(
                    authorized_role_plan(&["admin"]),
                    Arc::clone(&providers),
                    Arc::new(authorized_role_policy(&["admin"])),
                ),
            )
            .await,
            "stricter role plan must publish"
        );
        advance_paused(Duration::from_millis(1200)).await;
        wait_registry_len_paused(&h.path_registry, 0).await;
        tokio::time::resume();

        assert_eq!(
            recv_close(&mut client).await,
            1008,
            "stricter role plan must close 1008"
        );
        assert_eq!(h.path_registry.len(), 0, "registry entry must be removed");
        let recorded_errors = errors.lock().expect("errors lock").clone();
        assert!(
            recorded_errors
                .iter()
                .any(|(_, metric)| metric == "e:ws:authz"),
            "revocation must record e:ws:authz, got: {recorded_errors:?}"
        );
        {
            let captured = events.lock().expect("events lock");
            let warn_event = captured
                .iter()
                .find(|event| {
                    event.starts_with("WARN")
                        && event.contains(
                            "WS connection closed: security policy no longer admits connection",
                        )
                        && captured_event_field(event, "path") == Some(PATH)
                        && captured_event_field(event, "connection_key")
                            .is_some_and(|value| !value.is_empty())
                        && event.split_once(" reason=").is_some_and(|(_, rest)| {
                            !rest.is_empty() && !rest.starts_with(' ')
                        })
                })
                .unwrap_or_else(|| {
                    panic!(
                        "expected a WARN revocation event for {PATH} with connection_key and a reason, got: {captured:?}"
                    )
                });
            assert!(
                !warn_event.contains(REVOCATION_SUBJECT),
                "revocation warning must not leak the subject: {warn_event}"
            );
            assert!(
                !warn_event.contains(CLAIMS_CANARY),
                "revocation warning must not leak the claims canary: {warn_event}"
            );
            assert!(
                !warn_event.contains("claims") && !warn_event.contains("canary"),
                "revocation warning must not include claims JSON: {warn_event}"
            );
        }
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_public_plan_published_just_before_episode_expiry_keeps_socket_open() {
    run_bounded(async {
        let providers = provider_registry_with_tokens();
        let cookie = cookie_header(TOKEN_ROLE);
        let mut h = start_harness(
            "",
            sec_ctx(
                authorized_role_plan(&["otro"]),
                Arc::clone(&providers),
                Arc::new(authorized_role_policy(&["otro"])),
            ),
        )
        .await;
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("role-bearing principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        tokio::time::pause();

        let (entered_tx, mut entered_rx) = mpsc::unbounded_channel::<String>();
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        assert!(
            swap_policy(
                &h.state,
                PATH,
                gated_ctx(
                    "A",
                    entered_tx,
                    Arc::clone(&release),
                    granted_otro_decision(),
                    &providers,
                ),
            )
            .await,
            "gated plan A must publish"
        );

        // Fine 5 ms steps locate the entry tick within <5 ms so the 1.9 s
        // advance below stays safely inside the 2 s episode budget.
        let mut entered = false;
        for _ in 0..400 {
            advance_paused(Duration::from_millis(5)).await;
            while let Ok(tag) = entered_rx.try_recv() {
                if tag == "A" {
                    entered = true;
                }
            }
            if entered {
                break;
            }
        }
        assert!(entered, "gated plan A must be entered on a re-check tick");

        advance_paused(Duration::from_millis(1900)).await;
        wait_registry_len_paused(&h.path_registry, 1).await;
        assert_socket_open_paused(&mut client, "just before the episode deadline").await;

        assert!(
            swap_policy(&h.state, PATH, SecurityContext::from_plan(public_plan())).await,
            "Public plan must publish before the episode expiry"
        );

        // Advance past the episode deadline without relying on a new tick.
        advance_paused(Duration::from_millis(300)).await;
        wait_registry_len_paused(&h.path_registry, 1).await;
        assert_socket_open_paused(&mut client, "after the episode deadline with Public").await;

        // No later spurious revoke after the episode cleared.
        advance_paused(Duration::from_millis(1100)).await;
        wait_registry_len_paused(&h.path_registry, 1).await;
        assert_socket_open_paused(&mut client, "after a later tick with Public").await;
        tokio::time::resume();

        send_broadcast(&h.uri, "public-open").await;
        assert_eq!(recv_text(&mut client).await, "public-open");
        assert_eq!(
            h.path_registry.len(),
            1,
            "Public publication before expiry must keep the connection registered"
        );
        h.consumer.stop().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn ws_policy_revert_to_previously_granting_plan_reevaluates() {
    run_bounded(async {
        let providers = provider_registry_with_tokens();
        let cookie = cookie_header(TOKEN_ROLE);
        let allow = Arc::new(AtomicBool::new(true));
        let (flip_tx, mut flip_rx) = mpsc::unbounded_channel::<bool>();
        let flip_policy: Arc<dyn SecurityPolicy> = Arc::new(FlipPolicy {
            allow: Arc::clone(&allow),
            evaluated: flip_tx,
        });
        let original_ctx = sec_ctx(
            authorized_plan_with(Arc::clone(&flip_policy)),
            Arc::clone(&providers),
            flip_policy,
        );
        let revert_ctx = original_ctx.clone();
        let mut h = start_harness("", original_ctx).await;
        let (mut client, status) = connect_with(&h.uri, &[("Cookie", &cookie)])
            .await
            .expect("role-bearing principal must upgrade");
        assert_eq!(status, 101, "expected 101 upgrade");
        wait_registry_len(&h.path_registry, 1).await;

        // Drain/ignore the admission evaluation signal.
        while flip_rx.try_recv().is_ok() {}

        tokio::time::pause();

        let (b_entered_tx, mut b_entered_rx) = mpsc::unbounded_channel::<String>();
        let b_release = Arc::new(tokio::sync::Semaphore::new(0));
        assert!(
            swap_policy(
                &h.state,
                PATH,
                gated_ctx(
                    "B",
                    b_entered_tx,
                    Arc::clone(&b_release),
                    granted_otro_decision(),
                    &providers,
                ),
            )
            .await,
            "gated plan B must publish"
        );
        let _ = wait_entered_paused(&mut b_entered_rx, "B", 30, Duration::from_millis(100)).await;

        allow.store(false, Ordering::SeqCst);
        assert!(
            swap_policy(&h.state, PATH, revert_ctx).await,
            "reverted original plan must publish"
        );
        // Let B complete its stale Granted decision; the superseded
        // evaluation may be cancelled instead — either way B's outcome must
        // not keep the socket open.
        b_release.add_permits(1);

        let mut saw_false = false;
        let mut elapsed = Duration::ZERO;
        'steps: for step in 0..=19 {
            for _ in 0..100 {
                while let Ok(value) = flip_rx.try_recv() {
                    if !value {
                        saw_false = true;
                    }
                }
                if saw_false && h.path_registry.is_empty() {
                    break 'steps;
                }
                tokio::task::yield_now().await;
            }
            if step == 19 {
                break;
            }
            advance_paused(Duration::from_millis(100)).await;
            elapsed += Duration::from_millis(100);
        }
        assert!(
            saw_false,
            "reverted FlipPolicy must be re-evaluated with allow=false"
        );
        wait_registry_len_paused(&h.path_registry, 0).await;
        assert!(
            elapsed < Duration::from_secs(2),
            "revert close must precede the shared 2 s episode deadline: {elapsed:?}"
        );
        let close_code = poll_close_code_paused(&mut client, 200).await;
        assert_eq!(
            close_code,
            Some(1008),
            "reverted denying plan must close 1008 before the episode deadline"
        );
        tokio::time::resume();
        h.consumer.stop().await.unwrap();
    })
    .await;
}
