//! Destination-template guard at the builder registration boundary.
//!
//! A static destination URI (`to`, `to_layered`, `wire_tap`, `enrich`,
//! `poll_enrich`, `dead_letter_channel`, `handled_by`) is resolved once at
//! route registration, so a runtime template token such as `${header.id}`
//! would reach the external system as literal text. Registration must reject
//! it and name the dynamic-destination alternatives.
//!
//! These tests pin the rejection message contract: token echo (the bare token
//! text, since the URI field is omitted from the message), the namespace
//! class, the send-semantics qualifier, the dynamic-destination alternatives,
//! and the step name. The rejection fires on `main` — `mock:` (and `file:`
//! for the poll_enrich pair) resolve these URIs, so acceptance would be
//! silent.

use camel_builder::{RouteBuilder, StepAccumulator};
use camel_component_mock::MockComponent;
use camel_core::CamelContext;
use tower::limit::ConcurrencyLimitLayer;

fn assert_fragments(message: &str, fragments: &[&str]) {
    for fragment in fragments {
        assert!(
            message.contains(fragment),
            "message {message:?} must contain {fragment:?}"
        );
    }
}

async fn test_context() -> CamelContext {
    let mut ctx = CamelContext::builder().build().await.unwrap();
    ctx.register_component(MockComponent::new());
    ctx
}

async fn test_context_with_file() -> CamelContext {
    let mut ctx = test_context().await;
    ctx.register_component(camel_component_file::FileComponent::new());
    ctx
}

#[tokio::test]
async fn builder_to_rejects_templated_uri_at_registration() {
    let ctx = test_context().await;
    let route = RouteBuilder::from("direct:in")
        .route_id("guard-builder-to")
        .to("mock:x/${header.id}")
        .build()
        .unwrap();

    let err = ctx
        .add_route_definition(route)
        .await
        .expect_err("a templated `to` must be rejected at registration")
        .to_string();
    assert_fragments(
        &err,
        &[
            "${header.id}",
            "namespace 'header'",
            "routing_slip",
            "recipient_list",
            "step 'to'",
        ],
    );
}

#[tokio::test]
async fn builder_to_accepts_clean_uri_at_registration() {
    let ctx = test_context().await;
    let route = RouteBuilder::from("direct:in")
        .route_id("guard-builder-to-clean")
        .to("mock:clean-builder")
        .build()
        .unwrap();

    ctx.add_route_definition(route)
        .await
        .expect("a clean `to` must register");
}

#[tokio::test]
async fn builder_to_layered_rejects_templated_uri_at_registration() {
    let ctx = test_context().await;
    let route = RouteBuilder::from("direct:in")
        .route_id("guard-builder-layered")
        .to_layered("mock:x/${header.id}", ConcurrencyLimitLayer::new(1))
        .build()
        .unwrap();

    let err = ctx
        .add_route_definition(route)
        .await
        .expect_err("a templated `to_layered` must be rejected at registration")
        .to_string();
    assert_fragments(
        &err,
        &[
            "${header.id}",
            "namespace 'header'",
            "routing_slip",
            "recipient_list",
            "step 'to_layered'",
        ],
    );
}

#[tokio::test]
async fn builder_to_layered_accepts_clean_uri_at_registration() {
    let ctx = test_context().await;
    let route = RouteBuilder::from("direct:in")
        .route_id("guard-builder-layered-clean")
        .to_layered("mock:clean-layered", ConcurrencyLimitLayer::new(1))
        .build()
        .unwrap();

    ctx.add_route_definition(route)
        .await
        .expect("a clean `to_layered` must register");
}

#[tokio::test]
async fn builder_wire_tap_rejects_templated_uri_at_registration() {
    let ctx = test_context().await;
    let route = RouteBuilder::from("direct:in")
        .route_id("guard-builder-wire-tap")
        .wire_tap("mock:x/${body}")
        .build()
        .unwrap();

    let err = ctx
        .add_route_definition(route)
        .await
        .expect_err("a templated `wire_tap` must be rejected at registration")
        .to_string();
    assert_fragments(
        &err,
        &[
            "${body}",
            "namespace 'body'",
            "a wire tap is a side send",
            "routing_slip",
            "recipient_list",
            "step 'wire_tap'",
        ],
    );
}

#[tokio::test]
async fn builder_wire_tap_accepts_clean_uri_at_registration() {
    let ctx = test_context().await;
    let route = RouteBuilder::from("direct:in")
        .route_id("guard-builder-wire-tap-clean")
        .wire_tap("mock:clean-tap")
        .build()
        .unwrap();

    ctx.add_route_definition(route)
        .await
        .expect("a clean `wire_tap` must register");
}

#[tokio::test]
async fn builder_enrich_rejects_templated_uri_at_registration() {
    let ctx = test_context().await;
    let route = RouteBuilder::from("direct:in")
        .route_id("guard-builder-enrich")
        .enrich("mock:x/${header.id}")
        .build()
        .unwrap();

    let err = ctx
        .add_route_definition(route)
        .await
        .expect_err("a templated `enrich` must be rejected at registration")
        .to_string();
    assert_fragments(
        &err,
        &[
            "${header.id}",
            "namespace 'header'",
            "enrichment merges the reply",
            "routing_slip",
            "recipient_list",
            "step 'enrich'",
        ],
    );
}

#[tokio::test]
async fn builder_enrich_accepts_clean_uri_at_registration() {
    let ctx = test_context().await;
    let route = RouteBuilder::from("direct:in")
        .route_id("guard-builder-enrich-clean")
        .enrich("mock:clean-enrich")
        .build()
        .unwrap();

    ctx.add_route_definition(route)
        .await
        .expect("a clean `enrich` must register");
}

/// The `file:` endpoint would create and expose a polling consumer for
/// `p-${header.id}`; the guard rejects it on `main`, and this test pins the
/// rejection message for that surface.
#[tokio::test]
async fn builder_poll_enrich_rejects_templated_uri_at_registration() {
    let ctx = test_context_with_file().await;
    let reject_dir = std::env::temp_dir().join("dgb-poll-reject/p-${header.id}");
    let route = RouteBuilder::from("direct:in")
        .route_id("guard-builder-poll-enrich")
        .poll_enrich(format!("file:{}", reject_dir.display()), 100)
        .build()
        .unwrap();

    let err = ctx
        .add_route_definition(route)
        .await
        .expect_err("a templated `poll_enrich` must be rejected at registration")
        .to_string();
    assert_fragments(
        &err,
        &[
            "namespace 'header'",
            "enrichment merges the reply",
            "routing_slip",
            "recipient_list",
            "step 'poll_enrich'",
            "${header.id}",
        ],
    );
}

#[tokio::test]
async fn builder_poll_enrich_accepts_clean_file_uri_at_registration() {
    let ctx = test_context_with_file().await;
    let clean_dir = std::env::temp_dir().join("dgb-poll-clean");
    let route = RouteBuilder::from("direct:in")
        .route_id("guard-builder-poll-enrich-clean")
        .poll_enrich(format!("file:{}", clean_dir.display()), 100)
        .build()
        .unwrap();

    ctx.add_route_definition(route)
        .await
        .expect("a clean `poll_enrich` file URI must register");
}

#[tokio::test]
async fn builder_dead_letter_channel_rejects_templated_uri() {
    let ctx = test_context().await;
    let route = RouteBuilder::from("direct:in")
        .route_id("guard-builder-dlc")
        .dead_letter_channel("mock:dlq/${header.id}")
        .build()
        .unwrap();

    let err = ctx
        .add_route_definition(route)
        .await
        .expect_err("a templated `dead_letter_channel` must be rejected at registration")
        .to_string();
    assert_fragments(
        &err,
        &[
            "step 'dead_letter_channel'",
            "${header.id}",
            "namespace 'header'",
            "routing_slip",
            "recipient_list",
        ],
    );
}

#[tokio::test]
async fn builder_dead_letter_channel_accepts_clean_uri() {
    let ctx = test_context().await;
    let route = RouteBuilder::from("direct:in")
        .route_id("guard-builder-dlc-clean")
        .dead_letter_channel("mock:clean-dlc")
        .build()
        .unwrap();

    ctx.add_route_definition(route)
        .await
        .expect("a clean `dead_letter_channel` must register");
}

#[tokio::test]
async fn builder_on_exception_handled_by_rejects_templated_uri() {
    let ctx = test_context().await;
    let route = RouteBuilder::from("direct:in")
        .route_id("guard-builder-handled-by")
        .on_exception(|_| true)
        .handled_by("mock:x/${exception.message}")
        .end_on_exception()
        .build()
        .unwrap();

    let err = ctx
        .add_route_definition(route)
        .await
        .expect_err("a templated `handled_by` must be rejected at registration")
        .to_string();
    assert_fragments(
        &err,
        &[
            "step 'handled_by'",
            "${exception.message}",
            "namespace 'exception'",
            "routing_slip",
            "recipient_list",
        ],
    );
}

#[tokio::test]
async fn builder_on_exception_handled_by_accepts_clean_uri() {
    let ctx = test_context().await;
    let route = RouteBuilder::from("direct:in")
        .route_id("guard-builder-handled-by-clean")
        .on_exception(|_| true)
        .handled_by("mock:clean-handled")
        .end_on_exception()
        .build()
        .unwrap();

    ctx.add_route_definition(route)
        .await
        .expect("a clean `handled_by` must register");
}
