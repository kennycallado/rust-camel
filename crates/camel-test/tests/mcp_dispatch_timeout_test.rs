//! Task 1.3 — a real MCP tool route must stop at the next step boundary when
//! the adapter's dispatch timeout expires and the caller gives up (bd rc-29t24
//! cancellation contract).
//!
//! The harness runs the real pipeline (`mcp:` consumer lowered and started by
//! `CamelTestContext`) with a two-step route: step 1 holds the exchange until
//! the test releases it, step 2 counts and signals. The client is a raw
//! JSON-RPC POST so the structured timeout error is asserted at the wire.
//! Before the bridge fix the route runs to completion after the caller gave
//! up — step 2 runs and `mock:done` records the exchange.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use camel_api::Exchange;
use camel_builder::{RouteBuilder, StepAccumulator};
use camel_component_mcp::McpServerRegistry;
use camel_component_mcp::component::McpComponent;
use camel_component_mcp::config::{McpGlobalConfig, McpServerConfig};
use camel_test::CamelTestContext;
use tokio::sync::Notify;
use tokio::time::timeout;

/// One parsed raw HTTP JSON-RPC reply.
struct RawJsonRpc {
    /// The JSON-RPC response body (parsed JSON).
    value: serde_json::Value,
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

/// TOML-side server config with a 1 s dispatch bound.
fn server_cfg(bind: &str) -> McpServerConfig {
    serde_json::from_value(serde_json::json!({
        "bind": bind,
        "security_policy": {"require": "auth"},
        "dispatch_timeout_secs": 1,
    }))
    .expect("valid server config")
}

fn component_with_server(name: &str, cfg: &McpServerConfig) -> McpComponent {
    let mut servers = HashMap::new();
    servers.insert(name.to_string(), cfg.clone());
    McpComponent::new(McpGlobalConfig {
        servers,
        remotes: HashMap::new(),
    })
}

/// POST one JSON-RPC message to the server's `/mcp` route, returning the
/// parsed JSON-RPC reply body. `Connection: close` makes the reply
/// EOF-terminated so no chunked/length parsing is needed.
async fn raw_json_rpc_post(
    addr: SocketAddr,
    body: &serde_json::Value,
    extra_headers: &[(&str, &str)],
) -> RawJsonRpc {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let payload = body.to_string();
    // Streamable HTTP requires Accept to name both JSON and SSE, and the
    // `_meta` protocolVersion must be mirrored by the MCP-Protocol-Version
    // header (rmcp's stateless request validation).
    let mut request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\n\
         MCP-Protocol-Version: 2026-07-28\r\nConnection: close\r\n\
         Content-Length: {}\r\n",
        payload.len()
    );
    for (name, value) in extra_headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(&payload);

    let mut stream = timeout(Duration::from_secs(5), tokio::net::TcpStream::connect(addr))
        .await
        .expect("tcp connect to MCP listener timed out after 5s")
        .expect("connect to listener");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write JSON-RPC request");
    let mut raw = Vec::new();
    timeout(Duration::from_secs(10), stream.read_to_end(&mut raw))
        .await
        .expect("read reply to EOF timed out after 10s")
        .expect("read reply to EOF");
    // Body follows the blank line separating the HTTP head from the payload.
    let text = String::from_utf8_lossy(&raw);
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_owned())
        .unwrap_or_default();
    let value = serde_json::from_str(&body).expect("reply body must be JSON");
    RawJsonRpc { value }
}

/// A `tools/call` JSON-RPC request carrying the per-request protocol version
/// and client capabilities in `_meta` (the stateless authorizer; no session
/// header is sent).
fn tools_call(name: &str, arguments: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {
            "name": name,
            "arguments": arguments,
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn expired_dispatch_does_not_run_later_steps() {
    let bind = "127.0.0.85:0";
    let cfg = server_cfg(bind);
    let component = component_with_server("crm", &cfg);

    let h = CamelTestContext::builder()
        .with_component(component)
        .with_mock()
        .build()
        .await;

    let entered = Arc::new(AtomicUsize::new(0));
    let later = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(Notify::new());
    let later_ran = Arc::new(Notify::new());

    let step_entered = Arc::clone(&entered);
    let step_gate = Arc::clone(&gate);
    let step_later = Arc::clone(&later);
    let step_later_ran = Arc::clone(&later_ran);

    let uri = format!(
        "mcp:crm/tool/lookup?schema={}",
        encoded(&id_schema().to_string())
    );
    let route = RouteBuilder::from(&uri)
        .route_id("mcp-dispatch-timeout-target")
        .process(move |ex: Exchange| {
            let entered = Arc::clone(&step_entered);
            let gate = Arc::clone(&step_gate);
            async move {
                entered.fetch_add(1, Ordering::SeqCst);
                gate.notified().await;
                Ok(ex)
            }
        })
        .process(move |ex: Exchange| {
            let later = Arc::clone(&step_later);
            let later_ran = Arc::clone(&step_later_ran);
            async move {
                later.fetch_add(1, Ordering::SeqCst);
                later_ran.notify_one();
                Ok(ex)
            }
        })
        .to("mock:done")
        .build()
        .expect("route must build");

    h.add_route(route).await.expect("route must register");
    h.start().await;

    let addr = McpServerRegistry::global()
        .get_or_spawn(bind, &cfg)
        .await
        .expect("shared listener")
        .local_addr;

    let response = raw_json_rpc_post(
        addr,
        &tools_call("lookup", serde_json::json!({ "id": "42" })),
        &[("Mcp-Method", "tools/call"), ("Mcp-Name", "lookup")],
    )
    .await;

    assert_eq!(
        response.value["error"]["code"],
        serde_json::json!(-32603),
        "the expiry must surface as the existing internal_error, got {}",
        response.value
    );
    assert!(
        response.value["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("route did not reply within the dispatch timeout"),
        "the error must name the dispatch timeout, got {}",
        response.value
    );

    assert_eq!(
        entered.load(Ordering::SeqCst),
        1,
        "the exchange must be inside the gated first step when the caller gave up"
    );

    gate.notify_one();
    let late = timeout(Duration::from_secs(2), later_ran.notified()).await;
    assert!(late.is_err(), "the later step ran after the caller gave up");
    assert_eq!(
        later.load(Ordering::SeqCst),
        0,
        "the later step ran after the caller gave up"
    );

    h.mock()
        .get_endpoint("done")
        .expect("mock endpoint must exist")
        .assert_exchange_count(0)
        .await;

    h.stop().await;
}
