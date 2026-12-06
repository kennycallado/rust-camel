//! Client-visible status proof for the validator failure boundary
//! (validator-payload-errors, task 1.4).
//!
//! `camel_http::pipeline_error_to_reply` is private, so the 400/500 mapping
//! is proven through a live `HttpConsumer`: a real route boots on a pre-bound
//! (staged) listener, `stream_cache` materializes the request body, and a raw
//! HTTP/1.1 client reads the status the transport chose.
//!
//! Two routes share one port and one compiled schema; the only difference is
//! `maxPayloadBytes=16` on `/oversized`, so the 500 is attributable to the
//! validator's `ProcessorError` (payload too large) and nothing else.

use std::io::ErrorKind;
use std::path::Path;
use std::time::Duration;

use camel_component_http::{HttpComponent, ServerRegistry};
use camel_component_validator::ValidatorComponent;
use camel_core::CamelContext;
use camel_dsl::yaml::parse_yaml;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Per-connect deadline: a wedged listener must fail the test, not park it.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Whole-response deadline: the read-to-EOF loop runs only inside this bound.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(10);

/// Schema requiring an integer at `/x`.
const JSON_SCHEMA: &str = r#"{"type":"object","properties":{"x":{"type":"integer"}}}"#;

/// Status code and body of one raw HTTP reply.
struct Reply {
    status: u16,
    body: Vec<u8>,
}

/// Bind an ephemeral loopback port and stage the listener with the HTTP
/// component's registry, so the consumer serves this exact socket and no
/// bind-probe/rebind window exists (itest-bound-ports).
async fn stage_listener() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind validator test listener");
    let port = listener.local_addr().expect("listener local_addr").port();
    ServerRegistry::global()
        .stage_listener(listener)
        .await
        .expect("stage validator test listener");
    port
}

/// Write the schema to a temp file that the caller keeps alive for the test.
fn write_schema() -> tempfile::NamedTempFile {
    use std::io::Write;

    let mut file = tempfile::Builder::new()
        .suffix(".json")
        .tempfile()
        .expect("create temp schema");
    file.write_all(JSON_SCHEMA.as_bytes())
        .expect("write temp schema");
    file
}

/// Minimal protobuf schema requiring a string `name` and int32 `age`.
const PROTO_PERSON: &[u8] = br#"
syntax = "proto3";
package test.v1;
message Person {
  string name = 1;
  int32 age = 2;
}
"#;

fn write_proto() -> tempfile::NamedTempFile {
    use std::io::Write;

    let mut file = tempfile::Builder::new()
        .suffix(".proto")
        .tempfile()
        .expect("create temp proto");
    file.write_all(PROTO_PERSON).expect("write temp proto");
    file
}

/// Boot a context with the two routes: `/validate` (no payload limit) and
/// `/oversized` (`maxPayloadBytes=16`). Both materialize the request body with
/// `stream_cache` before the validator, because the HTTP consumer delivers
/// `Body::Stream` and the validator's payload limit needs a sized body.
async fn boot_routes(port: u16, schema: &Path) -> CamelContext {
    let yaml = format!(
        r#"
routes:
  - id: validator-400
    from: "http://127.0.0.1:{port}/validate"
    steps:
      - stream_cache: true
      - to: "validator:{schema}"
  - id: validator-500
    from: "http://127.0.0.1:{port}/oversized"
    steps:
      - stream_cache: true
      - to: "validator:{schema}?maxPayloadBytes=16"
"#,
        schema = schema.display()
    );

    let mut ctx = CamelContext::builder()
        .build()
        .await
        .expect("build context");
    ctx.register_component(ValidatorComponent::new());
    ctx.register_component(HttpComponent::new());
    for def in parse_yaml(&yaml).expect("parse route YAML") {
        ctx.add_route_definition(def).await.expect("add route");
    }
    ctx.start().await.expect("start context");
    ctx
}

/// POST `body` as JSON to `path` over raw HTTP/1.1 and read the reply to EOF.
async fn post_json(port: u16, path: &str, body: &[u8]) -> Reply {
    let mut sock = tokio::time::timeout(
        CONNECT_TIMEOUT,
        tokio::net::TcpStream::connect(("127.0.0.1", port)),
    )
    .await
    .expect("connect to validator test server timed out after 5s")
    .expect("connect to validator test server");

    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    sock.write_all(head.as_bytes())
        .await
        .expect("write request head");
    sock.write_all(body).await.expect("write request body");

    let mut raw = Vec::new();
    tokio::time::timeout(RESPONSE_TIMEOUT, async {
        let mut chunk = [0u8; 4096];
        loop {
            match sock.read(&mut chunk).await {
                Ok(0) => break,
                Ok(n) => raw.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == ErrorKind::ConnectionReset => break,
                Err(e) => panic!("read response: {e}"),
            }
        }
    })
    .await
    .expect("read response timed out after 10s");

    parse_reply(&raw)
}

/// Split a raw HTTP/1.1 reply into its status code and body.
fn parse_reply(raw: &[u8]) -> Reply {
    let header_end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("reply must carry a header terminator");
    let head = String::from_utf8_lossy(&raw[..header_end]);
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .expect("reply status line must carry a numeric status");
    Reply {
        status,
        body: raw[header_end + 4..].to_vec(),
    }
}

/// A schema rejection is a client fault: the shared transport mapping answers
/// 400 with the `validation_error` code and the schema violation text.
#[tokio::test(flavor = "multi_thread")]
async fn validation_error_from_the_validator_answers_400() {
    let schema = write_schema();
    let port = stage_listener().await;
    let mut ctx = boot_routes(port, schema.path()).await;

    let reply = post_json(port, "/validate", br#"{"x":"s"}"#).await;
    assert_eq!(
        reply.status,
        400,
        "schema rejection must answer 400, body: {}",
        String::from_utf8_lossy(&reply.body)
    );

    let parsed: serde_json::Value =
        serde_json::from_slice(&reply.body).expect("400 body must be JSON");
    assert_eq!(
        parsed["error"], "validation_error",
        "400 body must carry the validation_error code, got: {parsed}"
    );
    let message = parsed["message"]
        .as_str()
        .expect("400 body must carry a message");
    assert!(
        message.contains(r#"is not of type "integer" at /x"#),
        "message must carry the schema violation and instance path, got: {message}"
    );

    ctx.stop().await.expect("stop context");
}

/// A payload over `maxPayloadBytes` is an engine/policy fault: the same
/// component, through the same mapping, answers 500. The identical body on the
/// unlimited route answers 200, so the only difference is the payload limit.
#[tokio::test(flavor = "multi_thread")]
async fn processor_error_from_the_validator_answers_500() {
    let schema = write_schema();
    let port = stage_listener().await;
    let mut ctx = boot_routes(port, schema.path()).await;

    // 26 bytes: over the 16-byte limit and far under the stream_cache
    // threshold, so stream_cache materializes the body and the payload-limit
    // arm fires.
    let body = br#"{"x":1,"pad":"0123456789"}"#;
    assert_eq!(body.len(), 26, "fixture body must be 26 bytes");

    let oversized = post_json(port, "/oversized", body).await;
    assert_eq!(
        oversized.status,
        500,
        "payload too large must answer 500, body: {}",
        String::from_utf8_lossy(&oversized.body)
    );
    assert_eq!(
        String::from_utf8_lossy(&oversized.body),
        "Internal Server Error",
        "500 fallback body"
    );

    let unlimited = post_json(port, "/validate", body).await;
    assert_eq!(
        unlimited.status,
        200,
        "the same body on the unlimited route must pass, body: {}",
        String::from_utf8_lossy(&unlimited.body)
    );

    ctx.stop().await.expect("stop context");
}

/// Regression proof for validator-error-boundary: an `http ->
/// validator(protobuf)` route without a conversion step used to answer
/// 400 (ValidationError) for the unconverted stream; it must answer the
/// 5xx class (plain `Internal Server Error` fallback body). The
/// converted paths keep 200 / 400.
#[tokio::test(flavor = "multi_thread")]
async fn protobuf_unconverted_stream_answers_500_and_converted_body_flows() {
    let port = stage_listener().await;
    let proto = write_proto();
    let yaml = format!(
        r#"
routes:
  - id: pb-nostream
    from: "http://127.0.0.1:{port}/nostream"
    steps:
      - to: "validator:{proto}?message=test.v1.Person"
  - id: pb-valid
    from: "http://127.0.0.1:{port}/valid"
    steps:
      - stream_cache: true
      - to: "validator:{proto}?message=test.v1.Person"
  - id: pb-invalid
    from: "http://127.0.0.1:{port}/invalid"
    steps:
      - stream_cache: true
      - to: "validator:{proto}?message=test.v1.Person"
"#,
        port = port,
        proto = proto.path().display()
    );

    let mut ctx = CamelContext::builder()
        .build()
        .await
        .expect("build context");
    ctx.register_component(ValidatorComponent::new());
    ctx.register_component(HttpComponent::new());
    for def in parse_yaml(&yaml).expect("parse route YAML") {
        ctx.add_route_definition(def).await.expect("add route");
    }
    ctx.start().await.expect("start context");

    let valid_body = br#"{"name":"Ann","age":1}"#;
    let nostream = post_json(port, "/nostream", valid_body).await;
    assert_eq!(
        nostream.status,
        500,
        "unconverted stream must answer the 5xx class, body: {}",
        String::from_utf8_lossy(&nostream.body)
    );
    assert_eq!(
        String::from_utf8_lossy(&nostream.body),
        "Internal Server Error",
        "the 500 fallback body is plain text, no JSON code"
    );

    let valid = post_json(port, "/valid", valid_body).await;
    assert_eq!(
        valid.status,
        200,
        "a converted valid body must pass, body: {}",
        String::from_utf8_lossy(&valid.body)
    );

    let invalid = post_json(port, "/invalid", br#"{"name":123}"#).await;
    assert_eq!(
        invalid.status,
        400,
        "a descriptor-violating payload must answer 400, body: {}",
        String::from_utf8_lossy(&invalid.body)
    );
    let invalid_json: serde_json::Value =
        serde_json::from_slice(&invalid.body).expect("400 body must be the JSON error reply");
    assert_eq!(
        invalid_json["error"],
        "validation_error",
        "400 body must carry the validation_error code, got: {}",
        String::from_utf8_lossy(&invalid.body)
    );

    ctx.stop().await.expect("stop context");
}
