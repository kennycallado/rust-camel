//! Task 2.2: dynamic-send interception integration tests
//! (`intercept-dynamic-sends`).
//!
//! Dynamic resolver sends (`DynamicRouter`, `RoutingSlip`, `RecipientList`
//! and their declarative forms) consult the frozen `InterceptRules` at send
//! time inside the compiled endpoint resolver.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use camel_api::{
    BoxProcessor, BoxProcessorExt, CamelError, Exchange, LanguageExpressionDef, Message, Value,
};
use camel_component_direct::DirectComponent;
use camel_component_mock::MockComponent;
use camel_component_seda::SedaComponent;
use camel_core::intercept::{InterceptAction, InterceptRule, InterceptRules};
use camel_core::route::BuilderStep;
use camel_core::{CamelContext, RouteDefinition};
use camel_language_api::{Expression, Language, LanguageError, MutatingExpression, Predicate};
use tokio::sync::Notify;

/// File-local stub language that evaluates to the `target-uri` exchange
/// header on the FIRST evaluation and `Value::Null` thereafter (ONE-SHOT).
///
/// `DeclarativeDynamicRouter` re-evaluates its expression every iteration
/// and errors on repeated destinations (dynamic_router.rs:71-102); a sticky
/// header would trip that guard even when the unresolved destination was
/// legitimately skipped. Single-eval steps (recipient list, routing slip)
/// are unaffected.
struct HeaderUriLang;

impl Language for HeaderUriLang {
    fn name(&self) -> &'static str {
        "header-uri"
    }

    fn create_expression(&self, script: &str) -> Result<Box<dyn Expression>, LanguageError> {
        Ok(Box::new(HeaderUriExpr {
            script: script.to_string(),
            evaluated: AtomicBool::new(false),
        }))
    }

    fn create_predicate(&self, _script: &str) -> Result<Box<dyn Predicate>, LanguageError> {
        Err(LanguageError::EvalError(
            "header-uri create_predicate is not used".into(),
        ))
    }

    fn create_mutating_expression(
        &self,
        _script: &str,
    ) -> Result<Box<dyn MutatingExpression>, LanguageError> {
        Err(LanguageError::EvalError(
            "header-uri create_mutating_expression is not used".into(),
        ))
    }
}

struct HeaderUriExpr {
    script: String,
    evaluated: AtomicBool,
}

#[async_trait]
impl Expression for HeaderUriExpr {
    async fn evaluate(&self, exchange: &Exchange) -> Result<Value, LanguageError> {
        if self.evaluated.swap(true, Ordering::SeqCst) {
            return Ok(Value::Null);
        }
        match exchange.input.header("target-uri") {
            Some(Value::String(s)) => Ok(Value::String(s.clone())),
            _ => Ok(Value::String(self.script.clone())),
        }
    }
}

fn header_uri_expr(source: &str) -> LanguageExpressionDef {
    LanguageExpressionDef {
        language: "header-uri".to_string(),
        source: source.to_string(),
    }
}

fn skip_rule(uri: &str, target: &str) -> InterceptRules {
    InterceptRules::new(vec![InterceptRule {
        uri: uri.into(),
        action: InterceptAction::SkipTo { uri: target.into() },
    }])
    .expect("valid mock targets")
}

fn divert_rule(uri: &str, target: &str) -> InterceptRules {
    InterceptRules::new(vec![InterceptRule {
        uri: uri.into(),
        action: InterceptAction::DivertCopyTo { uri: target.into() },
    }])
    .expect("valid mock targets")
}

async fn boot_dynamic_context(rules: InterceptRules) -> (CamelContext, MockComponent) {
    let (mut ctx, mock) = super::common::boot_context_with_intercept(Some(rules)).await;
    ctx.register_language("header-uri", Box::new(HeaderUriLang))
        .expect("register header-uri language");
    (ctx, mock)
}

async fn boot_dynamic_context_without_mock(rules: InterceptRules) -> CamelContext {
    let mut ctx = CamelContext::builder()
        .with_intercept_rules(rules)
        .build()
        .await
        .expect("build context");
    ctx.register_component(DirectComponent::new());
    ctx.register_component(SedaComponent::new());
    ctx.register_language("header-uri", Box::new(HeaderUriLang))
        .expect("register header-uri language");
    ctx
}

fn notify_producer(notify: Arc<Notify>) -> BoxProcessor {
    BoxProcessor::from_fn(move |ex| {
        let notify = Arc::clone(&notify);
        Box::pin(async move {
            // Must stay `notify_one`: it stores a permit when no waiter is
            // registered, so a delivery that completed before
            // `assert_no_delivery` registers still fails the assertion.
            // `notify_waiters` (the gauge idiom) would store no permit and
            // make the post-hoc check vacuous.
            notify.notify_one();
            Ok(ex)
        })
    })
}

async fn register_route(ctx: &CamelContext, from: &str, steps: Vec<BuilderStep>, route_id: &str) {
    ctx.add_route_definition(RouteDefinition::new(from, steps).with_route_id(route_id))
        .await
        .expect("route must register");
}

async fn assert_mock_count(mock: &MockComponent, name: &str, expected: usize) {
    match mock.get_endpoint(name) {
        Some(endpoint) => {
            if expected > 0 {
                endpoint
                    .await_exchanges(expected, super::common::TEST_TIMEOUT)
                    .await;
            }
            endpoint.assert_exchange_count(expected).await;
        }
        None => assert_eq!(
            expected, 0,
            "mock endpoint '{name}' was never created, expected {expected} deliveries"
        ),
    }
}

async fn assert_no_delivery(notify: &Notify) {
    let outcome = tokio::time::timeout(super::common::TEST_TIMEOUT, notify.notified()).await;
    assert!(
        outcome.is_err(),
        "rec:sink must not receive a delivery within TEST_TIMEOUT"
    );
}

/// Add the `direct:in` dynamic-send route, start the context, send one
/// exchange, and settle the context-global in-flight gauge BEFORE returning
/// the raw pipeline result.
///
/// SEDA DRAIN: a `seda:out` send is InOnly — the producer may return after
/// enqueue, before consumer-side delivery
/// (camel-component-seda/src/lib.rs:290-302). The settle runs AFTER the send
/// and BEFORE any sink assertion; it mirrors the register-before-check
/// pattern in camel-cli/src/commands/test/runner.rs:478-502. `idle()` returns
/// `&Notify` and `notify_waiters` stores no permit, so registration must
/// precede the count read; a completed `Notified` is never reused (fresh per
/// iteration).
async fn send_exch(
    ctx: &mut CamelContext,
    steps: Vec<BuilderStep>,
    exchange: Exchange,
) -> Result<Exchange, CamelError> {
    register_route(ctx, "direct:in", steps, "dynamic-send-route").await;
    ctx.start().await.expect("context start failed");
    let result = super::common::send_to_direct_result(ctx, "direct:in", exchange).await;

    // after the send completes, BEFORE any sink assertion:
    let gauge = ctx.in_flight_gauge(); // bind ONCE (Arc) — avoids E0716
    let deadline = tokio::time::Instant::now() + super::common::TEST_TIMEOUT;
    loop {
        if tokio::time::Instant::now() >= deadline {
            // deadline FIRST
            panic!("in-flight gauge did not drain within TEST_TIMEOUT");
        }
        let mut idle = std::pin::pin!(gauge.idle().notified()); // FRESH notification EVERY iteration
        idle.as_mut().enable(); // register BEFORE the count read
        if gauge.total() == 0 {
            break; // drained
        }
        tokio::select! {
            _ = &mut idle => {} // last release observed; loop re-checks
            _ = tokio::time::sleep_until(deadline) => {
                panic!("in-flight gauge did not drain within TEST_TIMEOUT");
            }
        }
    }

    result
}

fn exchange_with_target_uri(target_uri: &str) -> Exchange {
    let mut exchange = Exchange::new(Message::new("hello"));
    exchange
        .input
        .set_header("target-uri", Value::String(target_uri.to_string()));
    exchange
}

fn recipient_list_steps(stop_on_exception: bool) -> Vec<BuilderStep> {
    vec![BuilderStep::DeclarativeRecipientList {
        expression: header_uri_expr("unused"),
        delimiter: ",".to_string(),
        parallel: false,
        parallel_limit: None,
        stop_on_exception,
        aggregation: "original".to_string(),
    }]
}

fn routing_slip_steps(ignore_invalid_endpoints: bool) -> Vec<BuilderStep> {
    vec![BuilderStep::DeclarativeRoutingSlip {
        expression: header_uri_expr("unused"),
        uri_delimiter: ",".to_string(),
        cache_size: 8,
        ignore_invalid_endpoints,
        max_hops: 1000,
    }]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recipient_list_dynamic_skip_routes_to_mock_target() {
    let (mut ctx, mock) = boot_dynamic_context(skip_rule("seda:out", "mock:z")).await;
    register_route(
        &ctx,
        "seda:out",
        vec![BuilderStep::To("mock:out".into())],
        "seda-consumer-route",
    )
    .await;

    send_exch(
        &mut ctx,
        recipient_list_steps(false),
        exchange_with_target_uri("seda:out"),
    )
    .await
    .expect("recipient-list send should succeed");

    assert_mock_count(&mock, "z", 1).await;
    assert_mock_count(&mock, "out", 0).await;
    ctx.stop().await.expect("context stop failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn routing_slip_dynamic_skip_routes_to_mock_target() {
    let (mut ctx, mock) = boot_dynamic_context(skip_rule("seda:out", "mock:z")).await;
    register_route(
        &ctx,
        "seda:out",
        vec![BuilderStep::To("mock:out".into())],
        "seda-consumer-route",
    )
    .await;

    send_exch(
        &mut ctx,
        routing_slip_steps(false),
        exchange_with_target_uri("seda:out"),
    )
    .await
    .expect("routing-slip send should succeed");

    assert_mock_count(&mock, "z", 1).await;
    assert_mock_count(&mock, "out", 0).await;
    ctx.stop().await.expect("context stop failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dynamic_router_dynamic_skip_routes_to_mock_target() {
    let (mut ctx, mock) = boot_dynamic_context(skip_rule("seda:out", "mock:z")).await;
    register_route(
        &ctx,
        "seda:out",
        vec![BuilderStep::To("mock:out".into())],
        "seda-consumer-route",
    )
    .await;

    send_exch(
        &mut ctx,
        vec![BuilderStep::DeclarativeDynamicRouter {
            expression: header_uri_expr("unused"),
            uri_delimiter: ",".to_string(),
            cache_size: 8,
            ignore_invalid_endpoints: false,
            max_iterations: 3,
        }],
        exchange_with_target_uri("seda:out"),
    )
    .await
    .expect("dynamic-router send should succeed");

    assert_mock_count(&mock, "z", 1).await;
    assert_mock_count(&mock, "out", 0).await;
    ctx.stop().await.expect("context stop failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_matching_dynamic_uri_is_unaffected() {
    let (mut ctx, mock) = boot_dynamic_context(skip_rule("seda:out", "mock:z")).await;
    register_route(
        &ctx,
        "direct:real",
        vec![BuilderStep::To("mock:out".into())],
        "real-route",
    )
    .await;

    send_exch(
        &mut ctx,
        routing_slip_steps(false),
        exchange_with_target_uri("direct:real"),
    )
    .await
    .expect("non-matching dynamic send should succeed");

    assert_mock_count(&mock, "out", 1).await;
    assert_mock_count(&mock, "z", 0).await;
    ctx.stop().await.expect("context stop failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skip_substitution_is_single_lookup_without_recursion() {
    let rules = InterceptRules::new(vec![
        InterceptRule {
            uri: "seda:out".into(),
            action: InterceptAction::SkipTo {
                uri: "mock:a".into(),
            },
        },
        InterceptRule {
            uri: "mock:a".into(),
            action: InterceptAction::SkipTo {
                uri: "mock:b".into(),
            },
        },
    ])
    .expect("valid mock targets");
    let (mut ctx, mock) = boot_dynamic_context(rules).await;

    send_exch(
        &mut ctx,
        recipient_list_steps(false),
        exchange_with_target_uri("seda:out"),
    )
    .await
    .expect("single-lookup dynamic send should succeed");

    assert_mock_count(&mock, "a", 1).await;
    assert_mock_count(&mock, "b", 0).await;
    ctx.stop().await.expect("context stop failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unresolvable_dynamic_skip_target_fails_send_when_endpoints_required() {
    let mut ctx = boot_dynamic_context_without_mock(skip_rule("seda:out", "mock:z")).await;
    let notify = Arc::new(Notify::new());
    ctx.register_component(super::support::StubComponent::new(
        "rec",
        notify_producer(Arc::clone(&notify)),
    ));
    register_route(
        &ctx,
        "seda:out",
        vec![BuilderStep::To("rec:sink".into())],
        "seda-consumer-route",
    )
    .await;

    let result = send_exch(
        &mut ctx,
        recipient_list_steps(false),
        exchange_with_target_uri("seda:out"),
    )
    .await;

    match result {
        Err(CamelError::ProcessorError(text)) => assert!(
            text.starts_with("Invalid endpoint: seda:out"),
            "error must render the redacted request URI, got: {text}"
        ),
        other => panic!(
            "expected ProcessorError starting with 'Invalid endpoint: seda:out', got {other:?}"
        ),
    }
    assert_no_delivery(&notify).await;
    ctx.stop().await.expect("context stop failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unresolvable_dynamic_skip_target_skipped_when_step_tolerates_invalid() {
    let mut ctx = boot_dynamic_context_without_mock(skip_rule("seda:out", "mock:z")).await;
    let notify = Arc::new(Notify::new());
    ctx.register_component(super::support::StubComponent::new(
        "rec",
        notify_producer(Arc::clone(&notify)),
    ));
    register_route(
        &ctx,
        "seda:out",
        vec![BuilderStep::To("rec:sink".into())],
        "seda-consumer-route",
    )
    .await;

    send_exch(
        &mut ctx,
        vec![BuilderStep::DeclarativeDynamicRouter {
            expression: header_uri_expr("unused"),
            uri_delimiter: ",".to_string(),
            cache_size: 8,
            ignore_invalid_endpoints: true,
            max_iterations: 3,
        }],
        exchange_with_target_uri("seda:out"),
    )
    .await
    .expect("dynamic router with ignore_invalid_endpoints should succeed");

    assert_no_delivery(&notify).await;
    ctx.stop().await.expect("context stop failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enrich_is_not_an_intercepted_send_point() {
    let (mut ctx, mock) = boot_dynamic_context(skip_rule("direct:feed", "mock:z")).await;
    register_route(
        &ctx,
        "direct:feed",
        vec![BuilderStep::To("mock:feed".into())],
        "feed-route",
    )
    .await;

    send_exch(
        &mut ctx,
        vec![
            BuilderStep::Enrich {
                uri: "direct:feed".into(),
                strategy: None,
                timeout_ms: None,
            },
            BuilderStep::To("mock:out".into()),
        ],
        Exchange::new(Message::new("hello")),
    )
    .await
    .expect("enrich send should succeed");

    assert_mock_count(&mock, "feed", 1).await;
    assert_mock_count(&mock, "out", 1).await;
    assert_mock_count(&mock, "z", 0).await;
    ctx.stop().await.expect("context stop failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recipient_list_sole_dynamic_divert_fails_deterministically() {
    let (mut ctx, mock) = boot_dynamic_context(divert_rule("seda:out", "mock:tap")).await;
    let notify = Arc::new(Notify::new());
    ctx.register_component(super::support::StubComponent::new(
        "rec",
        notify_producer(Arc::clone(&notify)),
    ));
    register_route(
        &ctx,
        "seda:out",
        vec![BuilderStep::To("rec:sink".into())],
        "seda-consumer-route",
    )
    .await;

    let err = send_exch(
        &mut ctx,
        recipient_list_steps(false),
        exchange_with_target_uri("seda:out"),
    )
    .await
    .expect_err("sole dynamic divert recipient must fail the send");
    let msg = format!("{err}");
    assert!(
        msg.contains("DivertCopyTo"),
        "error must name DivertCopyTo, got: {msg}"
    );
    assert!(
        msg.contains("seda:out"),
        "error must name the intercepted URI, got: {msg}"
    );
    assert_mock_count(&mock, "tap", 0).await;
    assert_no_delivery(&notify).await;
    ctx.stop().await.expect("context stop failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recipient_list_mixed_dynamic_divert_tolerated_when_stop_on_exception_false() {
    let (mut ctx, mock) = boot_dynamic_context(divert_rule("seda:out", "mock:tap")).await;
    let notify = Arc::new(Notify::new());
    ctx.register_component(super::support::StubComponent::new(
        "rec",
        notify_producer(Arc::clone(&notify)),
    ));
    register_route(
        &ctx,
        "seda:out",
        vec![BuilderStep::To("rec:sink".into())],
        "seda-consumer-route",
    )
    .await;
    register_route(
        &ctx,
        "direct:ok",
        vec![BuilderStep::To("mock:ok".into())],
        "ok-route",
    )
    .await;

    send_exch(
        &mut ctx,
        recipient_list_steps(false),
        exchange_with_target_uri("seda:out,direct:ok"),
    )
    .await
    .expect("mixed recipient list with stop_on_exception=false should succeed");

    assert_mock_count(&mock, "ok", 1).await;
    assert_mock_count(&mock, "tap", 0).await;
    assert_no_delivery(&notify).await;
    ctx.stop().await.expect("context stop failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recipient_list_mixed_dynamic_divert_fails_fast_when_stop_on_exception_true() {
    let (mut ctx, mock) = boot_dynamic_context(divert_rule("seda:out", "mock:tap")).await;
    let notify = Arc::new(Notify::new());
    ctx.register_component(super::support::StubComponent::new(
        "rec",
        notify_producer(Arc::clone(&notify)),
    ));
    register_route(
        &ctx,
        "seda:out",
        vec![BuilderStep::To("rec:sink".into())],
        "seda-consumer-route",
    )
    .await;
    register_route(
        &ctx,
        "direct:ok",
        vec![BuilderStep::To("mock:ok".into())],
        "ok-route",
    )
    .await;

    let err = send_exch(
        &mut ctx,
        recipient_list_steps(true),
        exchange_with_target_uri("seda:out,direct:ok"),
    )
    .await
    .expect_err("stop_on_exception=true must fail fast on the divert recipient");
    let msg = format!("{err}");
    assert!(
        msg.contains("DivertCopyTo"),
        "error must name DivertCopyTo, got: {msg}"
    );
    assert_mock_count(&mock, "ok", 0).await;
    assert_mock_count(&mock, "tap", 0).await;
    assert_no_delivery(&notify).await;
    ctx.stop().await.expect("context stop failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dynamic_divert_error_renders_uri_only_through_fail_closed_redactor() {
    let (mut ctx, mock) =
        boot_dynamic_context(divert_rule("seda:out?password=s3cret", "mock:tap")).await;

    let err = send_exch(
        &mut ctx,
        routing_slip_steps(false),
        exchange_with_target_uri("seda:out?password=s3cret"),
    )
    .await
    .expect_err("dynamic divert send must fail");
    let msg = format!("{err}");
    assert!(
        msg.contains("seda:out?[redacted]"),
        "error must render the URI through the fail-closed redactor, got: {msg}"
    );
    assert!(
        !msg.contains("s3cret"),
        "error must not leak the query secret, got: {msg}"
    );
    assert_mock_count(&mock, "tap", 0).await;
    ctx.stop().await.expect("context stop failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn to_layered_under_dynamic_rule_scope_unchanged() {
    let (mut ctx, _mock) = boot_dynamic_context(divert_rule("seda:out", "mock:tap")).await;

    let err = ctx
        .add_route_definition(
            RouteDefinition::new(
                "direct:in",
                vec![BuilderStep::LayeredTo {
                    uri: "seda:out".into(),
                    factory: camel_api::LayerFactory::new(
                        tower::limit::ConcurrencyLimitLayer::new(1),
                    ),
                }],
            )
            .with_route_id("layered-to-under-divert"),
        )
        .await
        .expect_err("LayeredTo under DivertCopyTo must be rejected at compile time");
    match err {
        CamelError::RouteError(msg) => {
            assert!(
                msg.contains("to_layered"),
                "error must name the layered step: {msg}"
            );
            assert!(
                msg.contains("DivertCopyTo"),
                "error must name the unsupported interception: {msg}"
            );
        }
        other => panic!("expected CamelError::RouteError, got {other:?}"),
    }

    ctx.stop().await.expect("context stop failed");
}
