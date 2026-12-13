//! Composition proof: `exec?resultBody=stdout` → `unmarshal: base64` in a
//! real `direct:` route.
//!
//! The positive test boots a route whose `To` step carries `resultBody=stdout`
//! (the producer then emits the raw stdout bytes) followed by a declarative
//! unmarshal step built from [`Base64DataFormat`]. The negative control boots
//! the same route WITHOUT the option: the default body is the `ExecResult`
//! JSON object, so the base64 unmarshal fails on the body-type conversion and
//! the route returns that error. That failure is the reason the option exists.

use std::sync::Arc;

use camel_api::{BoxProcessor, CamelError, Exchange, IdentityProcessor, Message, OpaqueProcessor};
use camel_component_api::{ComponentBundle, NoOpComponentContext, RuntimeObservability};
use camel_component_direct::DirectComponent;
use camel_component_exec::{ExecBundle, headers::CAMEL_EXEC_ARGS};
use camel_core::route::BuilderStep;
use camel_core::{CamelContext, RouteDefinition};
use camel_processor::{Base64DataFormat, UnmarshalService};
use tower::ServiceExt;

/// `echo` profile: prints its args verbatim, uncapped, exit 0 accepted.
const PROFILES: &str = r#"
[[profiles]]
name = "b64"
executable = "echo"
args = { allow = "any" }
accepted_exit_codes = [0]
timeout_secs = 5
"#;

/// Runtime observability stub for `create_producer`.
fn test_rt() -> Arc<dyn RuntimeObservability> {
    Arc::new(NoOpComponentContext)
}

/// Validated exec bundle from the profiles snippet (`workspace_root = "."`).
fn bundle() -> ExecBundle {
    let s = format!("workspace_root = \".\"\n{PROFILES}");
    let value: toml::Value = toml::from_str(&s).expect("profiles TOML must parse");
    ExecBundle::from_toml(value).expect("bundle must validate")
}

/// A `direct:in` route: `To(to_uri)` → unmarshal base64.
///
/// `to_uri` is the only difference between the positive route and the
/// negative control, which is exactly the `resultBody=stdout` option.
fn composition_route(to_uri: &str) -> RouteDefinition {
    RouteDefinition::new(
        "direct:in",
        vec![
            BuilderStep::To(to_uri.to_string()),
            BuilderStep::Processor(OpaqueProcessor(BoxProcessor::new(UnmarshalService::new(
                IdentityProcessor,
                Arc::new(Base64DataFormat::default()),
            )))),
        ],
    )
    .with_route_id("composition")
}

/// Boot a context with `direct:` + exec registered and the route compiled.
async fn boot(to_uri: &str) -> CamelContext {
    let mut ctx = CamelContext::builder()
        .build()
        .await
        .expect("context build");
    ctx.register_component(DirectComponent::new());
    bundle().register_all(&mut ctx);

    ctx.add_route_definition(composition_route(to_uri))
        .await
        .expect("route must compile");
    ctx.start().await.expect("context start failed");
    ctx
}

/// The stimulus: `echo -n aGVsbG8=` → stdout is base64("hello").
fn stimulus() -> Exchange {
    let mut ex = Exchange::new(Message::new("ignored"));
    ex.input.headers.insert(
        CAMEL_EXEC_ARGS.to_string(),
        serde_json::json!(["-n", "aGVsbG8="]),
    );
    ex
}

/// Send an exchange into a `direct:` endpoint and return the pipeline result.
async fn send_to_direct(
    ctx: &CamelContext,
    endpoint_uri: &str,
    exchange: Exchange,
) -> Result<Exchange, CamelError> {
    let component = ctx
        .registry()
        .get("direct")
        .expect("direct component not registered");
    let producer_ctx = ctx.producer_context();
    let endpoint = component
        .create_endpoint(endpoint_uri, ctx)
        .expect("failed to create direct endpoint");
    let producer = endpoint
        .create_producer(test_rt(), &producer_ctx)
        .expect("failed to create direct producer");
    producer.oneshot(exchange).await
}

/// Flatten an error and its `source()` chain into one searchable string.
fn error_chain(err: &CamelError) -> String {
    let mut out = err.to_string();
    let mut current: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(err);
    while let Some(e) = current {
        out.push_str(" | ");
        out.push_str(&e.to_string());
        current = std::error::Error::source(e);
    }
    out
}

// ---------------------------------------------------------------------------
// Positive: resultBody=stdout → unmarshal base64 yields the decoded bytes
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn composition_exec_stdout_then_unmarshal_base64_route() {
    let mut ctx = boot("exec:b64?resultBody=stdout").await;

    let result = send_to_direct(&ctx, "direct:in", stimulus())
        .await
        .expect("route must succeed with resultBody=stdout");

    match &result.input.body {
        camel_api::Body::Bytes(b) => assert_eq!(
            b.as_ref(),
            b"hello",
            "unmarshal base64 must decode echo's stdout back to the original bytes"
        ),
        other => panic!("expected Body::Bytes(b\"hello\"), got {other:?}"),
    }

    ctx.stop().await.expect("context stop failed");
}

// ---------------------------------------------------------------------------
// Negative control: the default JSON body cannot be base64-unmarshalled
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn composition_default_json_body_does_not_decode() {
    let mut ctx = boot("exec:b64").await;

    let err = send_to_direct(&ctx, "direct:in", stimulus())
        .await
        .expect_err("the default ExecResult JSON body must not base64-decode");

    // Mechanism: the default body is `Body::Json(ExecResult)`, which
    // `Base64DataFormat::unmarshal` rejects in `raw_unmarshal_body` with a
    // `TypeConversionFailed` ("only supports Body::Bytes and Body::Text").
    // `UnmarshalService` returns that error unchanged and `direct:` propagates
    // it as the dispatch result, so the marker appears on the top-level
    // message (the source chain is scanned as well for robustness).
    let chain = error_chain(&err);
    assert!(
        chain.contains("Base64DataFormat::unmarshal"),
        "expected the base64 format conversion error in the chain, got: {chain}"
    );

    ctx.stop().await.expect("context stop failed");
}
