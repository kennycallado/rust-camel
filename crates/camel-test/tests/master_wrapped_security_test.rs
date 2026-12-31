//! Regression guard for `master-wrapped-security`: a loopback wrapped HTTP
//! delegate with no security declaration must serve after leadership is
//! acquired.
//!
//! Also covers real-HTTP-delegate security forwarding: a `master:`-wrapped
//! HTTP route declaring an authenticator or a roles policy enforces the
//! security plan at the delegate boundary (401/403/200, no body execution on
//! denial) once leadership is acquired.

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use camel_api::NoopPlatformService;
use camel_api::Value;
use camel_api::security_policy::{CredentialSource, SecurityPolicyConfig};
use camel_auth::{ProviderRegistry, RolePolicy, TokenAuthenticator};
use camel_builder::{RouteBuilder, StepAccumulator};
use camel_component_api::ComponentBundle;
use camel_component_http::HttpComponent;
use camel_component_log::LogComponent;
use camel_component_mock::{MockComponent, MockEndpointInner};
use camel_core::{CamelContext, RouteDefinition};
use camel_master::MasterBundle;
use camel_test::SecurityConfigFixture;
use reqwest::{Client, StatusCode};
use support::stage_http_listener;

const VALID_TOKEN: &str = "Bearer test-token-idp-e2e";

async fn build_context(mock: &MockComponent) -> CamelContext {
    let build_future = CamelContext::builder()
        .platform_service(Arc::new(NoopPlatformService::default()))
        .build();
    let mut ctx = tokio::time::timeout(Duration::from_secs(10), build_future)
        .await
        .expect("context build within deadline")
        .expect("context build succeeds");

    MasterBundle::from_toml(toml::Value::Table(toml::map::Map::new()))
        .expect("empty master bundle parses")
        .register_all(&mut ctx);
    ctx.register_component(HttpComponent::new());
    ctx.register_component(LogComponent::new());
    ctx.register_component(mock.clone());
    ctx
}

async fn add_and_start(ctx: &mut CamelContext, route: RouteDefinition) {
    let add_future = ctx.add_route_definition(route);
    tokio::time::timeout(Duration::from_secs(10), add_future)
        .await
        .expect("add_route_definition within deadline")
        .expect("route definition accepted");

    let start_future = ctx.start();
    tokio::time::timeout(Duration::from_secs(10), start_future)
        .await
        .expect("ctx.start within deadline")
        .expect("context starts");
}

async fn stop_context(mut ctx: CamelContext) {
    let stop_future = ctx.stop();
    tokio::time::timeout(Duration::from_secs(10), stop_future)
        .await
        .expect("ctx.stop within deadline")
        .expect("context stops");
}

fn build_client() -> Client {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("HTTP client built with ambient proxy and redirects disabled")
}

fn fixture_provider() -> (Arc<ProviderRegistry>, Arc<dyn TokenAuthenticator>) {
    let fixture = SecurityConfigFixture::single_static_provider("idp-e2e");
    let registry = Arc::new(fixture.providers());
    let entry = registry
        .resolve("idp-e2e")
        .expect("fixture provider idp-e2e");
    let authenticator: Arc<dyn TokenAuthenticator> = Arc::clone(&entry.authenticator);
    (registry, authenticator)
}

fn secured_route_body(route: RouteBuilder) -> RouteBuilder {
    route
        .set_body(Value::String("ok".into()))
        .set_header("CamelHttpResponseCode", Value::Number(200.into()))
        .to("mock:result".to_string())
}

struct BoundedResponse {
    status: StatusCode,
    body: String,
    count: usize,
}

/// Send a request until the delegate produces a decisive response. Connection
/// errors and pre-registration 404s (no route body execution yet) are the only
/// retryable outcomes; the entire loop shares one five-second deadline.
async fn bounded_first_response(
    client: &Client,
    url: &str,
    token: Option<&str>,
    inbox: &Arc<MockEndpointInner>,
) -> BoundedResponse {
    // (last observed status, last observed mock count); the status is recorded
    // as soon as headers arrive so a stalled body read or inbox-lock wait
    // cannot hide it from the outer-timeout diagnostic.
    let last = Mutex::new((None::<u16>, 0usize));
    let outcome = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let mut request = client.get(url);
            if let Some(value) = token {
                request = request.header("Authorization", value);
            }
            match request.send().await {
                Err(error) if error.is_connect() => {
                    let count = inbox.received_count().await;
                    last.lock().expect("last-response lock").1 = count;
                }
                Err(error) => {
                    panic!("request to {url} failed with non-connect error: {error}")
                }
                Ok(response) => {
                    let status = response.status();
                    last.lock().expect("last-response lock").0 = Some(status.as_u16());
                    let body = response.text().await.unwrap_or_else(|error| {
                        panic!("body read failed for {url} (status {status}): {error}")
                    });
                    let count = inbox.received_count().await;
                    last.lock().expect("last-response lock").1 = count;
                    let retryable = status == StatusCode::NOT_FOUND && count == 0;
                    if !retryable {
                        return BoundedResponse {
                            status,
                            body,
                            count,
                        };
                    }
                }
            }
            tokio::task::yield_now().await;
        }
    })
    .await;

    match outcome {
        Ok(response) => response,
        Err(_elapsed) => {
            let (last_status, count) = *last.lock().expect("last-response lock");
            panic!(
                "no decisive response from {url} within 5s (last status: {last_status:?}, mock count: {count})"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn loopback_master_http_public_delegate_serves_after_leadership() {
    let port = tokio::time::timeout(Duration::from_secs(10), stage_http_listener("127.0.0.1"))
        .await
        .expect("staged listener within deadline");

    let build_future = CamelContext::builder()
        .platform_service(Arc::new(NoopPlatformService::default()))
        .build();
    let mut ctx = tokio::time::timeout(Duration::from_secs(10), build_future)
        .await
        .expect("context build within deadline")
        .expect("context build succeeds");

    MasterBundle::from_toml(toml::Value::Table(toml::map::Map::new()))
        .expect("empty master bundle parses")
        .register_all(&mut ctx);
    ctx.register_component(HttpComponent::new());
    ctx.register_component(LogComponent::new());

    let uri = format!("master:wrapguard:http://127.0.0.1:{port}/x");
    let route = RouteBuilder::from(&uri)
        .route_id("master-wrap-guard")
        .set_body(Value::String("ok".into()))
        .set_header("CamelHttpResponseCode", Value::Number(200.into()))
        .to("log:info?showBody=false")
        .build()
        .expect("wrapped route builds");

    let add_future = ctx.add_route_definition(route);
    tokio::time::timeout(Duration::from_secs(10), add_future)
        .await
        .expect("add_route_definition within deadline")
        .expect("route definition accepted");

    let start_future = ctx.start();
    tokio::time::timeout(Duration::from_secs(10), start_future)
        .await
        .expect("ctx.start within deadline")
        .expect("context starts");

    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("HTTP client built with ambient proxy and redirects disabled");
    let url = format!("http://127.0.0.1:{port}/x");
    let body = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(resp) = client.get(&url).send().await {
                let status = resp.status();
                if let Ok(body) = resp.text().await
                    && status == 200
                {
                    return body;
                }
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("delegate served status 200 within 5s deadline");
    assert!(
        body.contains("ok"),
        "expected body to contain \"ok\", got {body:?}"
    );

    stop_context(ctx).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn wrapped_master_http_authenticated_rejects_missing_credential() {
    let port = tokio::time::timeout(Duration::from_secs(10), stage_http_listener("127.0.0.1"))
        .await
        .expect("staged listener within deadline");

    let mock = MockComponent::new();
    let mut ctx = build_context(&mock).await;
    let (registry, authenticator) = fixture_provider();

    let uri = format!("master:wrapsec-auth:http://127.0.0.1:{port}/x");
    let route = secured_route_body(
        RouteBuilder::from(&uri)
            .route_id("master-wrap-sec-auth")
            .security_authenticator(Arc::clone(&authenticator))
            .provider_registry(Arc::clone(&registry)),
    )
    .build()
    .expect("wrapped secured route builds");
    add_and_start(&mut ctx, route).await;

    let inbox = mock
        .get_endpoint("result")
        .expect("result mock endpoint registered");
    let client = build_client();
    let url = format!("http://127.0.0.1:{port}/x");
    let response = bounded_first_response(&client, &url, None, &inbox).await;

    assert_eq!(
        response.status,
        StatusCode::UNAUTHORIZED,
        "request without Authorization must be unauthenticated"
    );
    assert_eq!(
        response.count, 0,
        "denied request must not reach the route body"
    );

    stop_context(ctx).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn wrapped_master_http_authenticated_accepts_valid_credential() {
    let port = tokio::time::timeout(Duration::from_secs(10), stage_http_listener("127.0.0.1"))
        .await
        .expect("staged listener within deadline");

    let mock = MockComponent::new();
    let mut ctx = build_context(&mock).await;
    let (registry, authenticator) = fixture_provider();

    let uri = format!("master:wrapsec-auth:http://127.0.0.1:{port}/x");
    let route = secured_route_body(
        RouteBuilder::from(&uri)
            .route_id("master-wrap-sec-auth")
            .security_authenticator(Arc::clone(&authenticator))
            .provider_registry(Arc::clone(&registry)),
    )
    .build()
    .expect("wrapped secured route builds");
    add_and_start(&mut ctx, route).await;

    let inbox = mock
        .get_endpoint("result")
        .expect("result mock endpoint registered");
    let client = build_client();
    let url = format!("http://127.0.0.1:{port}/x");
    let response = bounded_first_response(&client, &url, Some(VALID_TOKEN), &inbox).await;

    assert_eq!(
        response.status,
        StatusCode::OK,
        "valid fixture token must be authenticated and served"
    );
    assert!(
        response.body.contains("ok"),
        "expected body to contain \"ok\", got {:?}",
        response.body
    );
    assert_eq!(
        response.count, 1,
        "granted request must run the route body exactly once"
    );

    stop_context(ctx).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn wrapped_master_http_authorized_denies_principal() {
    let port = tokio::time::timeout(Duration::from_secs(10), stage_http_listener("127.0.0.1"))
        .await
        .expect("staged listener within deadline");

    let mock = MockComponent::new();
    let mut ctx = build_context(&mock).await;
    let (registry, authenticator) = fixture_provider();

    let policy = RolePolicy::new(vec!["admin".to_string()], true);
    let config = SecurityPolicyConfig::new(policy)
        .with_credential_sources(vec![CredentialSource::AuthorizationHeader]);
    let uri = format!("master:wrapsec-deny:http://127.0.0.1:{port}/x");
    let route = secured_route_body(
        RouteBuilder::from(&uri)
            .route_id("master-wrap-sec-deny")
            .security_policy(config)
            .security_authenticator(Arc::clone(&authenticator))
            .provider_registry(Arc::clone(&registry)),
    )
    .build()
    .expect("wrapped secured route builds");
    add_and_start(&mut ctx, route).await;

    let inbox = mock
        .get_endpoint("result")
        .expect("result mock endpoint registered");
    let client = build_client();
    let url = format!("http://127.0.0.1:{port}/x");
    let response = bounded_first_response(&client, &url, Some(VALID_TOKEN), &inbox).await;

    assert_eq!(
        response.status,
        StatusCode::FORBIDDEN,
        "principal without the admin role must be denied"
    );
    assert_eq!(
        response.count, 0,
        "denied request must not reach the route body"
    );

    stop_context(ctx).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn wrapped_master_http_authorized_serves_granted_principal() {
    let port = tokio::time::timeout(Duration::from_secs(10), stage_http_listener("127.0.0.1"))
        .await
        .expect("staged listener within deadline");

    let mock = MockComponent::new();
    let mut ctx = build_context(&mock).await;
    let (registry, authenticator) = fixture_provider();

    let policy = RolePolicy::new(vec!["test-role".to_string()], true);
    let config = SecurityPolicyConfig::new(policy)
        .with_credential_sources(vec![CredentialSource::AuthorizationHeader]);
    let uri = format!("master:wrapsec-grant:http://127.0.0.1:{port}/x");
    let route = secured_route_body(
        RouteBuilder::from(&uri)
            .route_id("master-wrap-sec-grant")
            .security_policy(config)
            .security_authenticator(Arc::clone(&authenticator))
            .provider_registry(Arc::clone(&registry)),
    )
    .build()
    .expect("wrapped secured route builds");
    add_and_start(&mut ctx, route).await;

    let inbox = mock
        .get_endpoint("result")
        .expect("result mock endpoint registered");
    let client = build_client();
    let url = format!("http://127.0.0.1:{port}/x");
    let response = bounded_first_response(&client, &url, Some(VALID_TOKEN), &inbox).await;

    assert_eq!(
        response.status,
        StatusCode::OK,
        "fixture token with test-role must be authorized"
    );
    assert!(
        response.body.contains("ok"),
        "expected body to contain \"ok\", got {:?}",
        response.body
    );
    assert_eq!(
        response.count, 1,
        "granted request must run the route body exactly once"
    );

    stop_context(ctx).await;
}
