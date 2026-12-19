//! `on_exceptions` clause `status_range` matching through the engine
//! (`on-exceptions-http-status-predicate` task 1.3).
//!
//! A `status_range` clause is one conjunctive matcher beside `kind`,
//! `message_contains`, and `code`: it fires only when the primary error is a
//! `CamelError::HttpOperationFailed` whose `status_code` lies inside the
//! inclusive range (or equals the single status). The matcher reads the
//! primary error, so a `WithCleanup` carry stays transparent; non-HTTP errors
//! and out-of-range statuses never satisfy it and propagate unmatched.

use std::sync::Arc;

use bytes::Bytes;
use camel_api::{
    Body, BoxProcessor, BoxProcessorExt, CamelError, Exchange, OpaqueProcessor, TransactionError,
    TransactionOutcome,
};
use camel_component_api::NoOpComponentContext;
use camel_component_direct::DirectComponent;
use camel_component_mock::MockComponent;
use camel_core::CamelContext;
use camel_core::route::{BuilderStep, RouteDefinition};
use camel_dsl::{parse_json, parse_yaml};
use tower::ServiceExt;

/// Builds a `direct:start` route with the given `on_exceptions` clauses
/// (already indented at the clause slot) and the given `steps` body
/// (already indented at the step-item slot).
fn yaml_route(clauses: &str, steps: &str) -> String {
    format!(
        "routes:\n  - id: on-exception-status-range\n    from: direct:start\n    error_handler:\n      on_exceptions:\n{clauses}    steps:\n{steps}"
    )
}

/// Auxiliary route whose single processor always fails with `err`.
fn failing_route(from: &str, err: CamelError) -> RouteDefinition {
    RouteDefinition::new(
        from,
        vec![BuilderStep::Processor(OpaqueProcessor(
            BoxProcessor::from_fn(move |_ex: Exchange| {
                let err = err.clone();
                Box::pin(async move { Err(err) })
            }),
        ))],
    )
    .with_route_id(format!("fail-{}", from.replace(':', "-")))
}

/// `failing_route` raising an `HttpOperationFailed` with the given status.
fn http_fail_route(from: &str, status_code: u16) -> RouteDefinition {
    failing_route(
        from,
        CamelError::HttpOperationFailed {
            method: "GET".into(),
            url: "http://svc".into(),
            status_code,
            status_text: "err".into(),
            response_body: None,
        },
    )
}

/// Auxiliary route that marks continuation by setting the body to `resumed`.
fn marker_route(from: &str) -> RouteDefinition {
    RouteDefinition::new(
        from,
        vec![BuilderStep::Processor(OpaqueProcessor(
            BoxProcessor::from_fn(move |mut ex: Exchange| {
                Box::pin(async move {
                    ex.input.body = Body::Bytes(Bytes::from_static(b"resumed"));
                    Ok(ex)
                })
            }),
        ))],
    )
    .with_route_id(format!("marker-{}", from.replace(':', "-")))
}

async fn run(
    definitions: Vec<RouteDefinition>,
    exchange: Exchange,
) -> Result<Exchange, CamelError> {
    let mut ctx = CamelContext::builder()
        .build()
        .await
        .expect("test context builds");
    ctx.register_component(DirectComponent::new());
    ctx.register_component(MockComponent::new());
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
    producer.oneshot(exchange).await
}

fn assert_absorbed(exchange: &Exchange) {
    assert!(
        exchange.error.is_none(),
        "a matching handled clause must absorb the error, got {:?}",
        exchange.error
    );
}

fn assert_resumed(exchange: &Exchange) {
    assert_eq!(
        exchange.input.body,
        Body::Bytes(Bytes::from_static(b"resumed")),
        "a continued clause must resume the pipeline into the marker step"
    );
}

fn assert_not_resumed(exchange: &Exchange) {
    assert_ne!(
        exchange.input.body,
        Body::Bytes(Bytes::from_static(b"resumed")),
        "the marker step must not run when a handled clause absorbs the error"
    );
}

/// Main route with a failing hop into `direct:fail` followed by the
/// `direct:marker` continuation probe, plus its auxiliary routes.
fn main_route_with_body(clauses: &str) -> Vec<RouteDefinition> {
    let yaml = yaml_route(
        clauses,
        "      - to: direct:fail\n      - to: direct:marker\n",
    );
    parse_yaml(&yaml).expect("status_range route must load")
}

fn assert_http_status(err: &CamelError, expected: u16) {
    match err {
        CamelError::HttpOperationFailed { status_code, .. } => {
            assert_eq!(
                *status_code, expected,
                "unmatched error must keep its original HTTP status"
            );
        }
        other => panic!("expected unmatched HttpOperationFailed({expected}), got {other:?}"),
    }
}

#[test]
fn yaml_loads_status_range_field() {
    let yaml = yaml_route(
        "        - status_range: \"400-499\"\n          handled: true\n",
        "      - to: direct:marker\n",
    );
    let definitions = parse_yaml(&yaml).expect("status_range clause must load");
    assert!(
        !definitions.is_empty(),
        "a route with a status_range clause must lower to at least one definition"
    );
}

#[tokio::test]
async fn range_clause_continues_on_4xx_and_absorbs_503_in_second_clause() {
    let clauses = "        - status_range: \"400-499\"\n          continued: true\n        - status_range: \"500-599\"\n          handled: true\n";

    let mut definitions = main_route_with_body(clauses);
    definitions.push(http_fail_route("direct:fail", 404));
    definitions.push(marker_route("direct:marker"));
    let exchange = run(definitions, Exchange::default())
        .await
        .expect("continued clause resumes the pipeline on 404");
    assert_absorbed(&exchange);
    assert_resumed(&exchange);

    let mut definitions = main_route_with_body(clauses);
    definitions.push(http_fail_route("direct:fail", 503));
    definitions.push(marker_route("direct:marker"));
    let exchange = run(definitions, Exchange::default())
        .await
        .expect("second handled clause absorbs 503");
    assert_absorbed(&exchange);
    assert_not_resumed(&exchange);
}

#[tokio::test]
async fn range_endpoints_are_inclusive() {
    let clauses = "        - status_range: \"400-499\"\n          handled: true\n";
    let yaml = yaml_route(clauses, "      - to: direct:fail\n");

    for status in [400u16, 499] {
        let mut definitions = parse_yaml(&yaml).expect("status_range clause must load");
        definitions.push(http_fail_route("direct:fail", status));
        let exchange = run(definitions, Exchange::default())
            .await
            .unwrap_or_else(|e| panic!("status {status} is inside 400-499, got error: {e:?}"));
        assert_absorbed(&exchange);
    }

    let mut definitions = parse_yaml(&yaml).expect("status_range clause must load");
    definitions.push(http_fail_route("direct:fail", 500));
    let err = run(definitions, Exchange::default())
        .await
        .expect_err("500 is outside the inclusive 400-499 range");
    assert_http_status(&err, 500);
}

#[tokio::test]
async fn wrapped_404_matches_through_primary() {
    let clauses = "        - status_range: \"400-499\"\n          handled: true\n";
    let yaml = yaml_route(clauses, "      - to: direct:fail\n");
    let mut definitions = parse_yaml(&yaml).expect("status_range clause must load");
    definitions.push(failing_route(
        "direct:fail",
        CamelError::WithCleanup {
            primary: Box::new(CamelError::HttpOperationFailed {
                method: "GET".into(),
                url: "http://svc".into(),
                status_code: 404,
                status_text: "err".into(),
                response_body: None,
            }),
            cleanup: TransactionError::RollbackUncertain {
                datasource: "pg".into(),
            },
            outcome: TransactionOutcome::Committed,
        },
    ));

    let exchange = run(definitions, Exchange::default())
        .await
        .expect("wrapped 404 must match through the primary error");
    assert_absorbed(&exchange);
}

#[tokio::test]
async fn non_http_errors_propagate_unmatched() {
    let clauses = "        - status_range: \"400-499\"\n          handled: true\n";
    let yaml = yaml_route(clauses, "      - to: direct:fail\n");

    let mut definitions = parse_yaml(&yaml).expect("status_range clause must load");
    definitions.push(failing_route(
        "direct:fail",
        CamelError::Business {
            code: "X".into(),
            kind: "test".into(),
            message: "m".into(),
            data: None,
        },
    ));
    let err = run(definitions, Exchange::default())
        .await
        .expect_err("status_range clause must not match a Business error");
    match err {
        CamelError::Business { code, .. } => {
            assert_eq!(code, "X", "unmatched error must keep the business code");
        }
        other => panic!("expected unmatched Business code X, got {other:?}"),
    }

    let mut definitions = parse_yaml(&yaml).expect("status_range clause must load");
    definitions.push(failing_route(
        "direct:fail",
        CamelError::ProcessorError("boom".into()),
    ));
    let err = run(definitions, Exchange::default())
        .await
        .expect_err("status_range clause must not match a ProcessorError");
    match err {
        CamelError::ProcessorError(message) => {
            assert_eq!(
                message, "boom",
                "unmatched error must keep the processor message"
            );
        }
        other => panic!("expected unmatched ProcessorError(\"boom\"), got {other:?}"),
    }
}

#[tokio::test]
async fn status_range_ands_with_kind_and_message_contains() {
    let clauses = "        - kind: HttpOperationFailed\n          message_contains: \"err\"\n          status_range: \"500-599\"\n          handled: true\n";
    let yaml = yaml_route(clauses, "      - to: direct:fail\n");

    let mut definitions = parse_yaml(&yaml).expect("conjunctive clause must load");
    definitions.push(http_fail_route("direct:fail", 502));
    let exchange = run(definitions, Exchange::default())
        .await
        .expect("502 with status_text `err` matches all conjuncts");
    assert_absorbed(&exchange);

    let no_match_clauses = "        - kind: HttpOperationFailed\n          message_contains: \"nope\"\n          status_range: \"500-599\"\n          handled: true\n";
    let no_match_yaml = yaml_route(no_match_clauses, "      - to: direct:fail\n");
    let mut definitions = parse_yaml(&no_match_yaml).expect("conjunctive clause must load");
    definitions.push(http_fail_route("direct:fail", 502));
    let err = run(definitions, Exchange::default())
        .await
        .expect_err("message_contains `nope` must fail the conjunct");
    assert_http_status(&err, 502);

    let mut definitions = parse_yaml(&yaml).expect("conjunctive clause must load");
    definitions.push(http_fail_route("direct:fail", 404));
    let err = run(definitions, Exchange::default())
        .await
        .expect_err("404 fails the 500-599 status conjunct");
    assert_http_status(&err, 404);
}

#[tokio::test]
async fn code_plus_status_range_clause_never_matches_http_route_level() {
    let clauses = "        - code: ORDER_NOT_FOUND\n          status_range: \"400-499\"\n          handled: true\n";
    let yaml = yaml_route(clauses, "      - to: direct:fail\n");
    let mut definitions = parse_yaml(&yaml).expect("code+status_range clause must load");
    definitions.push(http_fail_route("direct:fail", 404));

    let err = run(definitions, Exchange::default())
        .await
        .expect_err("HttpOperationFailed fails the Business code conjunct");
    assert_http_status(&err, 404);
}

#[tokio::test]
async fn wildcard_still_catches_io_after_ranged_clause() {
    let clauses = "        - status_range: \"400-499\"\n          continued: true\n        - kind: \"*\"\n          handled: true\n";

    let mut definitions = main_route_with_body(clauses);
    definitions.push(http_fail_route("direct:fail", 404));
    definitions.push(marker_route("direct:marker"));
    let exchange = run(definitions, Exchange::default())
        .await
        .expect("ranged clause resumes the pipeline on 404");
    assert_absorbed(&exchange);
    assert_resumed(&exchange);

    let mut definitions = main_route_with_body(clauses);
    definitions.push(failing_route("direct:fail", CamelError::Io("disk".into())));
    definitions.push(marker_route("direct:marker"));
    let exchange = run(definitions, Exchange::default())
        .await
        .expect("wildcard clause absorbs Io after the ranged clause misses");
    assert_absorbed(&exchange);
    assert_not_resumed(&exchange);
}

#[tokio::test]
async fn single_status_503_clause() {
    let clauses = "        - status_range: \"503\"\n          handled: true\n";
    let yaml = yaml_route(clauses, "      - to: direct:fail\n");

    let mut definitions = parse_yaml(&yaml).expect("single-status clause must load");
    definitions.push(http_fail_route("direct:fail", 503));
    let exchange = run(definitions, Exchange::default())
        .await
        .expect("single status `503` absorbs 503");
    assert_absorbed(&exchange);

    let mut definitions = parse_yaml(&yaml).expect("single-status clause must load");
    definitions.push(http_fail_route("direct:fail", 500));
    let err = run(definitions, Exchange::default())
        .await
        .expect_err("single status `503` must not match 500");
    assert_http_status(&err, 500);
}

const INVALID_STATUS_RANGES: [&str; 8] = [
    "",
    "4xx",
    "+400",
    "400-",
    "400-499-500",
    "499-400",
    "600-699",
    "99999",
];

#[test]
fn invalid_status_range_rejected_at_load_yaml() {
    for raw in INVALID_STATUS_RANGES {
        let clauses = format!("        - status_range: {raw:?}\n          handled: true\n");
        let yaml = yaml_route(&clauses, "      - to: direct:marker\n");
        let err = match parse_yaml(&yaml) {
            Ok(_) => panic!("raw {raw:?}: invalid status_range must be rejected at YAML load"),
            Err(err) => err,
        };
        match err {
            CamelError::RouteError(msg) => {
                assert!(
                    msg.contains("YAML DSL error:"),
                    "raw {raw:?}: expected YAML DSL prefix in {msg:?}"
                );
                assert!(
                    msg.contains("status_range"),
                    "raw {raw:?}: rejection must name the status_range field, got {msg:?}"
                );
                let quoted = format!("{raw:?}");
                assert!(
                    msg.contains(&quoted),
                    "raw {raw:?}: rejection must quote the rejected value {quoted}, got {msg:?}"
                );
            }
            other => panic!("raw {raw:?}: expected RouteError, got {other:?}"),
        }
    }
}

#[test]
fn invalid_status_range_rejected_at_load_json() {
    for raw in INVALID_STATUS_RANGES {
        let json = format!(
            "{{\"routes\":[{{\"id\":\"r\",\"from\":\"direct:start\",\"error_handler\":{{\"on_exceptions\":[{{\"status_range\":\"{raw}\",\"handled\":true}}]}}}}]}}"
        );
        let err = match parse_json(&json) {
            Ok(_) => panic!("raw {raw:?}: invalid status_range must be rejected at JSON load"),
            Err(err) => err,
        };
        match err {
            CamelError::RouteError(msg) => {
                assert!(
                    msg.contains("JSON DSL error:"),
                    "raw {raw:?}: expected JSON DSL prefix in {msg:?}"
                );
                assert!(
                    !msg.contains("YAML DSL error:"),
                    "raw {raw:?}: JSON errors must not carry the YAML prefix, got {msg:?}"
                );
                assert!(
                    msg.contains("status_range"),
                    "raw {raw:?}: rejection must name the status_range field, got {msg:?}"
                );
                let quoted = format!("{raw:?}");
                assert!(
                    msg.contains(&quoted),
                    "raw {raw:?}: rejection must quote the rejected value {quoted}, got {msg:?}"
                );
            }
            other => panic!("raw {raw:?}: expected RouteError, got {other:?}"),
        }
    }
}
