//! Load-time rejection of a `to:` step inside an `on_exceptions` clause
//! (mission 740, bd rc-bh0ct).
//!
//! `BuilderStep::To` is an endpoint-URI routing hop: it cannot be composed
//! into the inline exception pipeline. The clause-steps block must reject it
//! with a route error pointing at `handled_by`, without letting the generic
//! "no executable steps remain" path or the unsupported-step filter swallow it.
//!
//! Every fixture goes through the production entry point
//! `compile_declarative_route`, the lowering call both loaders use.

use camel_api::{CamelError, ConfigValidationError};
use camel_dsl::{compile_declarative_route, parse_json_to_declarative, parse_yaml_to_declarative};

/// Author one YAML route, compile it through the production entry, and return
/// the route-error message. Any other outcome panics.
fn yaml_route_error(yaml: &str) -> String {
    let routes = parse_yaml_to_declarative(yaml).expect("fixture YAML must author-parse");
    assert_eq!(routes.len(), 1, "fixture must author exactly one route");
    let route = routes.into_iter().next().expect("one route");

    match compile_declarative_route(route) {
        Ok(_) => panic!("expected a route error at load, got Ok"),
        Err(CamelError::RouteError(message)) => message,
        Err(other) => panic!("expected CamelError::RouteError, got {other:?}"),
    }
}

/// Author one JSON route, compile it through the production entry, and return
/// the route-error message. Any other outcome panics.
fn json_route_error(json: &str) -> String {
    let routes = parse_json_to_declarative(json).expect("fixture JSON must author-parse");
    assert_eq!(routes.len(), 1, "fixture must author exactly one route");
    let route = routes.into_iter().next().expect("one route");

    match compile_declarative_route(route) {
        Ok(_) => panic!("expected a route error at load, got Ok"),
        Err(CamelError::RouteError(message)) => message,
        Err(other) => panic!("expected CamelError::RouteError, got {other:?}"),
    }
}

/// Author one YAML route, compile it through the production entry, and assert
/// it loads cleanly.
fn expect_ok(yaml: &str) {
    let routes = parse_yaml_to_declarative(yaml).expect("fixture YAML must author-parse");
    assert_eq!(routes.len(), 1, "fixture must author exactly one route");
    let route = routes.into_iter().next().expect("one route");

    if let Err(error) = compile_declarative_route(route) {
        panic!("expected load to succeed, got {error:?}");
    }
}

#[test]
fn yaml_clause_to_step_handled_true_rejected() {
    let yaml = r#"
routes:
  - id: on-exceptions-to
    from: direct:start
    error_handler:
      on_exceptions:
        - kind: "*"
          handled: true
          steps:
            - to: "direct:cleanup"
"#;

    let message = yaml_route_error(yaml);
    assert!(
        message.contains("error_handler.on_exceptions"),
        "the rejection must name the clause: {message}"
    );
    assert!(
        message.contains("`to:`"),
        "the rejection must name the offending step: {message}"
    );
    assert!(
        message.contains("handled_by"),
        "the rejection must point at handled_by: {message}"
    );
    assert!(
        !message.contains("no executable steps remain"),
        "the typed to: rejection must win over the generic filter error: {message}"
    );
}

#[test]
fn json_clause_to_step_rejected() {
    let json = r#"{"routes":[{"id":"on-exceptions-to","from":"direct:start","error_handler":{"on_exceptions":[{"kind":"*","handled":true,"steps":[{"to":"direct:cleanup"}]}]}}]}"#;

    let message = json_route_error(json);
    assert!(
        message.contains("error_handler.on_exceptions"),
        "the rejection must name the clause: {message}"
    );
    assert!(
        message.contains("`to:`"),
        "the rejection must name the offending step: {message}"
    );
    assert!(
        message.contains("handled_by"),
        "the rejection must point at handled_by: {message}"
    );
}

#[test]
fn nested_to_inside_filter_rejected() {
    let yaml = r#"
routes:
  - id: on-exceptions-to
    from: direct:start
    error_handler:
      on_exceptions:
        - kind: "*"
          handled: true
          steps:
            - filter:
                simple: "${body} != null"
                steps:
                  - to: "direct:cleanup"
"#;

    let message = yaml_route_error(yaml);
    assert!(
        message.contains("error_handler.on_exceptions"),
        "the rejection must name the clause: {message}"
    );
    assert!(
        message.contains("`to:`"),
        "the rejection must name the offending step: {message}"
    );
    assert!(
        message.contains("handled_by"),
        "the rejection must point at handled_by: {message}"
    );
}

#[test]
fn transacted_block_containing_to_keeps_transacted_error() {
    let yaml = r#"
routes:
  - id: on-exceptions-to
    from: direct:start
    error_handler:
      on_exceptions:
        - message_contains: "boom"
          steps:
            - transacted:
                datasource: pg
                steps:
                  - to: "sql:select 1?datasource=pg"
"#;

    let message = yaml_route_error(yaml);
    assert!(
        message.contains("transacted block"),
        "the transacted rejection must fire before the to: scan: {message}"
    );
    assert!(
        message.contains("error_handler.on_exceptions"),
        "the rejection must name the clause: {message}"
    );
    assert!(
        message.contains("handled_by"),
        "the rejection must point at handled_by: {message}"
    );
}

#[test]
fn steps_handled_by_conflict_keeps_precedence() {
    let yaml = r#"
routes:
  - id: on-exceptions-to
    from: direct:start
    error_handler:
      on_exceptions:
        - kind: "*"
          handled: true
          handled_by: "direct:shaper"
          steps:
            - to: "direct:cleanup"
"#;

    let routes = parse_yaml_to_declarative(yaml).expect("fixture YAML must author-parse");
    assert_eq!(routes.len(), 1, "fixture must author exactly one route");
    let route = routes.into_iter().next().expect("one route");

    match compile_declarative_route(route) {
        Ok(_) => panic!("expected a typed config-validation error at load, got Ok"),
        Err(CamelError::ConfigValidation(
            ConfigValidationError::OnExceptionStepsHandledByConflict,
        )) => {}
        Err(other) => {
            panic!("expected ConfigValidation(OnExceptionStepsHandledByConflict), got {other:?}")
        }
    }
}

#[test]
fn mixed_executable_unsupported_to_steps_handled_unset_rejected() {
    let yaml = r#"
routes:
  - id: on-exceptions-to
    from: direct:start
    error_handler:
      on_exceptions:
        - kind: "*"
          steps:
            - log:
                message:
                  value: "checkpoint"
            - set_body:
                value: "x"
            - to: "direct:cleanup"
"#;

    let message = yaml_route_error(yaml);
    assert!(
        message.contains("error_handler.on_exceptions"),
        "the rejection must name the clause: {message}"
    );
    assert!(
        message.contains("`to:`"),
        "the rejection must name the offending step: {message}"
    );
    assert!(
        message.contains("handled_by"),
        "the rejection must point at handled_by: {message}"
    );
}

#[test]
fn unsupported_plus_executable_without_to_loads() {
    let yaml = r#"
routes:
  - id: on-exceptions-to
    from: direct:start
    error_handler:
      on_exceptions:
        - kind: "*"
          handled: true
          steps:
            - log:
                message:
                  value: "checkpoint"
            - set_body:
                value: "x"
"#;

    expect_ok(yaml);
}

#[test]
fn unsupported_only_handled_true_generic_error() {
    let yaml = r#"
routes:
  - id: on-exceptions-to
    from: direct:start
    error_handler:
      on_exceptions:
        - kind: "*"
          handled: true
          steps:
            - set_body:
                value: "x"
"#;

    let message = yaml_route_error(yaml);
    assert!(
        message.contains("no executable steps remain"),
        "the generic filter error must fire: {message}"
    );
    assert!(
        !message.contains("`to:`"),
        "the rejection must not mention to: — there is none: {message}"
    );
}

#[test]
fn all_executable_clause_loads() {
    let yaml = r#"
routes:
  - id: on-exceptions-to
    from: direct:start
    error_handler:
      on_exceptions:
        - kind: "*"
          handled: true
          steps:
            - log:
                message:
                  value: "checkpoint"
"#;

    expect_ok(yaml);
}
