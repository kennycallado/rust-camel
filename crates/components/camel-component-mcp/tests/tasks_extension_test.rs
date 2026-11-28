//! Tasks extension wire tests (Tasks 1.5, 1.6, 1.7, and 1.8).
//!
//! The server is the real thing: `McpServerRegistry::get_or_spawn` mounts the
//! rmcp server adapter (no mock). `server/discover`, the `tasks/*` methods,
//! and `tools/call` are driven with raw HTTP JSON-RPC POSTs so the wire shape
//! of the capabilities, the task lifecycle states, and the JSON-RPC error
//! codes are what the assertions see (HTTP status codes are never asserted).
//!
//! Each test binds its own loopback IP (repo convention for the process-global
//! registry): this file owns `127.0.0.98` onward. Other test files own
//! `127.0.0.81`–`127.0.0.97` and the lower ranges.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use camel_api::CamelError;
use camel_api::security_policy::{
    AccessMode, AuthContext, AuthorizationDecision, CredentialSource, Principal, RouteSecurityPlan,
    SecurityPolicy, TransportId,
};
use camel_api::{Body, Exchange, Message};
use camel_auth::{ProviderEntry, ProviderRegistry, ScopePolicy, TokenAuthenticator};
use camel_component_mcp::McpServerRegistry;
use camel_component_mcp::config::McpServerConfig;
use camel_component_mcp::registry::McpListenerHandle;
use camel_component_mcp::types::{
    McpResource, McpResourceRead, McpToolInvocation, McpToolResult, ToolMetadata,
};
use tokio::sync::mpsc;

/// Protocol version every raw POST in this file carries.
const PROTOCOL_VERSION: &str = "2026-07-28";

/// The tasks extension identifier (SEP-2663), both as the capabilities
/// extension key and as the `_meta` client-capability declaration.
const TASKS_EXTENSION_ID: &str = "io.modelcontextprotocol/tasks";

/// Bound on one raw HTTP exchange step: connect, write, and read-to-EOF each
/// get their own 5-second deadline so a wedged listener fails the test
/// instead of parking it.
const RAW_IO_TIMEOUT: Duration = Duration::from_secs(5);

/// Source of unique loopback binds for this file (`127.0.0.98` onwards).
static NEXT_BIND: AtomicU8 = AtomicU8::new(0);

/// The next bind this file owns: `127.0.0.98:0`, `127.0.0.99:0`, ...
fn next_bind() -> String {
    format!(
        "127.0.0.{}:0",
        98 + NEXT_BIND.fetch_add(1, Ordering::SeqCst)
    )
}

/// Optional server-config overrides the harness merges into the JSON config.
///
/// `tasks` is the extension gate this task drives; `security_policy` and
/// `dispatch_timeout_secs` are the server keys the later lifecycle wire tests
/// need (authenticated tasks, a task outliving the dispatch timeout).
#[derive(Default)]
struct ServerOptions {
    /// The `tasks` block, verbatim (validated by `McpServerConfig`).
    tasks: Option<serde_json::Value>,
    /// The `security_policy` block, verbatim.
    security_policy: Option<serde_json::Value>,
    /// Top-level dispatch deadline in whole seconds.
    dispatch_timeout_secs: Option<u64>,
}

fn server_config(bind: &str, options: ServerOptions) -> McpServerConfig {
    let mut config = serde_json::json!({ "bind": bind });
    if let Some(tasks) = options.tasks {
        config["tasks"] = tasks;
    }
    if let Some(security_policy) = options.security_policy {
        config["security_policy"] = security_policy;
    }
    if let Some(dispatch_timeout_secs) = options.dispatch_timeout_secs {
        config["dispatch_timeout_secs"] = serde_json::json!(dispatch_timeout_secs);
    }
    serde_json::from_value(config).expect("valid server config")
}

/// Spawn the real listener for `bind` with `options`, returning its bound
/// address and the handle carrying the tool registry.
async fn spawn_with_tasks(
    bind: &str,
    options: ServerOptions,
) -> (SocketAddr, Arc<McpListenerHandle>) {
    let handle = McpServerRegistry::global()
        .get_or_spawn(bind, &server_config(bind, options))
        .await
        .expect("listener must spawn");
    (handle.local_addr, handle)
}

/// The schema every registered tool uses: `{"id": string}` required.
fn id_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": { "id": { "type": "string" } },
        "required": ["id"]
    })
}

/// Register `name` as a ready tool on the spawned listener's real tool
/// registry and return the route receiver the test owns (it answers or holds
/// invocations by hand). Readiness comes from the same `mark_ready` call the
/// existing dispatch tests use, so `tools/call` reaches the route.
fn register_tool(
    handle: &McpListenerHandle,
    owner: &Arc<()>,
    name: &str,
) -> mpsc::Receiver<McpToolInvocation> {
    let (tx, rx) = mpsc::channel(8);
    handle
        .tool_registry
        .register(
            name.to_string(),
            format!("{name}-route"),
            tx,
            id_schema(),
            Arc::downgrade(owner),
        )
        .expect("tool must register");
    handle.tool_registry.mark_ready(name);
    rx
}

/// Register `name` with a route security plan, mirroring the auth harness in
/// `tests/server_tool_dispatch_test.rs`: the plan rides both the tool entry
/// (catalog visibility) and the bind security book (dispatch-time kernel
/// authentication), and `providers` refreshes the bind's provider snapshot.
fn register_tool_with_plan(
    handle: &McpListenerHandle,
    owner: &Arc<()>,
    name: &str,
    plan: RouteSecurityPlan,
    providers: Option<Arc<ProviderRegistry>>,
) -> mpsc::Receiver<McpToolInvocation> {
    let route = format!("{name}-route");
    let (tx, rx) = mpsc::channel(8);
    handle
        .tool_registry
        .register_with_plan(
            name.to_string(),
            route.clone(),
            tx,
            id_schema(),
            Arc::downgrade(owner),
            Some(plan.clone()),
            ToolMetadata::default(),
        )
        .expect("tool must register");
    handle.tool_registry.mark_ready(name);
    handle
        .security
        .register_plan(&route, plan, providers, Arc::downgrade(owner));
    rx
}

/// POST one JSON-RPC message to the server's `/mcp` route and return the
/// parsed reply body. `Connection: close` makes the reply EOF-terminated, so
/// no chunked/length parsing is needed; every socket step is deadline-bounded.
async fn raw_json_rpc_post(
    addr: SocketAddr,
    body: &serde_json::Value,
    extra_headers: &[(&str, String)],
) -> serde_json::Value {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let payload = body.to_string();
    // Streamable HTTP requires Accept to name both JSON and SSE.
    let mut request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\nConnection: close\r\n\
         Content-Length: {}\r\n",
        payload.len()
    );
    for (name, value) in extra_headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(&payload);

    let mut stream = tokio::time::timeout(RAW_IO_TIMEOUT, tokio::net::TcpStream::connect(addr))
        .await
        .expect("connect to listener timed out")
        .expect("connect to listener");
    tokio::time::timeout(RAW_IO_TIMEOUT, stream.write_all(request.as_bytes()))
        .await
        .expect("write JSON-RPC request timed out")
        .expect("write JSON-RPC request");
    let mut raw = Vec::new();
    tokio::time::timeout(RAW_IO_TIMEOUT, stream.read_to_end(&mut raw))
        .await
        .expect("read reply timed out")
        .expect("read reply to EOF");
    let text = String::from_utf8_lossy(&raw);
    let (_head, body) = text
        .split_once("\r\n\r\n")
        .expect("HTTP reply must separate head and body");
    serde_json::from_str(body).expect("JSON-RPC reply must be JSON")
}

/// POST one JSON-RPC request carrying the mandatory `_meta` pair plus the
/// SEP-2243 headers (`Mcp-Method`, and `Mcp-Name` when the method names a
/// tool/task). `declare_tasks` selects the `_meta` variant: `true` declares
/// the SEP-2663 tasks extension in `clientCapabilities`; `false` sends the
/// empty capabilities object the skills tests use.
async fn raw_call(
    addr: SocketAddr,
    method: &str,
    params: serde_json::Value,
    declare_tasks: bool,
) -> serde_json::Value {
    raw_call_with_headers(addr, method, params, declare_tasks, &[]).await
}

/// [`raw_call`] with extra HTTP headers (the auth harness's
/// `Authorization: Bearer ...` credential).
async fn raw_call_with_headers(
    addr: SocketAddr,
    method: &str,
    params: serde_json::Value,
    declare_tasks: bool,
    extra_headers: &[(&str, String)],
) -> serde_json::Value {
    let client_capabilities = if declare_tasks {
        serde_json::json!({ "extensions": { TASKS_EXTENSION_ID: {} } })
    } else {
        serde_json::json!({})
    };
    let mut params = params;
    params
        .as_object_mut()
        .expect("JSON-RPC params must be an object")
        .insert(
            "_meta".to_owned(),
            serde_json::json!({
                "io.modelcontextprotocol/protocolVersion": PROTOCOL_VERSION,
                "io.modelcontextprotocol/clientCapabilities": client_capabilities,
            }),
        );
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params,
    });
    let mut headers = vec![
        ("MCP-Protocol-Version", PROTOCOL_VERSION.to_owned()),
        ("Mcp-Method", method.to_owned()),
    ];
    if let Some(name) = sep2243_name(method, &params) {
        headers.push(("Mcp-Name", name));
    }
    headers.extend(extra_headers.iter().cloned());
    raw_json_rpc_post(addr, &body, &headers).await
}

/// The auth harness's credential header, sent by rmcp as
/// `Authorization: Bearer <token>`.
fn bearer(token: &str) -> (&'static str, String) {
    ("Authorization", format!("Bearer {token}"))
}

/// The SEP-2243 `Mcp-Name` value for `method`, mirroring rmcp's server-side
/// extraction: `tools/call` names `params.name`, the `tasks/*` methods name
/// `params.taskId`. These fixture values are header-safe as-is (rmcp only
/// Base64-wraps values with control/non-ASCII characters).
fn sep2243_name(method: &str, params: &serde_json::Value) -> Option<String> {
    let key = match method {
        "tools/call" => "name",
        "resources/read" => "uri",
        "tasks/get" | "tasks/update" | "tasks/cancel" => "taskId",
        _ => return None,
    };
    params.get(key)?.as_str().map(str::to_owned)
}

/// Assert a reply is the JSON-RPC method-not-found error (`-32601`).
fn assert_method_not_found(reply: &serde_json::Value, method: &str) {
    assert_eq!(
        reply["error"]["code"],
        serde_json::json!(-32601),
        "{method} must answer method-not-found: {reply}"
    );
}

/// Assert a reply is the JSON-RPC invalid-params error (`-32602`), the
/// owner-safe answer for an unknown task, and not a result.
fn assert_invalid_params(reply: &serde_json::Value, what: &str) {
    assert!(
        reply.get("result").is_none(),
        "{what} must answer an error, not a result: {reply}"
    );
    assert_eq!(
        reply["error"]["code"],
        serde_json::json!(-32602),
        "{what} must answer invalid-params: {reply}"
    );
}

/// Assert a reply is the JSON-RPC missing-required-client-capability error
/// (`-32021`), the answer to a `tasks/*` request from an undeclaring caller.
fn assert_missing_client_capability(reply: &serde_json::Value, method: &str) {
    assert!(
        reply.get("result").is_none(),
        "{method} must answer an error, not a result: {reply}"
    );
    assert_eq!(
        reply["error"]["code"],
        serde_json::json!(-32021),
        "{method} from an undeclaring caller must answer -32021: {reply}"
    );
}

/// Assert a `tasks/update`/`tasks/cancel` reply is the empty ack: a
/// `{"resultType": "complete"}` result carrying no payload keys.
fn assert_empty_task_ack(reply: &serde_json::Value, what: &str) {
    let result = reply["result"]
        .as_object()
        .unwrap_or_else(|| panic!("{what} must acknowledge with a result: {reply}"));
    assert_eq!(
        result.get("resultType").and_then(|value| value.as_str()),
        Some("complete"),
        "{what} must carry resultType complete: {reply}"
    );
    assert_eq!(
        result.len(),
        1,
        "{what} must be empty apart from resultType: {reply}"
    );
}

/// The `tasks` config block for `tools`, verbatim.
fn tasks_block(tools: &[&str]) -> serde_json::Value {
    serde_json::json!({ "tools": tools })
}

/// A declaring `tools/call` for `tool` with the fixture's `{"id": "abc"}`
/// arguments (the harness id schema's only required field).
fn tool_call(tool: &str) -> serde_json::Value {
    serde_json::json!({ "name": tool, "arguments": { "id": "abc" } })
}

/// POST a declaring `tasks/get` for `task_id`.
async fn get_task(addr: SocketAddr, task_id: &str) -> serde_json::Value {
    raw_call(
        addr,
        "tasks/get",
        serde_json::json!({ "taskId": task_id }),
        true,
    )
    .await
}

/// Drive a declaring `tools/call` and return the created task id, asserting
/// the reply is the task-handle shape.
async fn create_task(addr: SocketAddr, tool: &str) -> String {
    let reply = raw_call(addr, "tools/call", tool_call(tool), true).await;
    let result = reply["result"]
        .as_object()
        .unwrap_or_else(|| panic!("a task-mode tools/call must answer a result: {reply}"));
    assert_eq!(
        result.get("resultType").and_then(|value| value.as_str()),
        Some("task"),
        "an allowlisted declaring tool call must create a task: {reply}"
    );
    let task_id = result
        .get("taskId")
        .and_then(|value| value.as_str())
        .unwrap_or_else(|| panic!("a task handle must carry a string taskId: {reply}"));
    assert!(!task_id.is_empty(), "the taskId must not be empty: {reply}");
    task_id.to_owned()
}

/// Poll interval for the bounded `tasks/get` loops.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Overall bound on one bounded poll loop.
const POLL_DEADLINE: Duration = Duration::from_secs(5);

/// Bounded poll loop over `tasks/get` until `done` accepts a reply.
///
/// Each attempt is a raw POST (deadline-bounded by [`RAW_IO_TIMEOUT`]); the
/// loop as a whole is bounded by [`POLL_DEADLINE`]. The sleep between
/// attempts lives here, in a non-test helper, so no test body sleeps.
async fn poll_task_until<F>(
    addr: SocketAddr,
    task_id: &str,
    description: &str,
    done: F,
) -> serde_json::Value
where
    F: Fn(&serde_json::Value) -> bool,
{
    poll_task_until_authed(addr, task_id, description, None, done).await
}

/// [`poll_task_until`] with an optional bearer token: an authenticated task
/// answers `-32602` to a credential-less poll, so the owner's poll must carry
/// its credential.
async fn poll_task_until_authed<F>(
    addr: SocketAddr,
    task_id: &str,
    description: &str,
    token: Option<&str>,
    done: F,
) -> serde_json::Value
where
    F: Fn(&serde_json::Value) -> bool,
{
    let deadline = tokio::time::Instant::now() + POLL_DEADLINE;
    loop {
        let reply = tokio::time::timeout(POLL_DEADLINE, get_task_authed(addr, task_id, token))
            .await
            .expect("the tasks/get poll must complete within the deadline");
        if done(&reply) {
            return reply;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{description}: task {task_id} did not reach the expected state within {}s; \
             last reply: {reply}",
            POLL_DEADLINE.as_secs()
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Assert `value` has the RFC-3339/ISO-8601 timestamp shape
/// `YYYY-MM-DDTHH:MM:SS<fraction?><Z|±HH:MM>`.
///
/// No date crate is a dependency of this crate's tests, so the check is a
/// structural one: digit/separator positions plus a valid tail (UTC `Z`,
/// fractional seconds, or a numeric offset).
fn assert_iso8601(value: &serde_json::Value, field: &str, reply: &serde_json::Value) {
    let text = value
        .as_str()
        .unwrap_or_else(|| panic!("{field} must be a string: {reply}"));
    let bytes = text.as_bytes();
    assert!(
        bytes.len() >= 20,
        "{field} must be a full ISO-8601 timestamp, got {text:?}: {reply}"
    );
    // `YYYY-MM-DDTHH:MM:SS`: every field position is a digit, every separator
    // is fixed. Checking the digits rejects a half-filled value such as
    // `2026-11-28T15:17:55` that only happens to be 20 bytes long.
    for position in [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18] {
        assert!(
            bytes[position].is_ascii_digit(),
            "{field} must carry a digit at byte {position}, got {text:?}: {reply}"
        );
    }
    assert_eq!(bytes[4], b'-', "{field} must separate the year: {text:?}");
    assert_eq!(bytes[7], b'-', "{field} must separate the month: {text:?}");
    assert_eq!(
        bytes[10], b'T',
        "{field} must separate date and time: {text:?}"
    );
    assert_eq!(bytes[13], b':', "{field} must separate the hour: {text:?}");
    assert_eq!(
        bytes[16], b':',
        "{field} must separate the minute: {text:?}"
    );
    // Optional fractional seconds, then an exact `Z` or `±HH:MM` tail.
    let body = &text[19..];
    let tail = match body.strip_prefix('.') {
        Some(fraction) => {
            let digits = fraction
                .find(|ch: char| !ch.is_ascii_digit())
                .unwrap_or(fraction.len());
            assert!(
                digits > 0,
                "{field} must carry at least one fractional digit, got {text:?}: {reply}"
            );
            &fraction[digits..]
        }
        None => body,
    };
    let tail_bytes = tail.as_bytes();
    let valid_tail = tail == "Z"
        || (tail_bytes.len() == 6
            && matches!(tail_bytes[0], b'+' | b'-')
            && tail_bytes[1].is_ascii_digit()
            && tail_bytes[2].is_ascii_digit()
            && tail_bytes[3] == b':'
            && tail_bytes[4].is_ascii_digit()
            && tail_bytes[5].is_ascii_digit());
    assert!(
        valid_tail,
        "{field} must end with Z or a ±HH:MM offset, got {text:?}: {reply}"
    );
}

/// Produce a route reply after `delay`.
///
/// This is the simulated long-running work: a module-level non-test `async
/// fn`, spawned with `tokio::spawn` by the outlives-dispatch-timeout test, so
/// the sleep never sits in a test body (`lint-test-sleep` scans test fns).
async fn reply_after(invocation: McpToolInvocation, delay: Duration, content: &'static str) {
    tokio::time::sleep(delay).await;
    let _ = invocation.reply.send(McpToolResult {
        content: serde_json::json!(content),
        is_error: false,
    });
}

#[tokio::test]
async fn tasks_extension_not_advertised_without_config() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(&bind, ServerOptions::default()).await;
    let owner = Arc::new(());
    let mut route = register_tool(&handle, &owner, "slow-export");

    // Discover: the base capabilities stay, and no tasks extension entry
    // appears (a listener without a `tasks` block advertises today's shape).
    let discover = raw_call(addr, "server/discover", serde_json::json!({}), false).await;
    let capabilities = discover["result"]["capabilities"]
        .as_object()
        .unwrap_or_else(|| panic!("discover must carry a capabilities object: {discover}"));
    assert!(
        capabilities.contains_key("tools"),
        "tools capability must be advertised: {discover}"
    );
    assert!(
        capabilities.contains_key("resources"),
        "resources capability must be advertised: {discover}"
    );
    assert!(
        capabilities
            .get("extensions")
            .and_then(|extensions| extensions.get(TASKS_EXTENSION_ID))
            .is_none(),
        "a listener without a tasks block must not advertise the extension: {discover}"
    );

    // Declaring the extension changes nothing on a gate-off listener: every
    // tasks method stays method-not-found.
    for method in ["tasks/get", "tasks/update", "tasks/cancel"] {
        let reply = raw_call(addr, method, serde_json::json!({ "taskId": "x" }), true).await;
        assert_method_not_found(&reply, method);
    }

    // A declaring `tools/call` on a gate-off listener is the plain
    // synchronous call: no task handle, the final `CallToolResult` with the
    // 2026-07-28 `resultType: "complete"` discriminator.
    let call = tokio::spawn(raw_call(
        addr,
        "tools/call",
        serde_json::json!({ "name": "slow-export", "arguments": { "id": "abc" } }),
        true,
    ));
    let invocation = tokio::time::timeout(RAW_IO_TIMEOUT, route.recv())
        .await
        .expect("the route must receive the call within 5s")
        .expect("the route channel must stay open");
    invocation
        .reply
        .send(McpToolResult {
            content: serde_json::json!("done"),
            is_error: false,
        })
        .expect("the route reply must send");
    let reply = tokio::time::timeout(RAW_IO_TIMEOUT, call)
        .await
        .expect("tools/call must answer within 5s")
        .expect("the raw tools/call task must not panic");

    let result = reply["result"]
        .as_object()
        .unwrap_or_else(|| panic!("declaring tools/call must answer a result: {reply}"));
    assert!(
        reply.get("error").is_none(),
        "a served tool must not answer a JSON-RPC error: {reply}"
    );
    assert_eq!(
        result.get("resultType").and_then(|value| value.as_str()),
        Some("complete"),
        "the synchronous path answers the final CallToolResult: {reply}"
    );
    assert!(
        result.get("taskId").is_none(),
        "a gate-off listener must not answer a task handle: {reply}"
    );
    assert_eq!(
        reply["result"]["content"][0]["text"],
        serde_json::json!("done"),
        "the route answer must ride the plain CallToolResult: {reply}"
    );
    assert_eq!(
        reply["result"]["isError"],
        serde_json::json!(false),
        "a successful tool call must report isError false: {reply}"
    );
}

#[tokio::test]
async fn tasks_extension_advertised_with_config() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(serde_json::json!({ "tools": ["slow-export"] })),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    let _route = register_tool(&handle, &owner, "slow-export");

    let discover = raw_call(addr, "server/discover", serde_json::json!({}), false).await;
    let capabilities = discover["result"]["capabilities"]
        .as_object()
        .unwrap_or_else(|| panic!("discover must carry a capabilities object: {discover}"));
    assert!(
        capabilities.contains_key("tools"),
        "tools capability must still be advertised: {discover}"
    );
    let tasks = capabilities
        .get("extensions")
        .and_then(|extensions| extensions.get(TASKS_EXTENSION_ID))
        .unwrap_or_else(|| panic!("a tasks block must advertise the extension entry: {discover}"));
    assert_eq!(
        tasks,
        &serde_json::json!({}),
        "the tasks extension settings object must be empty: {discover}"
    );
}

// ── Task lifecycle (Task 1.6) ───────────────────────────────────────────

/// A declaring `tools/call` on an allowlisted tool answers a task handle
/// (`resultType: "task"`), while a non-allowlisted sibling on the same
/// listener keeps the synchronous `CallToolResult`.
#[tokio::test]
async fn long_running_tool_dispatch_creates_a_task() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["slow-export"])),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    let mut slow = register_tool(&handle, &owner, "slow-export");
    let mut quick = register_tool(&handle, &owner, "quick-add");

    // The route owns the invocation, so the server must answer a task handle
    // immediately instead of holding the request open.
    let call = tokio::spawn(raw_call(addr, "tools/call", tool_call("slow-export"), true));
    let invocation = tokio::time::timeout(RAW_IO_TIMEOUT, slow.recv())
        .await
        .expect("the route must receive the call within 5s")
        .expect("the route channel must stay open");
    let reply = tokio::time::timeout(RAW_IO_TIMEOUT, call)
        .await
        .expect("tools/call must answer within 5s")
        .expect("the raw tools/call task must not panic");

    assert!(
        reply.get("error").is_none(),
        "an allowlisted declaring call must not answer a JSON-RPC error: {reply}"
    );
    let result = reply["result"]
        .as_object()
        .unwrap_or_else(|| panic!("task-mode tools/call must answer a result: {reply}"));
    assert_eq!(
        result.get("resultType").and_then(|value| value.as_str()),
        Some("task"),
        "the create answer must be a task handle: {reply}"
    );
    let task_id = result
        .get("taskId")
        .and_then(|value| value.as_str())
        .unwrap_or_else(|| panic!("a task handle must carry a string taskId: {reply}"));
    assert!(!task_id.is_empty(), "the taskId must not be empty: {reply}");
    assert_eq!(
        result.get("status").and_then(|value| value.as_str()),
        Some("working"),
        "a freshly created task starts working: {reply}"
    );
    assert!(
        result
            .get("ttlMs")
            .and_then(serde_json::Value::as_u64)
            .is_some_and(|ttl| ttl > 0),
        "the task handle must advertise a positive numeric ttlMs: {reply}"
    );
    assert!(
        result
            .get("pollIntervalMs")
            .and_then(serde_json::Value::as_u64)
            .is_some(),
        "the task handle must advertise a numeric pollIntervalMs: {reply}"
    );
    assert_iso8601(&result["createdAt"], "createdAt", &reply);
    assert_iso8601(&result["lastUpdatedAt"], "lastUpdatedAt", &reply);

    // Release the long-running route; the task settling is not this test's
    // subject, but replying keeps the fixture honest.
    invocation
        .reply
        .send(McpToolResult {
            content: serde_json::json!("slow-done"),
            is_error: false,
        })
        .expect("the held route reply must send");

    // The non-allowlisted sibling is not task-eligible: the caller gets the
    // final synchronous `CallToolResult`, with no taskId.
    let call = tokio::spawn(raw_call(addr, "tools/call", tool_call("quick-add"), true));
    let invocation = tokio::time::timeout(RAW_IO_TIMEOUT, quick.recv())
        .await
        .expect("the sibling route must receive the call within 5s")
        .expect("the sibling route channel must stay open");
    invocation
        .reply
        .send(McpToolResult {
            content: serde_json::json!("quick-done"),
            is_error: false,
        })
        .expect("the sibling route reply must send");
    let reply = tokio::time::timeout(RAW_IO_TIMEOUT, call)
        .await
        .expect("the sibling tools/call must answer within 5s")
        .expect("the raw sibling tools/call task must not panic");

    assert!(
        reply.get("error").is_none(),
        "a served sibling tool must not answer a JSON-RPC error: {reply}"
    );
    assert_eq!(
        reply["result"]["resultType"],
        serde_json::json!("complete"),
        "a non-allowlisted tool keeps the synchronous result: {reply}"
    );
    assert!(
        reply["result"].get("taskId").is_none(),
        "a non-allowlisted tool must not answer a task handle: {reply}"
    );
    assert_eq!(
        reply["result"]["content"][0]["text"],
        serde_json::json!("quick-done"),
        "the sibling's route answer must ride the plain CallToolResult: {reply}"
    );
}

/// A task created while the route holds the invocation reports `working`
/// without a `result` payload; releasing the route moves it to `completed`
/// with the route's tool result.
#[tokio::test]
async fn task_poll_reports_running_then_complete() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["slow-export"])),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    let mut route = register_tool(&handle, &owner, "slow-export");

    let task_id = create_task(addr, "slow-export").await;

    // First poll: a status read, not a task handle, and no result yet.
    let first = get_task(addr, &task_id).await;
    assert_eq!(
        first["result"]["resultType"],
        serde_json::json!("complete"),
        "tasks/get is a standard result, not a task handle: {first}"
    );
    assert_eq!(
        first["result"]["taskId"],
        serde_json::json!(task_id),
        "the polled task must be the id the create call issued: {first}"
    );
    assert!(
        first["result"]["ttlMs"].is_number(),
        "a tasks/get result must report a numeric ttlMs: {first}"
    );
    assert_eq!(
        first["result"]["status"],
        serde_json::json!("working"),
        "the held dispatch must still be working: {first}"
    );
    assert!(
        first["result"].get("result").is_none(),
        "a working task must carry no result payload: {first}"
    );

    let invocation = tokio::time::timeout(RAW_IO_TIMEOUT, route.recv())
        .await
        .expect("the route must receive the call within 5s")
        .expect("the route channel must stay open");
    invocation
        .reply
        .send(McpToolResult {
            content: serde_json::json!("done"),
            is_error: false,
        })
        .expect("the route reply must send");

    let second = poll_task_until(addr, &task_id, "task completion", |reply| {
        reply["result"]["status"] == serde_json::json!("completed")
    })
    .await;
    assert_eq!(
        second["result"]["result"]["content"][0]["text"],
        serde_json::json!("done"),
        "the completed task must carry the route's content: {second}"
    );
    assert_eq!(
        second["result"]["result"]["isError"],
        serde_json::json!(false),
        "a successful route reply completes with isError false: {second}"
    );
}

/// A tool error (`is_error: true`) still COMPLETES the task: per SEP-2663 a
/// tool result with `isError: true` is a completed request, not a failed one.
#[tokio::test]
async fn task_tool_error_completes_the_task() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["slow-export"])),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    let mut route = register_tool(&handle, &owner, "slow-export");

    let task_id = create_task(addr, "slow-export").await;
    let invocation = tokio::time::timeout(RAW_IO_TIMEOUT, route.recv())
        .await
        .expect("the route must receive the call within 5s")
        .expect("the route channel must stay open");
    invocation
        .reply
        .send(McpToolResult {
            content: serde_json::json!("boom"),
            is_error: true,
        })
        .expect("the route reply must send");

    let reply = poll_task_until(addr, &task_id, "tool-error completion", |reply| {
        reply["result"]["status"] == serde_json::json!("completed")
    })
    .await;
    assert_eq!(
        reply["result"]["result"]["isError"],
        serde_json::json!(true),
        "a tool error completes the task with isError true: {reply}"
    );
    assert!(
        reply["result"].get("error").is_none(),
        "a tool error must not fail the task at the JSON-RPC level: {reply}"
    );
}

/// A route that drops its reply without answering is a protocol fault: the
/// task fails with the internal-error code and a generic message.
#[tokio::test]
async fn task_protocol_fault_fails_the_task() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["slow-export"])),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    let mut route = register_tool(&handle, &owner, "slow-export");

    let task_id = create_task(addr, "slow-export").await;
    // Receive the invocation, then drop its reply sender un-answered: the
    // runner's reply arm observes the dropped channel.
    let invocation = tokio::time::timeout(RAW_IO_TIMEOUT, route.recv())
        .await
        .expect("the route must receive the call within 5s")
        .expect("the route channel must stay open");
    drop(invocation);

    let reply = poll_task_until(addr, &task_id, "protocol-fault failure", |reply| {
        reply["result"]["status"] == serde_json::json!("failed")
    })
    .await;
    assert_eq!(
        reply["result"]["error"]["code"],
        serde_json::json!(-32603),
        "a dropped route reply fails the task with the internal-error code: {reply}"
    );
    assert!(
        reply["result"]["error"]["message"]
            .as_str()
            .is_some_and(|message| !message.is_empty()),
        "a failed task must carry a generic message: {reply}"
    );
}

/// Unknown task ids answer the same owner-safe `-32602` invalid-params error
/// on `tasks/get` and `tasks/update`.
#[tokio::test]
async fn task_unknown_id_is_invalid_params() {
    let bind = next_bind();
    let (addr, _handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["slow-export"])),
            ..Default::default()
        },
    )
    .await;

    let reply = get_task(addr, "never-issued").await;
    assert_invalid_params(&reply, "tasks/get for an unknown task");

    let reply = raw_call(
        addr,
        "tasks/update",
        serde_json::json!({
            "taskId": "never-issued",
            "inputResponses": { "k": { "action": "accept" } },
        }),
        true,
    )
    .await;
    assert_invalid_params(&reply, "tasks/update for an unknown task");
}

/// An unknown task id answers `-32602` on `tasks/cancel` too.
#[tokio::test]
async fn task_cancel_unknown_id_is_invalid_params() {
    let bind = next_bind();
    let (addr, _handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["slow-export"])),
            ..Default::default()
        },
    )
    .await;

    let reply = raw_call(
        addr,
        "tasks/cancel",
        serde_json::json!({ "taskId": "never-issued" }),
        true,
    )
    .await;
    assert_invalid_params(&reply, "tasks/cancel for an unknown task");
}

/// `tasks/update` acknowledges with the empty `{"resultType": "complete"}`
/// result and never changes a still-running task's status.
#[tokio::test]
async fn task_update_acks_empty() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["slow-export"])),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    let _route = register_tool(&handle, &owner, "slow-export");

    let task_id = create_task(addr, "slow-export").await;
    let reply = raw_call(
        addr,
        "tasks/update",
        serde_json::json!({
            "taskId": task_id,
            "inputResponses": { "k": { "action": "accept" } },
        }),
        true,
    )
    .await;
    assert_empty_task_ack(&reply, "tasks/update on a live task");

    let after = get_task(addr, &task_id).await;
    assert_eq!(
        after["result"]["status"],
        serde_json::json!("working"),
        "answering an unknown input key must not change the running status: {after}"
    );
}

/// With the route bridge gone, a declaring `tools/call` on an allowlisted tool
/// answers the today-shaped unavailable error instead of creating a task.
#[tokio::test]
async fn task_unavailable_bridge_answers_synchronously() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["slow-export"])),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    let route = register_tool(&handle, &owner, "slow-export");
    // The registered tool stays ready, but its route is gone: the dispatch
    // send must fail before any task is spawned.
    drop(route);

    let reply = raw_call(addr, "tools/call", tool_call("slow-export"), true).await;
    assert!(
        reply.get("result").is_none(),
        "a missing bridge must answer an error, not a result: {reply}"
    );
    assert_eq!(
        reply["error"]["code"],
        serde_json::json!(-32601),
        "an unavailable tool answers method-not-found: {reply}"
    );
    assert!(
        reply["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("not available")),
        "the unavailable answer must name the condition: {reply}"
    );
}

/// A task outlives the server's dispatch timeout: the call answers a task
/// handle immediately, and the delayed route reply completes the task.
#[tokio::test]
async fn task_outlives_dispatch_timeout() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["slow-export"])),
            dispatch_timeout_secs: Some(1),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    let mut route = register_tool(&handle, &owner, "slow-export");

    let task_id = create_task(addr, "slow-export").await;
    let invocation = tokio::time::timeout(RAW_IO_TIMEOUT, route.recv())
        .await
        .expect("the route must receive the call within 5s")
        .expect("the route channel must stay open");
    // The reply lands after the 1s dispatch timeout: only task mode can
    // observe it, because the TTL (default 5 minutes) replaces that bound.
    tokio::spawn(reply_after(
        invocation,
        Duration::from_millis(1_500),
        "delayed-done",
    ));

    // Stop on any settled status so a wrongful dispatch-timeout failure names
    // itself instead of hanging until the generic poll deadline.
    let reply = poll_task_until(addr, &task_id, "outlived dispatch timeout", |reply| {
        reply["result"]["status"] != serde_json::json!("working")
    })
    .await;
    assert_eq!(
        reply["result"]["status"],
        serde_json::json!("completed"),
        "a task must not inherit the dispatch timeout: {reply}"
    );
    assert_eq!(
        reply["result"]["result"]["content"][0]["text"],
        serde_json::json!("delayed-done"),
        "the delayed route reply must complete the task: {reply}"
    );
    assert_eq!(
        reply["result"]["result"]["isError"],
        serde_json::json!(false),
        "the delayed reply is a successful tool result: {reply}"
    );
}

/// TTL expiry fails a held task, releases the dispatch, and (one further TTL
/// later) evicts the entry so the next poll answers `-32602`.
#[tokio::test]
async fn task_expires_after_ttl() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(serde_json::json!({
                "tools": ["slow-export"],
                "ttl_ms": 500,
            })),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    let mut route = register_tool(&handle, &owner, "slow-export");

    let task_id = create_task(addr, "slow-export").await;
    let mut invocation = tokio::time::timeout(RAW_IO_TIMEOUT, route.recv())
        .await
        .expect("the route must receive the call within 5s")
        .expect("the route channel must stay open");

    // First non-working poll: the TTL deadline has failed the task with the
    // internal-error code (the manager's sweep, or the runner's TTL arm).
    let failed = poll_task_until(addr, &task_id, "ttl failure", |reply| {
        reply["result"]["status"] != serde_json::json!("working") || reply.get("error").is_some()
    })
    .await;
    assert_eq!(
        failed["result"]["status"],
        serde_json::json!("failed"),
        "the first non-working poll must be the TTL failure: {failed}"
    );
    assert_eq!(
        failed["result"]["error"]["code"],
        serde_json::json!(-32603),
        "TTL expiry fails the task with the internal-error code: {failed}"
    );

    // The TTL must also release the dispatch the route still holds.
    tokio::time::timeout(RAW_IO_TIMEOUT, invocation.reply.closed())
        .await
        .expect("ttl expiry must release the dispatch (reply receiver dropped)");

    // Past the retention window (one further TTL) the entry is evicted and
    // the owner-safe unknown-task answer takes over.
    let gone = poll_task_until(addr, &task_id, "post-retention eviction", |reply| {
        reply["error"]["code"] == serde_json::json!(-32602)
    })
    .await;
    assert_invalid_params(&gone, "tasks/get after the retention window");
}

// ── Cancellation (Task 1.7) ─────────────────────────────────────────────

/// Cancelling a working task releases the dispatch BEFORE the status settles.
///
/// The ack is the empty `{"resultType": "complete"}` result. Assertion order
/// is deliberate: (a) the route-side reply channel closes first — that drop is
/// what the consumer bridge's `invocation.reply.closed()` select observes
/// before it abandons `ctx.send_and_wait` and the per-dispatch token cancels
/// the route at its next step boundary (ADR-0043, the seam this reuses) —
/// and only then (b) does a bounded poll report `cancelled`.
#[tokio::test]
async fn task_cancel_cancels_the_underlying_dispatch() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["slow-export"])),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    let mut route = register_tool(&handle, &owner, "slow-export");

    let task_id = create_task(addr, "slow-export").await;
    // The route holds the invocation and never answers: the dispatch stays
    // live until the cancel releases it.
    let mut invocation = tokio::time::timeout(RAW_IO_TIMEOUT, route.recv())
        .await
        .expect("the route must receive the call within 5s")
        .expect("the route channel must stay open");

    let ack = raw_call(
        addr,
        "tasks/cancel",
        serde_json::json!({ "taskId": &task_id }),
        true,
    )
    .await;
    assert_empty_task_ack(&ack, "tasks/cancel for a working task");

    // (a) Dispatch release: the runner dropped the reply receiver, which is
    // exactly the close the consumer bridge awaits inside `send_and_wait`.
    tokio::time::timeout(RAW_IO_TIMEOUT, invocation.reply.closed())
        .await
        .expect("tasks/cancel must release the dispatch (reply receiver dropped)");

    // (b) The status settles after the dispatch is released (eventual: the
    // manager records the runner's exit), so the bounded poll comes second.
    let cancelled = poll_task_until(addr, &task_id, "cancellation", |reply| {
        reply["result"]["status"] == serde_json::json!("cancelled")
    })
    .await;
    assert!(
        cancelled["result"].get("result").is_none(),
        "a cancelled task must carry no result payload: {cancelled}"
    );
    assert!(
        cancelled["result"].get("error").is_none(),
        "a cancelled task must carry no error payload: {cancelled}"
    );
}

/// Cancelling an already-terminal task acknowledges exactly like a working
/// cancel and leaves the terminal status alone.
#[tokio::test]
async fn task_cancel_on_terminal_acks_without_status_change() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["slow-export"])),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    let mut route = register_tool(&handle, &owner, "slow-export");

    let task_id = create_task(addr, "slow-export").await;
    let invocation = tokio::time::timeout(RAW_IO_TIMEOUT, route.recv())
        .await
        .expect("the route must receive the call within 5s")
        .expect("the route channel must stay open");
    invocation
        .reply
        .send(McpToolResult {
            content: serde_json::json!("done"),
            is_error: false,
        })
        .expect("the route reply must send");

    // The task is terminal before the cancel arrives.
    let completed = poll_task_until(addr, &task_id, "task completion", |reply| {
        reply["result"]["status"] == serde_json::json!("completed")
    })
    .await;
    assert_eq!(
        completed["result"]["result"]["content"][0]["text"],
        serde_json::json!("done"),
        "the completed task must carry the route's content: {completed}"
    );

    let ack = raw_call(
        addr,
        "tasks/cancel",
        serde_json::json!({ "taskId": &task_id }),
        true,
    )
    .await;
    assert_empty_task_ack(&ack, "tasks/cancel for a completed task");

    // A terminal task stays readable through the retention window, and the
    // cancel must not rewrite its status.
    let after = get_task(addr, &task_id).await;
    assert_eq!(
        after["result"]["status"],
        serde_json::json!("completed"),
        "cancelling a terminal task must not change its status: {after}"
    );
    assert_eq!(
        after["result"]["result"]["content"][0]["text"],
        serde_json::json!("done"),
        "the completed task must keep its result: {after}"
    );
}

// ── Auth, cap, and surface (Task 1.8) ───────────────────────────────────

/// A kernel principal for the auth harness. `subject` is what the owner
/// binding records (`provider_id:subject`), so two principals must differ
/// here to exercise the foreign-caller path.
fn auth_principal(subject: &str, scopes: &[&str]) -> Principal {
    Principal {
        subject: subject.into(),
        issuer: "test".into(),
        audience: vec![],
        scopes: scopes.iter().map(|scope| (*scope).to_string()).collect(),
        roles: vec![],
        claims: serde_json::json!({}),
    }
}

/// Bearer-token authenticator over a fixed token table (the dispatch-test
/// fixture).
struct TestAuthenticator {
    tokens: Vec<(String, Principal)>,
}

#[async_trait::async_trait]
impl TokenAuthenticator for TestAuthenticator {
    async fn authenticate_bearer(&self, token: &str) -> Result<Principal, CamelError> {
        self.tokens
            .iter()
            .find(|(candidate, _)| candidate == token)
            .map(|(_, principal)| principal.clone())
            .ok_or_else(|| CamelError::Unauthenticated("invalid credential".into()))
    }
}

/// Build a provider registry whose single provider (`test-idp`) maps each
/// token to its principal.
fn provider_registry(tokens: &[(&str, Principal)]) -> Arc<ProviderRegistry> {
    let registry = ProviderRegistry::new();
    registry.register(
        "test-idp",
        ProviderEntry {
            authenticator: Arc::new(TestAuthenticator {
                tokens: tokens
                    .iter()
                    .map(|(token, principal)| ((*token).to_string(), principal.clone()))
                    .collect(),
            }),
            audience_binding: None,
        },
    );
    Arc::new(registry)
}

/// An `Authorized` route plan over the MCP transport with an
/// `Authorization: Bearer` credential source (the dispatch-test fixture).
fn scoped_plan(scopes: &[&str]) -> RouteSecurityPlan {
    RouteSecurityPlan {
        access_mode: AccessMode::Authorized(Arc::new(ScopePolicy::new(
            scopes.iter().map(|scope| (*scope).to_string()).collect(),
            false,
        ))),
        provider_ref: Some("test-idp".into()),
        transport: TransportId::Mcp,
        credential_sources: vec![CredentialSource::AuthorizationHeader],
        audience_binding: None,
    }
}

/// A declaring `tasks/get` for `task_id` carrying an optional bearer token.
async fn get_task_authed(
    addr: SocketAddr,
    task_id: &str,
    token: Option<&str>,
) -> serde_json::Value {
    let headers: Vec<(&str, String)> = token.map(|token| vec![bearer(token)]).unwrap_or_default();
    raw_call_with_headers(
        addr,
        "tasks/get",
        serde_json::json!({ "taskId": task_id }),
        true,
        &headers,
    )
    .await
}

/// A declaring `tasks/cancel` for `task_id` carrying an optional bearer
/// token.
async fn cancel_task_authed(
    addr: SocketAddr,
    task_id: &str,
    token: Option<&str>,
) -> serde_json::Value {
    let headers: Vec<(&str, String)> = token.map(|token| vec![bearer(token)]).unwrap_or_default();
    raw_call_with_headers(
        addr,
        "tasks/cancel",
        serde_json::json!({ "taskId": task_id }),
        true,
        &headers,
    )
    .await
}

/// A declaring `tools/call` for `tool` carrying an optional bearer token.
async fn call_tool_authed(addr: SocketAddr, tool: &str, token: Option<&str>) -> serde_json::Value {
    let headers: Vec<(&str, String)> = token.map(|token| vec![bearer(token)]).unwrap_or_default();
    raw_call_with_headers(addr, "tools/call", tool_call(tool), true, &headers).await
}

/// Assert a reply is the denial the synchronous path produces: an `isError`
/// tool result (never a task handle), naming the failed credential sources.
fn assert_sync_denial(reply: &serde_json::Value, what: &str) {
    assert!(
        reply.get("error").is_none(),
        "{what} must answer the MCP-idiom denial, not a JSON-RPC error: {reply}"
    );
    assert_ne!(
        reply["result"]["resultType"],
        serde_json::json!("task"),
        "{what} must not receive a task handle: {reply}"
    );
    assert!(
        reply["result"].get("taskId").is_none(),
        "{what} must not receive a taskId: {reply}"
    );
    assert_eq!(
        reply["result"]["isError"],
        serde_json::json!(true),
        "{what} must be flagged as an error result: {reply}"
    );
    let text = reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{what} denial must be a text block: {reply}"));
    assert!(
        text.contains("Unauthenticated") && text.contains("no credential found"),
        "{what} denial must name the failed credential sources, got: {text}"
    );
}

/// Assert a `tools/call` reply is a task handle and return its task id.
fn task_handle_id(reply: &serde_json::Value, what: &str) -> String {
    assert!(
        reply.get("error").is_none(),
        "{what} must not answer a JSON-RPC error: {reply}"
    );
    assert_eq!(
        reply["result"]["resultType"],
        serde_json::json!("task"),
        "{what} must answer a task handle: {reply}"
    );
    reply["result"]["taskId"]
        .as_str()
        .unwrap_or_else(|| panic!("{what} task handle must carry a string taskId: {reply}"))
        .to_owned()
}

/// The `tasks/*` methods refuse a caller that did not declare the extension
/// in `_meta.clientCapabilities`, even with a valid-looking task id: rmcp
/// answers `-32021` before the handler runs.
#[tokio::test]
async fn tasks_methods_reject_undeclaring_callers() {
    let bind = next_bind();
    let (addr, _handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["slow-export"])),
            ..Default::default()
        },
    )
    .await;

    for method in ["tasks/get", "tasks/update", "tasks/cancel"] {
        let params = if method == "tasks/update" {
            serde_json::json!({ "taskId": "task-0001", "inputResponses": {} })
        } else {
            serde_json::json!({ "taskId": "task-0001" })
        };
        let reply = raw_call(addr, method, params, false).await;
        assert_missing_client_capability(&reply, method);
    }
}

/// An undeclaring caller is served synchronously: no task is created, so the
/// reply is the final `CallToolResult` (`resultType: "complete"`) with no
/// `taskId` — never a task handle and never `-32021`.
#[tokio::test]
async fn task_not_created_for_undeclaring_caller() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["slow-export"])),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    let mut route = register_tool(&handle, &owner, "slow-export");

    let call = tokio::spawn(raw_call(
        addr,
        "tools/call",
        tool_call("slow-export"),
        false,
    ));
    let invocation = tokio::time::timeout(RAW_IO_TIMEOUT, route.recv())
        .await
        .expect("the route must receive the call within 5s")
        .expect("the route channel must stay open");
    invocation
        .reply
        .send(McpToolResult {
            content: serde_json::json!("sync-done"),
            is_error: false,
        })
        .expect("the route reply must send");
    let reply = tokio::time::timeout(RAW_IO_TIMEOUT, call)
        .await
        .expect("tools/call must answer within 5s")
        .expect("the raw tools/call task must not panic");

    assert!(
        reply.get("error").is_none(),
        "an undeclaring caller must be served, not errored: {reply}"
    );
    assert_eq!(
        reply["result"]["resultType"],
        serde_json::json!("complete"),
        "an undeclaring caller gets the synchronous result: {reply}"
    );
    assert!(
        reply["result"].get("taskId").is_none(),
        "an undeclaring caller must not receive a task handle: {reply}"
    );
    assert_eq!(
        reply["result"]["content"][0]["text"],
        serde_json::json!("sync-done"),
        "the route answer must ride the plain CallToolResult: {reply}"
    );
}

/// Kernel authentication runs before task creation: a declaring call with
/// valid credentials creates an owner-bound task, while the same call without
/// credentials takes the synchronous denial path and creates nothing.
#[tokio::test]
async fn task_creation_follows_catalog_authentication() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["slow-export"])),
            security_policy: Some(serde_json::json!({ "require": "auth" })),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    let providers = provider_registry(&[("alice-token", auth_principal("alice", &["tasks:run"]))]);
    let mut route = register_tool_with_plan(
        &handle,
        &owner,
        "slow-export",
        scoped_plan(&["tasks:run"]),
        Some(providers),
    );

    let reply = call_tool_authed(addr, "slow-export", Some("alice-token")).await;
    let task_id = task_handle_id(&reply, "an authenticated declaring call");

    // The authenticated caller owns the task: its own poll succeeds.
    let owned = get_task_authed(addr, &task_id, Some("alice-token")).await;
    assert!(
        owned.get("error").is_none(),
        "the creating caller must read its own task: {owned}"
    );
    assert_eq!(
        owned["result"]["status"],
        serde_json::json!("working"),
        "the held dispatch must still be working: {owned}"
    );

    // The unauthenticated call is denied at the kernel gate before any task
    // could be created; the route never sees it.
    let denied = call_tool_authed(addr, "slow-export", None).await;
    assert_sync_denial(&denied, "an unauthenticated declaring call");

    // The same task id is owner-safe against a caller that cannot authenticate.
    let foreign = get_task_authed(addr, &task_id, None).await;
    assert_invalid_params(&foreign, "tasks/get without credentials");

    // Release the held dispatch and let the task settle.
    let invocation = tokio::time::timeout(RAW_IO_TIMEOUT, route.recv())
        .await
        .expect("the route must receive the accepted call within 5s")
        .expect("the route channel must stay open");
    assert!(route.try_recv().is_err(), "a denied call must not dispatch");
    invocation
        .reply
        .send(McpToolResult {
            content: serde_json::json!("auth-done"),
            is_error: false,
        })
        .expect("the route reply must send");
    let completed = poll_task_until_authed(
        addr,
        &task_id,
        "authenticated task completion",
        Some("alice-token"),
        |reply| reply["result"]["status"] == serde_json::json!("completed"),
    )
    .await;
    assert_eq!(
        completed["result"]["result"]["content"][0]["text"],
        serde_json::json!("auth-done"),
        "the authenticated task must complete with the route reply: {completed}"
    );
}

/// A caller with a valid credential but without the `Authorized` plan's scope
/// is not authorized before task creation: the call falls through to the
/// synchronous path, where the route's policy renders its denial — no task
/// handle, no `taskId`.
#[tokio::test]
async fn task_not_created_for_unauthorized_caller() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["scoped-export"])),
            security_policy: Some(serde_json::json!({ "require": "auth" })),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    // `alice` authenticates but holds only `tasks:read`; the plan requires
    // `tasks:run`, so the authorization policy must not grant.
    let providers = provider_registry(&[("alice-token", auth_principal("alice", &["tasks:read"]))]);
    let policy = Arc::new(ScopePolicy::new(vec!["tasks:run".to_owned()], false));
    let plan = RouteSecurityPlan {
        access_mode: AccessMode::Authorized(policy.clone()),
        provider_ref: Some("test-idp".into()),
        transport: TransportId::Mcp,
        credential_sources: vec![CredentialSource::AuthorizationHeader],
        audience_binding: None,
    };
    let mut route =
        register_tool_with_plan(&handle, &owner, "scoped-export", plan, Some(providers));

    let call = tokio::spawn(call_tool_authed(addr, "scoped-export", Some("alice-token")));
    // The synchronous path dispatched the call: the route sees it, as it would
    // when the pipeline applies the authorization policy.
    let invocation = tokio::time::timeout(RAW_IO_TIMEOUT, route.recv())
        .await
        .expect("the route must receive the unauthorized call within 5s")
        .expect("the route channel must stay open");
    let principal = invocation
        .principal
        .expect("a valid credential must reach the route as a minted principal");
    // The denial is route-owned: run the plan's own policy on the invocation,
    // exactly as the pipeline would, and answer with its reason.
    let mut exchange = Exchange::new(Message::new(Body::Empty));
    camel_auth::install_carrier(&mut exchange, &principal);
    let decision = policy
        .evaluate(
            &mut exchange,
            &AuthContext {
                principal: &principal,
                transport: TransportId::Mcp,
            },
        )
        .await
        .expect("the plan policy must evaluate");
    let reason = match decision {
        AuthorizationDecision::Denied { reason, .. } => reason,
        other => panic!("the missing scope must deny, got {other:?}"),
    };
    invocation
        .reply
        .send(McpToolResult {
            content: serde_json::json!({ "error": reason }),
            is_error: true,
        })
        .expect("the route denial must send");
    let reply = tokio::time::timeout(RAW_IO_TIMEOUT, call)
        .await
        .expect("tools/call must answer within 5s")
        .expect("the raw tools/call task must not panic");

    assert!(
        reply.get("error").is_none(),
        "an unauthorized caller must be served, not errored: {reply}"
    );
    assert_eq!(
        reply["result"]["resultType"],
        serde_json::json!("complete"),
        "an unauthorized caller gets the synchronous result: {reply}"
    );
    assert!(
        reply["result"].get("taskId").is_none(),
        "an unauthorized caller must not receive a task handle: {reply}"
    );
    assert_eq!(
        reply["result"]["isError"],
        serde_json::json!(true),
        "the route's denial must ride the plain CallToolResult: {reply}"
    );
    let text = reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("the denial must be a text block: {reply}"));
    assert!(
        text.contains("missing required scope(s): tasks:run"),
        "the synchronous denial must come from the plan's policy, got: {text}"
    );
}

/// A task is observable only to the principal that created it: a different
/// principal — with or without a credential — reads and cancels it exactly as
/// if it never existed (`-32602`).
#[tokio::test]
async fn task_foreign_caller_gets_unknown_task() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["slow-export"])),
            security_policy: Some(serde_json::json!({ "require": "auth" })),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    let providers = provider_registry(&[
        ("alice-token", auth_principal("alice", &["tasks:run"])),
        ("bob-token", auth_principal("bob", &["tasks:run"])),
    ]);
    let mut route = register_tool_with_plan(
        &handle,
        &owner,
        "slow-export",
        scoped_plan(&["tasks:run"]),
        Some(providers),
    );

    let reply = call_tool_authed(addr, "slow-export", Some("alice-token")).await;
    let task_id = task_handle_id(&reply, "the owner's declaring call");

    // Caller B without a credential.
    let foreign = get_task_authed(addr, &task_id, None).await;
    assert_invalid_params(&foreign, "a credential-less caller's tasks/get");
    let foreign = cancel_task_authed(addr, &task_id, None).await;
    assert_invalid_params(&foreign, "a credential-less caller's tasks/cancel");

    // Caller B as a second principal with the same scope but a different
    // subject: the owner tag records `provider_id:subject`, so this differs.
    let foreign = get_task_authed(addr, &task_id, Some("bob-token")).await;
    assert_invalid_params(&foreign, "a foreign principal's tasks/get");
    let foreign = cancel_task_authed(addr, &task_id, Some("bob-token")).await;
    assert_invalid_params(&foreign, "a foreign principal's tasks/cancel");

    // The owner still reads it.
    let owned = get_task_authed(addr, &task_id, Some("alice-token")).await;
    assert!(
        owned.get("error").is_none(),
        "the creating caller must read its own task: {owned}"
    );
    assert_eq!(
        owned["result"]["status"],
        serde_json::json!("working"),
        "the held dispatch must still be working: {owned}"
    );

    let invocation = tokio::time::timeout(RAW_IO_TIMEOUT, route.recv())
        .await
        .expect("the route must receive the owner's call within 5s")
        .expect("the route channel must stay open");
    invocation
        .reply
        .send(McpToolResult {
            content: serde_json::json!("owner-done"),
            is_error: false,
        })
        .expect("the route reply must send");
}

/// At the live-task cap the server serves the call synchronously instead of
/// failing it, and the cap stays atomic under concurrency: eight simultaneous
/// declaring calls yield exactly one task and seven sync fallbacks.
// current_thread is load-bearing: the server sends the invocation before the
// cap decision and no await separates send from spawn, so receive-all-then-
// release only holds without preemption. Do not change the flavor without
// revisiting this ordering.
#[tokio::test(flavor = "current_thread")]
async fn task_cap_falls_back_to_synchronous() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(serde_json::json!({
                "tools": ["slow-export"],
                "max_live_tasks": 1,
            })),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    let mut route = register_tool(&handle, &owner, "slow-export");

    let mut calls = Vec::new();
    for _ in 0..8 {
        calls.push(tokio::spawn(raw_call(
            addr,
            "tools/call",
            tool_call("slow-export"),
            true,
        )));
    }

    // Every call sends its invocation before the cap decision, and the route
    // channel's capacity is exactly 8: receive all of them before releasing
    // any, or a sync fallback would hold the route while the test waits.
    let mut invocations = Vec::new();
    for _ in 0..8 {
        let invocation = tokio::time::timeout(RAW_IO_TIMEOUT, route.recv())
            .await
            .expect("the route must receive every call within 5s")
            .expect("the route channel must stay open");
        invocations.push(invocation);
    }
    for invocation in invocations {
        invocation
            .reply
            .send(McpToolResult {
                content: serde_json::json!("cap-done"),
                is_error: false,
            })
            .expect("the route reply must send");
    }

    let mut task_ids = Vec::new();
    let mut sync_fallbacks = 0usize;
    for call in calls {
        let reply = tokio::time::timeout(RAW_IO_TIMEOUT, call)
            .await
            .expect("every tools/call must answer within 5s")
            .expect("the raw tools/call task must not panic");
        assert!(
            reply.get("error").is_none(),
            "the cap must serve, never fail: {reply}"
        );
        match reply["result"]["resultType"].as_str() {
            Some("task") => task_ids.push(task_handle_id(&reply, "the capped call")),
            Some("complete") => {
                sync_fallbacks += 1;
                assert!(
                    reply["result"].get("taskId").is_none(),
                    "a sync fallback must not carry a taskId: {reply}"
                );
                assert_eq!(
                    reply["result"]["content"][0]["text"],
                    serde_json::json!("cap-done"),
                    "the fallback answer must ride the plain CallToolResult: {reply}"
                );
            }
            other => panic!("unexpected tools/call reply shape ({other:?}): {reply}"),
        }
    }
    assert_eq!(
        task_ids.len(),
        1,
        "exactly one call may become a task at max_live_tasks 1, got {task_ids:?}"
    );
    assert_eq!(
        sync_fallbacks, 7,
        "the other seven calls must fall back to the synchronous path"
    );

    // The one task still completes as a task with its route's result.
    let task_id = task_ids
        .into_iter()
        .next()
        .expect("the capped call must have produced a task id");
    let completed = poll_task_until(addr, &task_id, "capped task completion", |reply| {
        reply["result"]["status"] == serde_json::json!("completed")
    })
    .await;
    assert_eq!(
        completed["result"]["result"]["content"][0]["text"],
        serde_json::json!("cap-done"),
        "the capped task must complete with its route reply: {completed}"
    );
}

/// `resources/read` is not task-eligible: a declaring caller still gets the
/// resource contents synchronously, with no `resultType: "task"`.
#[tokio::test]
async fn resource_read_does_not_create_a_task() {
    let bind = next_bind();
    let (addr, handle) = spawn_with_tasks(
        &bind,
        ServerOptions {
            tasks: Some(tasks_block(&["slow-export"])),
            ..Default::default()
        },
    )
    .await;
    let owner = Arc::new(());
    let (tx, mut rx) = mpsc::channel::<McpResourceRead>(8);
    handle
        .resource_registry
        .register(
            "crm://doc".to_string(),
            "doc-route".to_string(),
            tx,
            Arc::downgrade(&owner),
        )
        .expect("resource must register");
    handle.resource_registry.mark_ready("crm://doc");

    let read = tokio::spawn(raw_call(
        addr,
        "resources/read",
        serde_json::json!({ "uri": "crm://doc" }),
        true,
    ));
    let resource_read = tokio::time::timeout(RAW_IO_TIMEOUT, rx.recv())
        .await
        .expect("the resource route must receive the read within 5s")
        .expect("the resource route channel must stay open");
    resource_read
        .reply
        .send(McpResource {
            uri: "crm://doc".to_string(),
            content: b"hello-doc".to_vec(),
            mime_type: "text/plain".to_string(),
        })
        .expect("the resource reply must send");
    let reply = tokio::time::timeout(RAW_IO_TIMEOUT, read)
        .await
        .expect("resources/read must answer within 5s")
        .expect("the raw resources/read task must not panic");

    assert!(
        reply.get("error").is_none(),
        "a served resource read must not answer a JSON-RPC error: {reply}"
    );
    assert_ne!(
        reply["result"]["resultType"],
        serde_json::json!("task"),
        "a resource read must not answer a task handle: {reply}"
    );
    assert!(
        reply["result"].get("taskId").is_none(),
        "a resource read must not carry a taskId: {reply}"
    );
    assert_eq!(
        reply["result"]["contents"][0]["text"],
        serde_json::json!("hello-doc"),
        "the reply must carry the resource content: {reply}"
    );
    assert_eq!(
        reply["result"]["contents"][0]["uri"],
        serde_json::json!("crm://doc"),
        "the reply must carry the resource URI: {reply}"
    );
}
