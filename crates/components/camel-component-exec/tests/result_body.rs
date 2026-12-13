//! Integration tests for the `resultBody` endpoint option.
//!
//! Producers are constructed through the ENDPOINT path on purpose: the query
//! option only reaches a producer via `ExecEndpoint::create_producer`
//! (`ExecProducer::new` defaults to `ExecResultBody::Json`).

use std::sync::Arc;

use base64::Engine;
use camel_api::{Body, BoxProcessor, Exchange};
use camel_component_api::{
    Component, ComponentBundle, NoOpComponentContext, ProducerContext, RuntimeObservability,
};
use camel_component_exec::{
    ExecBundle, ExecComponent,
    headers::{
        CAMEL_EXEC_ARGS, CAMEL_EXEC_EXIT_ACCEPTED, CAMEL_EXEC_EXIT_CODE, CAMEL_EXEC_PROFILE,
        CAMEL_EXEC_STDERR, CAMEL_EXEC_STDERR_TRUNCATED, CAMEL_EXEC_STDOUT_TRUNCATED,
        CAMEL_EXEC_TIMED_OUT,
    },
};
use tower::Service;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Byte-exact profile (printf), uncapped echo profile, and a truncating profile.
const PROFILES: &str = r#"
[[profiles]]
name = "p"
executable = "printf"
args = { allow = "any" }
accepted_exit_codes = [0]
timeout_secs = 5

[[profiles]]
name = "echo"
executable = "echo"
args = { allow = "any" }
accepted_exit_codes = [0]
timeout_secs = 5

[[profiles]]
name = "trunc"
executable = "echo"
args = { allow = "any" }
accepted_exit_codes = [0]
timeout_secs = 5
stdout_max_bytes = 4
"#;

/// Build a validated bundle from a profiles TOML snippet (workspace_root = ".").
fn make_cfg(profiles_toml: &str) -> ExecBundle {
    let s = format!("workspace_root = \".\"\n{profiles_toml}");
    let value: toml::Value = toml::from_str(&s).expect("profiles TOML must parse");
    ExecBundle::from_toml(value).expect("bundle must validate")
}

/// Drive the ENDPOINT construction path so the query option is honoured.
fn producer_for(bundle: &ExecBundle, uri: &str) -> BoxProcessor {
    let component = ExecComponent::new(bundle.config().clone());
    let endpoint = component
        .create_endpoint(uri, &NoOpComponentContext)
        .unwrap_or_else(|e| panic!("create_endpoint({uri}) failed: {e}"));
    let rt: Arc<dyn RuntimeObservability> = Arc::new(NoOpComponentContext);
    endpoint
        .create_producer(rt, &ProducerContext::new())
        .unwrap_or_else(|e| panic!("create_producer({uri}) failed: {e}"))
}

/// Extract the raw body bytes; panics on any other body variant.
fn body_bytes_from_exchange(ex: &Exchange) -> &[u8] {
    match &ex.input.body {
        Body::Bytes(b) => b.as_ref(),
        other => panic!("expected Body::Bytes, got {other:?}"),
    }
}

/// Set the CamelExecArgs header on an exchange.
fn set_args(ex: &mut Exchange, args: &[&str]) {
    let v: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    ex.input.headers.insert(
        CAMEL_EXEC_ARGS.to_string(),
        serde_json::to_value(v).expect("args must serialize"),
    );
}

fn args_exchange(args: &[&str]) -> Exchange {
    let mut ex = Exchange::default();
    set_args(&mut ex, args);
    ex
}

// ---------------------------------------------------------------------------
// resultBody=stdout: exact bytes, non-UTF8 preserved
// ---------------------------------------------------------------------------

#[tokio::test]
async fn result_body_stdout_yields_exact_stdout_bytes_including_non_utf8() {
    let bundle = make_cfg(PROFILES);
    let mut producer = producer_for(&bundle, "exec:p?resultBody=stdout");
    // printf renders its format string: "\xff" is a single 0xFF byte.
    let exchange = producer
        .call(args_exchange(&["\\xff"]))
        .await
        .expect("printf must succeed");

    let bytes = body_bytes_from_exchange(&exchange);
    assert_eq!(
        bytes,
        &[0xFF],
        "body must be the raw stdout byte 0xFF, not base64 or lossy text"
    );
}

// ---------------------------------------------------------------------------
// No query: body stays the structured JSON result
// ---------------------------------------------------------------------------

#[tokio::test]
async fn result_body_default_stays_json() {
    let bundle = make_cfg(PROFILES);
    // Both spec GIVENs: no query AND explicit `resultBody=json` must reach the
    // producer with the JSON body mode (endpoint→producer wiring pinned for each).
    for uri in ["exec:echo", "exec:echo?resultBody=json"] {
        let mut producer = producer_for(&bundle, uri);
        let exchange = producer
            .call(args_exchange(&["-n", "hello"]))
            .await
            .expect("echo must succeed");

        let value = match &exchange.input.body {
            Body::Json(v) => v.clone(),
            other => panic!("expected Body::Json, got {other:?}"),
        };
        let stdout_b64 = value
            .get("stdout")
            .and_then(|v| v.as_str())
            .expect("json body must carry a stdout string");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(stdout_b64)
            .expect("stdout must be standard base64");
        assert_eq!(
            decoded, b"hello",
            "default body is the pre-change behaviour (uri {uri})"
        );
    }
}

// ---------------------------------------------------------------------------
// resultBody=stdout: headers unchanged
// ---------------------------------------------------------------------------

#[tokio::test]
async fn result_body_stdout_headers_unchanged() {
    let bundle = make_cfg(PROFILES);
    let mut producer = producer_for(&bundle, "exec:echo?resultBody=stdout");
    let exchange = producer
        .call(args_exchange(&["-n", "hello"]))
        .await
        .expect("echo must succeed");

    assert_eq!(body_bytes_from_exchange(&exchange), b"hello");

    let h = &exchange.input.headers;
    assert_eq!(
        h.get(CAMEL_EXEC_EXIT_CODE),
        Some(&serde_json::Value::from(0))
    );
    assert_eq!(
        h.get(CAMEL_EXEC_EXIT_ACCEPTED),
        Some(&serde_json::Value::Bool(true))
    );
    assert_eq!(
        h.get(CAMEL_EXEC_TIMED_OUT),
        Some(&serde_json::Value::Bool(false))
    );
    assert_eq!(
        h.get(CAMEL_EXEC_STDOUT_TRUNCATED),
        Some(&serde_json::Value::Bool(false))
    );
    assert_eq!(
        h.get(CAMEL_EXEC_STDERR_TRUNCATED),
        Some(&serde_json::Value::Bool(false))
    );
    assert_eq!(
        h.get(CAMEL_EXEC_STDERR),
        Some(&serde_json::Value::String(String::new())),
        "stderr header carries the lossy string (empty here)"
    );
    assert_eq!(
        h.get(CAMEL_EXEC_PROFILE),
        Some(&serde_json::Value::String("echo".to_string()))
    );
}

// ---------------------------------------------------------------------------
// resultBody=stdout with truncation: first cap bytes + truncated header
// ---------------------------------------------------------------------------

#[tokio::test]
async fn result_body_truncated_stdout_yields_truncated_bytes() {
    let bundle = make_cfg(PROFILES);
    let mut producer = producer_for(&bundle, "exec:trunc?resultBody=stdout");
    let exchange = producer
        .call(args_exchange(&["0123456789"]))
        .await
        .expect("echo must succeed");

    assert_eq!(
        body_bytes_from_exchange(&exchange),
        b"0123",
        "body must be exactly the first stdout_max_bytes bytes"
    );
    assert_eq!(
        exchange.input.headers.get(CAMEL_EXEC_STDOUT_TRUNCATED),
        Some(&serde_json::Value::Bool(true)),
        "truncation must be signalled"
    );
}
