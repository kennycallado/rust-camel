//! `error_handler.retry` inheritance across `on_exceptions` clauses.
//!
//! The route-level `retry` block is the default redelivery policy: a clause
//! without its own `retry` inherits it, a clause with `retry` overrides it,
//! and an error that matches no clause gets it through the catch-all appended
//! last. An `error_handler` with no route-level retry keeps running the step
//! once and stays header-free.
//!
//! Every case uses a counting failing route whose single processor always
//! returns `CamelError::ProcessorError("boom")`, so the counter equals
//! `1 + redeliveries`. Retry backoff is 1 ms with multiplier 1.0, so the
//! suite never waits on the serde defaults (100 ms / 2.0 / 10 000 ms).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use camel_api::error_handler::{HEADER_REDELIVERED, HEADER_REDELIVERY_MAX_COUNTER};
use camel_api::{BoxProcessor, BoxProcessorExt, CamelError, Exchange, OpaqueProcessor};
use camel_component_api::NoOpComponentContext;
use camel_component_direct::DirectComponent;
use camel_component_mock::MockComponent;
use camel_core::CamelContext;
use camel_core::route::{BuilderStep, RouteDefinition};
use camel_dsl::parse_yaml;
use serde_json::Value;
use tower::ServiceExt;

/// Builds a `direct:start` route with the given `error_handler` body
/// (already indented at the error-handler slot) and the given `steps` body
/// (already indented at the step-item slot).
fn yaml_route(error_handler: &str, steps: &str) -> String {
    format!(
        "routes:\n  - id: on-exceptions-retry-inherit\n    from: direct:start\n    error_handler:\n{error_handler}    steps:\n{steps}"
    )
}

/// Auxiliary `direct:fail` route whose single processor counts every
/// invocation and always fails with `ProcessorError("boom")`.
fn counting_failing_route(from: &str, counter: Arc<AtomicUsize>) -> RouteDefinition {
    RouteDefinition::new(
        from,
        vec![BuilderStep::Processor(OpaqueProcessor(
            BoxProcessor::from_fn(move |_ex: Exchange| {
                let counter = Arc::clone(&counter);
                Box::pin(async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    Err(CamelError::ProcessorError("boom".into()))
                })
            }),
        ))],
    )
    .with_route_id(format!("fail-{}", from.replace(':', "-")))
}

/// Route-level redelivery policy: 4 attempts with 1 ms backoff.
fn retry_4() -> &'static str {
    "      retry:\n        max_attempts: 4\n        initial_delay_ms: 1\n        multiplier: 1.0\n        max_delay_ms: 1\n"
}

/// Clause-level redelivery policy: 2 attempts with 1 ms backoff.
fn retry_2() -> &'static str {
    "          retry:\n            max_attempts: 2\n            initial_delay_ms: 1\n            multiplier: 1.0\n            max_delay_ms: 1\n"
}

/// Absorbing clause for the failing processor's error, no clause retry.
const CLAUSE_BOOM: &str =
    "      on_exceptions:\n        - message_contains: \"boom\"\n          handled: true\n";

/// Absorbing clause that never matches `ProcessorError("boom")`.
const CLAUSE_NEVER_MATCHES: &str = "      on_exceptions:\n        - message_contains: \"never-matches\"\n          handled: true\n";

async fn run(
    definitions: Vec<RouteDefinition>,
    mock: MockComponent,
) -> Result<Exchange, CamelError> {
    let mut ctx = CamelContext::builder()
        .build()
        .await
        .expect("test context builds");
    ctx.register_component(DirectComponent::new());
    ctx.register_component(mock);
    for definition in definitions {
        ctx.add_route_definition(definition)
            .await
            .expect("route definition adds");
    }
    ctx.start().await.expect("context starts");

    let producer_ctx = ctx.producer_context();
    let component = ctx
        .registry()
        .get("direct")
        .expect("direct component is registered");
    let endpoint = component
        .create_endpoint("direct:start", &ctx)
        .expect("direct endpoint resolves");
    let producer = endpoint
        .create_producer(Arc::new(NoOpComponentContext), &producer_ctx)
        .expect("direct producer builds");
    producer.oneshot(Exchange::default()).await
}

/// Parses the YAML route and appends the counting failing route it targets.
fn definitions_with_failing_route(yaml: &str, counter: &Arc<AtomicUsize>) -> Vec<RouteDefinition> {
    let mut definitions = parse_yaml(yaml).expect("route must load");
    definitions.push(counting_failing_route("direct:fail", Arc::clone(counter)));
    definitions
}

#[tokio::test(flavor = "multi_thread")]
async fn inherited_by_clause_without_retry() {
    let counter = Arc::new(AtomicUsize::new(0));
    let error_handler = format!("{}{CLAUSE_BOOM}", retry_4());
    let yaml = yaml_route(&error_handler, "      - to: \"direct:fail\"\n");
    let definitions = definitions_with_failing_route(&yaml, &counter);

    let mock = MockComponent::new();
    let ex = run(definitions, mock.clone())
        .await
        .expect("the absorbing clause completes the pipeline");
    assert_eq!(
        counter.load(Ordering::SeqCst),
        5,
        "the clause without retry must inherit the route-level 4 attempts"
    );
    assert_eq!(
        ex.input.header(HEADER_REDELIVERY_MAX_COUNTER),
        Some(&Value::Number(serde_json::Number::from(4))),
        "CamelRedeliveryMaxCounter must mirror the inherited max_attempts"
    );
    assert_eq!(
        ex.input.header(HEADER_REDELIVERED),
        Some(&Value::Bool(true)),
        "the exhausted redelivery must be marked CamelRedelivered"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn clause_retry_overrides_route_retry() {
    let counter = Arc::new(AtomicUsize::new(0));
    let error_handler = format!(
        "{}      on_exceptions:\n        - message_contains: \"boom\"\n          handled: true\n{}",
        retry_4(),
        retry_2(),
    );
    let yaml = yaml_route(&error_handler, "      - to: \"direct:fail\"\n");
    let definitions = definitions_with_failing_route(&yaml, &counter);

    let mock = MockComponent::new();
    let ex = run(definitions, mock.clone())
        .await
        .expect("the absorbing clause completes the pipeline");
    assert_eq!(
        counter.load(Ordering::SeqCst),
        3,
        "the clause-level 2 attempts must override the route-level 4"
    );
    assert_eq!(
        ex.input.header(HEADER_REDELIVERY_MAX_COUNTER),
        Some(&Value::Number(serde_json::Number::from(2))),
        "CamelRedeliveryMaxCounter must mirror the clause max_attempts"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn unmatched_error_gets_route_policy() {
    let counter = Arc::new(AtomicUsize::new(0));
    let error_handler = format!(
        "      dead_letter_channel: \"mock:dlc\"\n{}{CLAUSE_NEVER_MATCHES}",
        retry_4()
    );
    let yaml = yaml_route(&error_handler, "      - to: \"direct:fail\"\n");
    let definitions = definitions_with_failing_route(&yaml, &counter);

    let mock = MockComponent::new();
    let result = run(definitions, mock.clone()).await;
    assert_eq!(
        counter.load(Ordering::SeqCst),
        5,
        "the unmatched error must get the route-level 4 attempts through the catch-all"
    );
    let err = result.expect_err("the never-matching clause must not absorb the error");
    assert!(
        err.to_string().contains("boom"),
        "the original step error must propagate, got {err:?}"
    );

    let dlc = mock.get_endpoint("dlc").expect("mock:dlc endpoint exists");
    let received = dlc.get_received_exchanges().await;
    assert_eq!(
        received.len(),
        1,
        "the exhausted exchange must reach the DLC exactly once"
    );
    assert_eq!(
        received[0].input.header(HEADER_REDELIVERY_MAX_COUNTER),
        Some(&Value::Number(serde_json::Number::from(4))),
        "the DLC exchange must carry the route-level max_attempts"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn no_retry_anywhere_runs_once() {
    let counter = Arc::new(AtomicUsize::new(0));
    let yaml = yaml_route(CLAUSE_BOOM, "      - to: \"direct:fail\"\n");
    let definitions = definitions_with_failing_route(&yaml, &counter);

    let mock = MockComponent::new();
    let ex = run(definitions, mock.clone())
        .await
        .expect("the absorbing clause completes the pipeline");
    assert_eq!(
        counter.load(Ordering::SeqCst),
        1,
        "with no retry block the step must run once"
    );
    assert_eq!(
        ex.input.header(HEADER_REDELIVERED),
        None,
        "no redelivery happened, so CamelRedelivered must be absent"
    );
    assert_eq!(
        ex.input.header(HEADER_REDELIVERY_MAX_COUNTER),
        None,
        "no retry policy applies, so CamelRedeliveryMaxCounter must be absent"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn route_retry_only_no_clauses() {
    let counter = Arc::new(AtomicUsize::new(0));
    let error_handler = format!("      dead_letter_channel: \"mock:dlc\"\n{}", retry_4());
    let yaml = yaml_route(&error_handler, "      - to: \"direct:fail\"\n");
    let definitions = definitions_with_failing_route(&yaml, &counter);

    let mock = MockComponent::new();
    let result = run(definitions, mock.clone()).await;
    assert_eq!(
        counter.load(Ordering::SeqCst),
        5,
        "the route-level 4 attempts must run before the DLC delivery"
    );
    let err = result.expect_err("the exhausted error must propagate");
    assert!(
        err.to_string().contains("boom"),
        "the original step error must propagate, got {err:?}"
    );

    let dlc = mock.get_endpoint("dlc").expect("mock:dlc endpoint exists");
    let received = dlc.get_received_exchanges().await;
    assert_eq!(
        received.len(),
        1,
        "the exhausted exchange must reach the DLC exactly once"
    );
    assert_eq!(
        received[0].input.header(HEADER_REDELIVERY_MAX_COUNTER),
        Some(&Value::Number(serde_json::Number::from(4))),
        "the DLC exchange must carry the route-level max_attempts"
    );
}
