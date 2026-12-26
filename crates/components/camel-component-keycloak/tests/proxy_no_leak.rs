//! Proxy-leak regression for the public Keycloak client path (rc-0awot).
//!
//! Loopback-only fixture, no Docker and no external network: both the fake
//! Keycloak target (harness `HttpTestServer`) and the attacker-controlled
//! capture proxy (raw loopback listener) are bound to `127.0.0.1:0`.
//! `HTTP_PROXY` is set through the canonical
//! `camel_component_api::test_support::EnvGuard` before any client is built,
//! because reqwest snapshots the proxy environment at client-build time.
//!
//! The contract under test: with `HTTP_PROXY` configured, the PUBLIC
//! `KeycloakEndpointConfig::from_uri` (which builds its own DNS-pinned
//! no-proxy client) and the `hardened_http_client` helper must never deliver
//! the admin bearer token or the exchange body to a configured proxy. The
//! traffic must go direct to the loopback Keycloak target instead; a lookup
//! failure under `allow_internal = true` falls back to the unpinned no-proxy
//! client and still must not reach the proxy.

use std::io::{Read as _, Write as _};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use camel_auth::oauth2::TokenProvider;
use camel_auth::types::AuthError;
use camel_component_api::test_support::http::{HttpTestServer, Responder, Response};
use camel_component_api::test_support::{EnvGuard, PanicRuntimeObservability};
use camel_component_api::{Body, Exchange, Message, RuntimeObservability};
use camel_component_keycloak::{KeycloakAdminProducer, KeycloakEndpointConfig};
use tower::Service;

/// Bounded silence window: how long the capture proxy is observed before the
/// test concludes it received nothing.
const PROXY_QUIET_WINDOW: Duration = Duration::from_millis(400);

/// Bounded read budget on a captured proxy connection before the canned
/// response is written (keeps the red path fast and the test hang-free).
const CAPTURE_READ_BUDGET: Duration = Duration::from_secs(1);

/// Canned proxy response. `Connection: close` is structurally present, so the
/// client always sees a complete response (`lint-no-raw-http-test-server`).
const PROXY_RESPONSE: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

#[derive(Debug)]
struct FixedTokenProvider;

#[async_trait]
impl TokenProvider for FixedTokenProvider {
    async fn get_token(&self) -> Result<String, AuthError> {
        Ok("leaky-admin-bearer-token".to_string())
    }
}

fn test_rt() -> Arc<dyn RuntimeObservability> {
    Arc::new(PanicRuntimeObservability)
}

/// Set the proxy environment deterministically before any reqwest client is
/// built: clear the escape hatches (`NO_PROXY`, `ALL_PROXY`, `HTTPS_PROXY`
/// and their lowercase spellings), then point `HTTP_PROXY` at the capture
/// listener.
fn arm_proxy_env(proxy_url: &str) -> EnvGuard {
    let mut guard = EnvGuard::remove("NO_PROXY");
    guard
        .and_remove("no_proxy")
        .and_remove("ALL_PROXY")
        .and_remove("all_proxy")
        .and_remove("HTTPS_PROXY")
        .and_remove("https_proxy");
    guard.and_set("HTTP_PROXY", proxy_url.to_string());
    guard
}

/// Raw loopback capture listener posing as an HTTP proxy.
///
/// Accepts connections, drains whatever the client sends (bounded), replies
/// with a canned 200, and reports the captured bytes over a channel so the
/// test can prove the proxy received nothing.
fn capture_proxy() -> (SocketAddr, std::sync::mpsc::Receiver<Vec<u8>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind capture proxy");
    let addr = listener.local_addr().expect("capture proxy address");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut captured = Vec::new();
                let mut chunk = [0u8; 2048];
                let _ = stream.set_read_timeout(Some(CAPTURE_READ_BUDGET));
                loop {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => captured.extend_from_slice(&chunk[..n]),
                    }
                }
                let _ = stream.write_all(PROXY_RESPONSE);
                let _ = stream.flush();
                let _ = tx.send(captured);
            });
        }
    });
    (addr, rx)
}

/// Bounded wait on the capture channel: `None` means the proxy stayed silent
/// for the whole window (the security contract), `Some(bytes)` means Keycloak
/// traffic reached the configured proxy (the leak).
async fn proxy_capture(rx: std::sync::mpsc::Receiver<Vec<u8>>) -> Option<Vec<u8>> {
    tokio::task::spawn_blocking(move || rx.recv_timeout(PROXY_QUIET_WINDOW).ok()) // allow-test-wait: joined closure is deadline-bounded by recv_timeout(PROXY_QUIET_WINDOW); purely in-memory
        .await
        .expect("capture waiter")
}

#[tokio::test]
async fn admin_producer_never_sends_credentials_through_configured_proxy() {
    let kc = HttpTestServer::start(Responder::Fixed(Response::ok(b"{}".to_vec())))
        .await
        .expect("fake keycloak target");
    let (proxy_addr, leaked_rx) = capture_proxy();
    let _env = arm_proxy_env(&format!("http://{proxy_addr}"));

    let server_url = format!("http://{}", kc.local_addr());

    let config = KeycloakEndpointConfig::from_uri(
        "keycloak:admin?operation=createUser&realm=test",
        &server_url,
        true, // allow_internal: loopback-only fixture
        Arc::new(FixedTokenProvider),
    )
    .expect("endpoint config resolves");
    let camel_component_keycloak::KeycloakEndpointConfig::Admin(admin) = config else {
        panic!("expected Admin endpoint config");
    };

    let mut producer = KeycloakAdminProducer::new(admin, test_rt());
    let exchange = Exchange::new(Message::new(Body::Text("sensitive-body".to_string())));
    let result = producer.call(exchange).await;
    assert!(
        result.is_ok(),
        "producer must reach the loopback target directly, got: {:?}",
        result.err()
    );

    // The fake Keycloak target saw the request — with the bearer header and
    // the exchange body — proving the direct path still works.
    let recorded = kc.recorded();
    assert_eq!(
        recorded.len(),
        1,
        "exactly one request must reach the target"
    );
    let auth = recorded[0]
        .headers
        .iter()
        .find(|(name, _)| name == "authorization")
        .map(|(_, value)| value.clone());
    assert_eq!(
        auth.as_deref(),
        Some("Bearer leaky-admin-bearer-token"),
        "bearer token must ride the direct request"
    );
    assert!(
        String::from_utf8_lossy(&recorded[0].body).contains("sensitive-body"),
        "exchange body must ride the direct request"
    );

    // The security contract: the configured proxy receives NOTHING.
    let leaked = proxy_capture(leaked_rx).await;
    assert!(
        leaked.is_none(),
        "bearer token and body reached the configured proxy: {:?}",
        leaked.as_deref().map(String::from_utf8_lossy)
    );
}

#[tokio::test]
async fn hardened_http_client_ignores_environment_proxy() {
    let kc = HttpTestServer::start(Responder::Fixed(Response::ok(b"{}".to_vec())))
        .await
        .expect("fake keycloak target");
    let (proxy_addr, leaked_rx) = capture_proxy();
    let _env = arm_proxy_env(&format!("http://{proxy_addr}"));

    let http = camel_component_keycloak::hardened_http_client().expect("hardened client builds");
    let url = format!("http://{}", kc.local_addr());
    let response = http
        .get(&url)
        .send()
        .await
        .expect("direct request succeeds");
    assert!(response.status().is_success());

    let recorded = kc.recorded();
    assert_eq!(
        recorded.len(),
        1,
        "the hardened client must reach the target directly"
    );

    let leaked = proxy_capture(leaked_rx).await;
    assert!(
        leaked.is_none(),
        "hardened client traffic reached the configured proxy: {:?}",
        leaked.as_deref().map(String::from_utf8_lossy)
    );
}

#[tokio::test]
async fn from_uri_fallback_ignores_environment_proxy() {
    let (proxy_addr, leaked_rx) = capture_proxy();
    let _env = arm_proxy_env(&format!("http://{proxy_addr}"));

    let config = KeycloakEndpointConfig::from_uri(
        "keycloak:admin?operation=createUser&realm=test",
        "http://nonexistent.invalid:8080",
        true, // allow_internal: lookup failure falls back to the unpinned no-proxy client
        Arc::new(FixedTokenProvider),
    )
    .expect("endpoint config falls back on lookup failure");
    let KeycloakEndpointConfig::Admin(admin) = config else {
        panic!("expected Admin endpoint config");
    };

    let mut producer = KeycloakAdminProducer::new(admin, test_rt());
    let exchange = Exchange::new(Message::new(Body::Text("sensitive-body".to_string())));
    let result = producer.call(exchange).await;
    assert!(
        result.is_err(),
        "the unresolvable target must fail instead of reaching the proxy, got: {result:?}"
    );

    let leaked = proxy_capture(leaked_rx).await;
    assert!(
        leaked.is_none(),
        "fallback client traffic reached the configured proxy: {:?}",
        leaked.as_deref().map(String::from_utf8_lossy)
    );
}
