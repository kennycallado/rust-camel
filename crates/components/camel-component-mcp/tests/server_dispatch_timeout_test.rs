//! Task 1.3 — behavioral coverage for the server dispatch timeout.
//!
//! The server is the real thing: `McpServerRegistry::get_or_spawn` mounts the
//! rmcp server adapter (no mock) and each test binds its own loopback IP (repo
//! convention for the process-global registry). This file binds
//! `127.0.0.81`–`127.0.0.84` in its own process; `skills_extension_test.rs`
//! documents the same range for itself, but it is a distinct test binary and
//! the registry is per-process with `:0` ports, so there is no runtime
//! collision. Routes are hand-owned
//! `ConsumerContext` channels — the test acts as the route's pipeline and
//! holds the dispatched envelope for as long as the assertion needs.
//!
//! The stalled tests hold the envelope binding until their last assertion on
//! purpose: dropping `reply_tx` would complete `send_and_wait` with
//! `ChannelClosed` before the disarm, cancelling the token through the drop
//! guard and masking the defect this file reproduces (the adapter's expiry
//! alone does not cancel the route today). The client call therefore runs in
//! a spawned task.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use camel_api::Body;
use camel_component_api::consumer::ExchangeEnvelope;
use camel_component_api::test_support::timeout_wait;
use camel_component_api::{
    Component, Consumer, ConsumerContext, NoOpComponentContext, NoopRuntimeObservability,
    RuntimeObservability,
};
use camel_component_mcp::McpServerRegistry;
use camel_component_mcp::component::McpComponent;
use camel_component_mcp::config::{McpGlobalConfig, McpServerConfig};
use rmcp::ClientLifecycleMode;
use rmcp::model::{CallToolRequestParams, ProtocolVersion, ReadResourceRequestParams};
use rmcp::service::ClientServiceExt;
use rmcp::transport::streamable_http_client::{
    StreamableHttpClientTransport, StreamableHttpClientTransportConfig,
};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

fn rt() -> Arc<dyn RuntimeObservability> {
    Arc::new(NoopRuntimeObservability)
}

/// URL-encode a value for a query parameter (the DSL lowering channel).
fn encoded(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// The tool's input schema: `{"id": string}` required.
fn id_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": { "id": { "type": "string" } },
        "required": ["id"]
    })
}

/// Server config with the bind's configured dispatch timeout.
fn server_cfg(bind: &str, dispatch_timeout_secs: u64) -> McpServerConfig {
    serde_json::from_value(serde_json::json!({
        "bind": bind,
        "security_policy": {"require": "auth"},
        "dispatch_timeout_secs": dispatch_timeout_secs,
    }))
    .expect("valid server config")
}

/// A component configured with one `crm` server on `cfg.bind`.
fn component_with_server(name: &str, cfg: &McpServerConfig) -> McpComponent {
    let mut servers = HashMap::new();
    servers.insert(name.to_string(), cfg.clone());
    McpComponent::new(McpGlobalConfig {
        servers,
        remotes: HashMap::new(),
    })
}

/// Create the consumer for a consumer-shaped URI (endpoint + consumer).
fn consumer_for(component: &McpComponent, uri: &str) -> Box<dyn Consumer> {
    let endpoint = component
        .create_endpoint(uri, &NoOpComponentContext)
        .expect("endpoint creation must succeed");
    endpoint
        .create_consumer(rt())
        .expect("consumer creation must succeed")
}

/// A hand-owned route channel: the test acts as the route's pipeline.
fn test_context() -> (ConsumerContext, mpsc::Receiver<ExchangeEnvelope>) {
    let (tx, rx) = mpsc::channel::<ExchangeEnvelope>(16);
    let ctx = ConsumerContext::new(tx, CancellationToken::new(), "test-route".to_string());
    (ctx, rx)
}

/// A fresh discover-lifecycle rmcp host client against the listener.
async fn rmcp_client(
    addr: SocketAddr,
) -> rmcp::service::RunningService<rmcp::service::RoleClient, ()> {
    let transport = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(format!("http://{addr}/mcp")),
    );
    ().serve_with_lifecycle(
        transport,
        ClientLifecycleMode::Discover {
            preferred_versions: vec![ProtocolVersion::V_2026_07_28],
        },
    )
    .await
    .expect("discover-lifecycle connect against the component server")
}

/// Arguments for the `lookup` tool.
fn lookup_arguments() -> serde_json::Map<String, serde_json::Value> {
    serde_json::json!({ "id": "42" })
        .as_object()
        .cloned()
        .expect("arguments are an object")
}

#[tokio::test]
async fn expired_dispatch_cancels_the_route_exchange() {
    let bind = "127.0.0.81:0";
    let cfg = server_cfg(bind, 1);
    let component = component_with_server("crm", &cfg);

    let mut consumer = consumer_for(
        &component,
        &format!(
            "mcp:crm/tool/lookup?schema={}",
            encoded(&id_schema().to_string())
        ),
    );
    let (ctx, mut rx) = test_context();
    consumer.start(ctx).await.expect("tool consumer must start");

    let addr = McpServerRegistry::global()
        .get_or_spawn(bind, &cfg)
        .await
        .expect("shared listener")
        .local_addr;
    let client = rmcp_client(addr).await;

    let mut params = CallToolRequestParams::new("lookup");
    params.arguments = Some(lookup_arguments());
    let peer = client.peer().clone();
    let call = tokio::spawn(async move { peer.call_tool(params).await });

    let envelope = timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("the route must receive the tool invocation within 2s")
        .expect("route channel alive");
    let token = envelope
        .exchange
        .dispatch_cancel()
        .expect("dispatch marker present");

    let joined = timeout(Duration::from_secs(5), call)
        .await
        .expect("the client call must resolve within 5s")
        .expect("client task must join");
    let error = joined.expect_err("a stalled route must answer the client with an error");
    let message = error.to_string();
    assert!(
        message.contains("route did not reply within the dispatch timeout"),
        "expected the dispatch-timeout error naming the route, got: {message}"
    );

    timeout(Duration::from_secs(5), token.cancelled())
        .await
        .expect("the dispatch must cancel once the adapter gave up");

    consumer.stop().await.expect("clean stop");
}

#[tokio::test]
async fn expired_resource_dispatch_cancels_the_route_exchange() {
    let bind = "127.0.0.82:0";
    let cfg = server_cfg(bind, 1);
    let component = component_with_server("crm", &cfg);

    let mut consumer = consumer_for(&component, "mcp:crm/resource/customers?uri=crm://customers");
    let (ctx, mut rx) = test_context();
    consumer
        .start(ctx)
        .await
        .expect("customers resource consumer must start");

    let addr = McpServerRegistry::global()
        .get_or_spawn(bind, &cfg)
        .await
        .expect("shared listener")
        .local_addr;
    let client = rmcp_client(addr).await;

    let peer = client.peer().clone();
    let call = tokio::spawn(async move {
        peer.read_resource(ReadResourceRequestParams::new("crm://customers"))
            .await
    });

    let envelope = timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("the route must receive the resource read within 2s")
        .expect("route channel alive");
    let token = envelope
        .exchange
        .dispatch_cancel()
        .expect("dispatch marker present");

    let joined = timeout(Duration::from_secs(5), call)
        .await
        .expect("the client call must resolve within 5s")
        .expect("client task must join");
    let error = joined.expect_err("a stalled route must answer the client with an error");
    let message = error.to_string();
    assert!(
        message
            .contains("resource 'crm://customers' route did not reply within the dispatch timeout"),
        "expected the dispatch-timeout error naming the resource, got: {message}"
    );

    timeout(Duration::from_secs(5), token.cancelled())
        .await
        .expect("the dispatch must cancel once the adapter gave up");

    consumer.stop().await.expect("clean stop");
}

#[tokio::test]
async fn route_answering_inside_the_bound_is_unchanged() {
    let bind = "127.0.0.83:0";
    let cfg = server_cfg(bind, 5);
    let component = component_with_server("crm", &cfg);

    let mut consumer = consumer_for(
        &component,
        &format!(
            "mcp:crm/tool/lookup?schema={}",
            encoded(&id_schema().to_string())
        ),
    );
    let (ctx, mut rx) = test_context();
    consumer.start(ctx).await.expect("tool consumer must start");

    let addr = McpServerRegistry::global()
        .get_or_spawn(bind, &cfg)
        .await
        .expect("shared listener")
        .local_addr;
    let client = rmcp_client(addr).await;

    // Route pipeline: answer the invocation deterministically and hand the
    // dispatched exchange's cancellation token back to the test.
    let route = tokio::spawn(async move {
        let envelope = timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("the route must receive the tool invocation within 2s")
            .expect("route channel alive");
        let mut out = envelope.exchange;
        out.input.body = Body::Text("lookup-ok:42".to_string());
        let token = out.dispatch_cancel().expect("dispatch marker present");
        envelope
            .reply_tx
            .expect("reply channel present")
            .send(Ok(out))
            .expect("tool route reply");
        token
    });

    let mut params = CallToolRequestParams::new("lookup");
    params.arguments = Some(lookup_arguments());
    let answer = client
        .peer()
        .call_tool(params)
        .await
        .expect("tools/call must succeed");
    assert_eq!(
        answer.content[0]
            .as_text()
            .expect("text content block")
            .text,
        "lookup-ok:42",
        "tools/call must return the route's processed body"
    );

    let token = timeout_wait("the answering route task", Duration::from_secs(2), route)
        .await
        .expect("route task must join");

    // Drain one further bounded client round-trip so the reply path has
    // fully unwound before observing the marker.
    let listed = timeout_wait(
        "tools/list after the reply",
        Duration::from_secs(5),
        client.peer().list_tools(None),
    )
    .await
    .expect("tools/list must succeed");
    assert!(
        listed.tools.iter().any(|tool| tool.name == "lookup"),
        "the lookup tool must still be listed"
    );

    assert!(
        !token.is_cancelled(),
        "a route answering inside the bound must not be cancelled"
    );

    consumer.stop().await.expect("clean stop");
}

#[tokio::test]
async fn dispatch_timeout_is_read_from_config() {
    let bind = "127.0.0.84:0";
    let cfg = server_cfg(bind, 1);
    let component = component_with_server("crm", &cfg);

    let mut consumer = consumer_for(
        &component,
        &format!(
            "mcp:crm/tool/lookup?schema={}",
            encoded(&id_schema().to_string())
        ),
    );
    let (ctx, mut rx) = test_context();
    consumer.start(ctx).await.expect("tool consumer must start");

    let addr = McpServerRegistry::global()
        .get_or_spawn(bind, &cfg)
        .await
        .expect("shared listener")
        .local_addr;
    let client = rmcp_client(addr).await;

    let mut params = CallToolRequestParams::new("lookup");
    params.arguments = Some(lookup_arguments());
    let peer = client.peer().clone();
    let call = tokio::spawn(async move { peer.call_tool(params).await });

    let envelope = timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("the route must receive the tool invocation within 2s")
        .expect("route channel alive");

    let joined = timeout(Duration::from_secs(5), call)
        .await
        .expect("the configured 1 s bound, not the 10 s default, must drive the expiry")
        .expect("client task must join");
    let error = joined.expect_err("a stalled route must answer the client with an error");
    let message = error.to_string();
    assert!(
        message.contains("route did not reply within the dispatch timeout"),
        "expected the dispatch-timeout error naming the route, got: {message}"
    );

    consumer.stop().await.expect("clean stop");
    drop(envelope);
}
