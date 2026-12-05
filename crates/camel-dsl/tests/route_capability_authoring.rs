//! Declared execution requirements must survive every authoring entry point.
//!
//! The same route, written as YAML, JSON, a canonical spec and with the Rust
//! builder, yields the same capability verdict on a restricted host: built-in
//! lowerings are classified where they are built, and the only violation left
//! is the one the host genuinely cannot satisfy. Nothing built-in may fall
//! back to "unclassified".

use camel_api::capability::Requirements;
use camel_builder::{RouteBuilder, StepAccumulator};
use camel_core::RouteDefinition;
use camel_core::route_capability::{
    Capability, CapabilityError, ExecutionProfile, Requirement, validate_route_capabilities,
};
use camel_dsl::compile::compile_canonical_route;
use camel_dsl::{parse_json, parse_yaml, parse_yaml_to_canonical};

/// Provides no capability: any capability a step needs is a violation, and any
/// unclassified step is one too. Only the endpoints these routes use are
/// allowed (a restricted profile allows none by default).
fn nothing() -> ExecutionProfile {
    ExecutionProfile::restricted("nothing")
        .with_consumer_schemes(["direct"])
        .with_component_schemes(["direct", "log"])
}

fn verdict(def: &RouteDefinition) -> Result<(), CapabilityError> {
    validate_route_capabilities(def, &nothing())
}

fn shape(err: &CapabilityError) -> Vec<(String, Requirement)> {
    err.violations
        .iter()
        .map(|v| (v.location.clone(), v.requirement.clone()))
        .collect()
}

const YAML: &str = r#"
routes:
  - id: authored
    from: direct:in
    steps:
      - log: "hello"
      - delay:
          delay_ms: 10
      - to: "log:out"
"#;

const JSON: &str = r#"{
  "routes": [{
    "id": "authored",
    "from": "direct:in",
    "steps": [
      {"log": "hello"},
      {"delay": {"delay_ms": 10}},
      {"to": "log:out"}
    ]
  }]
}"#;

fn builder_route() -> RouteDefinition {
    RouteBuilder::from("direct:in")
        .route_id("authored")
        .log("hello", camel_processor::LogLevel::Info)
        .delay(std::time::Duration::from_millis(10))
        .to("log:out")
        .build()
        .expect("builder route")
}

fn canonical_route() -> RouteDefinition {
    let (spec, _) = parse_yaml_to_canonical(YAML, false)
        .expect("canonical spec")
        .into_iter()
        .next()
        .expect("one route");
    compile_canonical_route(spec, 1024).expect("canonical compiles")
}

#[test]
fn the_same_route_gets_the_same_verdict_from_every_entry_point() {
    let yaml = parse_yaml(YAML).expect("yaml").remove(0);
    let json = parse_json(JSON).expect("json").remove(0);
    let expected = vec![(
        "steps[1].delay".to_string(),
        Requirement::Capability(Capability::AsyncSleep),
    )];
    for (name, def) in [
        ("yaml", yaml),
        ("json", json),
        ("canonical", canonical_route()),
        ("builder", builder_route()),
    ] {
        let err = verdict(&def).expect_err(name);
        assert_eq!(shape(&err), expected, "{name}");
    }
}

/// Every pre-built processor the DSL and the builder lower carries a
/// classification: on a host that provides nothing, none of them is reported
/// as unclassified.
#[test]
fn built_in_lowerings_are_classified_in_yaml_and_the_builder() {
    let yaml = parse_yaml(
        r#"
routes:
  - id: lowered
    from: direct:in
    steps:
      - set_header: {key: k, value: v}
      - set_body: {value: x}
      - marshal: json
      - unmarshal: json
      - convert_body_to: text
      - stream_cache: {}
"#,
    )
    .expect("yaml")
    .remove(0);
    verdict(&yaml).expect("YAML built-ins need nothing");

    let built = RouteBuilder::from("direct:in")
        .route_id("lowered")
        .set_header("k", "v")
        .set_body("x")
        .marshal("json")
        .expect("marshal")
        .unmarshal("json")
        .expect("unmarshal")
        .convert_body_to(camel_api::BodyType::Text)
        .stream_cache(1024)
        .build()
        .expect("builder route");
    verdict(&built).expect("builder built-ins need nothing");
}

/// What the builder cannot see into stays unknown, and the builder offers the
/// explicit way to vouch for a processor.
#[test]
fn builder_closures_are_unknown_until_classified() {
    let closure = RouteBuilder::from("direct:in")
        .route_id("closure")
        .process(|ex| async move { Ok(ex) })
        .build()
        .expect("route");
    let err = verdict(&closure).expect_err("closure is unknown");
    assert!(matches!(
        err.violations[0].requirement,
        Requirement::Unclassified(_)
    ));

    let vouched = RouteBuilder::from("direct:in")
        .route_id("vouched")
        .process_classified(
            camel_api::BoxProcessor::new(camel_api::IdentityProcessor),
            Requirements::none(),
        )
        .build()
        .expect("route");
    verdict(&vouched).expect("declared-empty processor accepted");

    let needs_threads = RouteBuilder::from("direct:in")
        .route_id("threads")
        .process_classified(
            camel_api::BoxProcessor::new(camel_api::IdentityProcessor),
            Requirements::of([Capability::BlockingExecution]),
        )
        .build()
        .expect("route");
    let err = verdict(&needs_threads).expect_err("declared capability is checked");
    assert_eq!(
        shape(&err),
        vec![(
            "steps[0].processor".to_string(),
            Requirement::Capability(Capability::BlockingExecution)
        )]
    );
}

/// The canonical lowering is declarative end to end: it never emits a
/// pre-built processor, so it can never hide an unclassified one.
#[test]
fn canonical_lowering_emits_no_opaque_processors() {
    let def = canonical_route();
    for step in def.steps() {
        assert!(
            !matches!(step, camel_core::BuilderStep::Processor(_)),
            "canonical emitted an opaque processor: {step:?}"
        );
    }
}

/// A YAML route's error handler is built by the lowering itself, so it can
/// declare what its matchers and `on_steps` pipelines need.
#[test]
fn yaml_error_handler_extension_points_are_declared() {
    let handler_only = parse_yaml(
        r#"
routes:
  - id: eh
    from: direct:in
    error_handler:
      on_exceptions:
        - kind: Io
          handled: true
    steps:
      - log: "x"
"#,
    )
    .expect("yaml")
    .remove(0);
    assert_eq!(
        handler_only.extension_requirements(),
        &Requirements::none(),
        "built-in matchers need nothing"
    );
    verdict(&handler_only).expect("pure matchers accepted on a host that provides nothing");

    let with_steps = parse_yaml(
        r#"
routes:
  - id: eh2
    from: direct:in
    error_handler:
      on_exceptions:
        - kind: Io
          handled: true
          steps:
            - convert_body_to: json
    steps:
      - log: "x"
"#,
    )
    .expect("yaml")
    .remove(0);
    verdict(&with_steps).expect("classified on_steps accepted");
}

/// The DSL's built-in splitters are classified where the DSL builds them, and
/// the builder can use the same classified constructors; a closure split
/// from the builder is not.
#[test]
fn built_in_splitters_are_classified_and_builder_closures_are_not() {
    let yaml = parse_yaml(
        r#"
routes:
  - id: splits
    from: direct:in
    steps:
      - split:
          expression: body_lines
          steps:
            - log: "x"
      - split:
          expression: body_json_array
          steps:
            - log: "x"
"#,
    )
    .expect("yaml")
    .remove(0);
    verdict(&yaml).expect("built-in splitters need nothing");

    let classified = RouteBuilder::from("direct:in")
        .route_id("classified-split")
        .split(camel_api::SplitterConfig::body_lines())
        .end_split()
        .build()
        .expect("builder route");
    verdict(&classified).expect("the built-in constructor is classified");

    let built = RouteBuilder::from("direct:in")
        .route_id("closure-split")
        .split(camel_api::SplitterConfig::new(camel_api::split_body_lines()))
        .end_split()
        .build()
        .expect("builder route");
    let err = verdict(&built).expect_err("a builder split expression is a closure");
    assert!(matches!(
        err.violations[0].requirement,
        Requirement::Unclassified(_)
    ));
}

// ── Security policy and authenticator ───────────────────────────────────

struct HostAuthenticator;

#[async_trait::async_trait]
impl camel_auth::TokenAuthenticator for HostAuthenticator {
    async fn authenticate_bearer(
        &self,
        _token: &str,
    ) -> Result<camel_api::security_policy::Principal, camel_api::CamelError> {
        Ok(camel_api::security_policy::Principal {
            subject: "t".into(),
            issuer: "i".into(),
            audience: vec![],
            scopes: vec![],
            roles: vec![],
            claims: serde_json::Value::Null,
        })
    }
}

const SECURED_YAML: &str = r#"
routes:
  - id: secured
    from: direct:in
    security_policy:
      roles: ["admin"]
    steps:
      - to: "log:out"
"#;

/// The authenticator is the host's code. A route that uses one is
/// unclassified on a restricted host until the host declares what its
/// authenticators need; the built-in role policy itself needs nothing.
#[test]
fn a_roles_policy_is_classified_only_when_the_host_declares_its_authenticator() {
    let build = |ctx: camel_dsl::SecurityCompileContext| {
        camel_dsl::parse_yaml_with_threshold_and_security(
            SECURED_YAML,
            camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD,
            ctx,
        )
        .expect("compiles")
        .remove(0)
    };
    let authenticator: std::sync::Arc<dyn camel_auth::TokenAuthenticator> =
        std::sync::Arc::new(HostAuthenticator);

    let undeclared = build(camel_dsl::SecurityCompileContext::new(
        Some(std::sync::Arc::clone(&authenticator)),
        None,
    ));
    let err = verdict(&undeclared).expect_err("an undeclared authenticator is unclassified");
    assert!(
        err.violations
            .iter()
            .any(|v| matches!(v.requirement, Requirement::Unclassified(_))),
        "{:?}",
        err.violations
    );

    let declared = build(
        camel_dsl::SecurityCompileContext::new(Some(authenticator), None)
            .with_authenticator_requirements(Requirements::none()),
    );
    verdict(&declared).expect("a declared authenticator and the built-in policy need nothing");
    // Something the host does not provide still shows up as a capability.
    let needy = build(
        camel_dsl::SecurityCompileContext::new(Some(std::sync::Arc::new(HostAuthenticator)), None)
            .with_authenticator_requirements(Requirements::of([Capability::MonotonicClock])),
    );
    let err = verdict(&needy).expect_err("the authenticator needs a clock");
    assert!(
        err.violations
            .iter()
            .any(|v| v.requirement == Requirement::Capability(Capability::MonotonicClock)),
        "{:?}",
        err.violations
    );
}
