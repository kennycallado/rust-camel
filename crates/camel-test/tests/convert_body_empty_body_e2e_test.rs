//! End-to-end tests for `convert_body_to` over an empty body.
//!
//! Strict `json`/`xml` conversions must keep failing with
//! `CamelError::TypeConversionFailed`; `text`/`bytes` must complete with an
//! empty payload once task 2.1 lands.
//!
//! RED on main 4d729c8be (2 passed: json, xml strict; 2 failed):
//! - convert_body_to_text_over_empty_body_completes: unwrap on Err(TypeConversionFailed("cannot convert Empty body to Text"))
//! - convert_body_to_bytes_over_empty_body_completes: unwrap on Err(TypeConversionFailed("cannot convert Empty body to Bytes"))

use camel_api::{Body, CamelError, Exchange, Message};
use camel_bean::BeanRegistry;
use camel_component_log::LogComponent;
use camel_core::{DefaultRouteController, Registry};
use camel_dsl::{compile_declarative_route, parse_yaml_to_declarative};
use std::sync::{Arc, Mutex as StdMutex};
use tower::ServiceExt;

/// Build a controller whose registry can resolve the `log:` sink at compile
/// time (an empty registry cannot — `resolve_component` only reads it).
fn create_test_controller_with_registry() -> DefaultRouteController {
    let mut registry = Registry::new();
    registry.register(Arc::new(LogComponent::new()));
    DefaultRouteController::with_beans(
        Arc::new(StdMutex::new(registry)),
        Arc::new(StdMutex::new(BeanRegistry::new())),
    )
}

fn compile_yaml_route(controller: &DefaultRouteController, yaml: &str) -> camel_api::BoxProcessor {
    let mut routes = parse_yaml_to_declarative(yaml).expect("YAML parse should succeed");
    let route = routes.remove(0);
    let route_def = compile_declarative_route(route).expect("declarative compile should succeed");
    controller
        .compile_route_definition(route_def)
        .expect("route definition compile should succeed")
}

#[tokio::test(flavor = "multi_thread")]
async fn convert_body_to_text_over_empty_body_completes() {
    let controller = create_test_controller_with_registry();
    let pipeline = compile_yaml_route(
        &controller,
        r#"
routes:
  - id: "empty-convert-text"
    from: "direct:start"
    steps:
      - convert_body_to: "text"
      - to: "log:e2e"
"#,
    );

    let exchange = Exchange::new(Message::new(Body::Empty));
    let result = pipeline.oneshot(exchange).await.unwrap();

    assert!(matches!(&result.input.body, Body::Text(s) if s.is_empty()));
}

#[tokio::test(flavor = "multi_thread")]
async fn convert_body_to_json_over_empty_body_stays_strict() {
    let controller = create_test_controller_with_registry();
    let pipeline = compile_yaml_route(
        &controller,
        r#"
routes:
  - id: "empty-convert-json"
    from: "direct:start"
    steps:
      - convert_body_to: "json"
      - to: "log:e2e"
"#,
    );

    let exchange = Exchange::new(Message::new(Body::Empty));
    let result = pipeline.oneshot(exchange).await;

    assert!(
        matches!(result, Err(CamelError::TypeConversionFailed(_))),
        "empty body to json must stay strict, got: {result:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn convert_body_to_xml_over_empty_body_stays_strict() {
    let controller = create_test_controller_with_registry();
    let pipeline = compile_yaml_route(
        &controller,
        r#"
routes:
  - id: "empty-convert-xml"
    from: "direct:start"
    steps:
      - convert_body_to: "xml"
      - to: "log:e2e"
"#,
    );

    let exchange = Exchange::new(Message::new(Body::Empty));
    let result = pipeline.oneshot(exchange).await;

    assert!(
        matches!(result, Err(CamelError::TypeConversionFailed(_))),
        "empty body to xml must stay strict, got: {result:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn convert_body_to_bytes_over_empty_body_completes() {
    let controller = create_test_controller_with_registry();
    let pipeline = compile_yaml_route(
        &controller,
        r#"
routes:
  - id: "empty-convert-bytes"
    from: "direct:start"
    steps:
      - convert_body_to: "bytes"
      - to: "log:e2e"
"#,
    );

    let exchange = Exchange::new(Message::new(Body::Empty));
    let result = pipeline.oneshot(exchange).await.unwrap();

    assert!(matches!(&result.input.body, Body::Bytes(b) if b.is_empty()));
}
