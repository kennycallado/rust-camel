//! Capability validation over routes authored in YAML: the four panicking
//! EIPs, `scatter_gather`, nested steps, error handlers, circuit-breaker
//! fallbacks and route templates are all rejected at load, with a path.

use camel_core::RouteDefinition;
use camel_core::route_capability::{
    Capability, CapabilityError, ExecutionProfile, Requirement, Unavailability,
    validate_route_capabilities,
};
use camel_dsl::discover_routes_with_threshold_and_security;

fn bare() -> ExecutionProfile {
    ExecutionProfile::native()
        .named("bare")
        .without(
            Capability::MonotonicClock,
            Unavailability::AbsentFromTarget,
            "no clock",
        )
        .without(
            Capability::AsyncSleep,
            Unavailability::AbsentFromTarget,
            "no timers",
        )
        .without(
            Capability::ParallelBranches,
            Unavailability::AbsentFromBackend,
            "no concurrency",
        )
}

fn routes(yaml: &str) -> Vec<RouteDefinition> {
    camel_dsl::parse_yaml(yaml).expect("yaml parses")
}

fn reject(yaml: &str, profile: &ExecutionProfile) -> CapabilityError {
    let mut all = Vec::new();
    for r in routes(yaml) {
        if let Err(e) = validate_route_capabilities(&r, profile) {
            all.extend(e.violations);
        }
    }
    assert!(!all.is_empty(), "expected a rejection");
    CapabilityError {
        profile: profile.name().to_string(),
        violations: all,
    }
}

fn locations(e: &CapabilityError) -> Vec<String> {
    e.violations.iter().map(|v| v.location.clone()).collect()
}

#[test]
fn the_four_eips_and_scatter_gather_from_yaml() {
    let err = reject(
        r#"
routes:
  - id: four
    from: direct:in
    steps:
      - delay:
          delay_ms: 10
      - throttle:
          max_requests: 5
          period_secs: 1
          strategy: delay
          steps:
            - set_body:
                value: x
      - split:
          expression: body_lines
          parallel: true
          steps:
            - set_body:
                value: x
      - multicast:
          parallel: true
          steps:
            - set_body:
                value: x
      - scatter_gather:
          endpoints: ["direct:a", "direct:b"]
          aggregation: collect_all
"#,
        &bare(),
    );
    let at = locations(&err);
    for want in [
        "steps[0].delay",
        "steps[1].throttle",
        "steps[2].split",
        "steps[3].multicast",
        "steps[4].multicast",
    ] {
        assert!(at.iter().any(|l| l == want), "{want} missing in {at:?}");
    }
}

#[test]
fn nested_steps_and_choice_branches_are_walked() {
    let err = reject(
        r#"
routes:
  - id: nested
    from: direct:in
    steps:
      - choice:
          when:
            - simple: "${header.a} == 'x'"
              steps:
                - filter:
                    simple: "${body} contains 'y'"
                    steps:
                      - delay:
                          delay_ms: 1
          otherwise:
            - do_try:
                steps:
                  - delay:
                      delay_ms: 1
"#,
        &bare(),
    );
    let at = locations(&err);
    assert!(
        at.iter()
            .any(|l| l == "steps[0].choice.when[0].steps[0].filter.steps[0].delay"),
        "{at:?}"
    );
    assert!(
        at.iter()
            .any(|l| l == "steps[0].choice.otherwise[0].do_try.try[0].delay"),
        "{at:?}"
    );
}

#[test]
fn circuit_breaker_fallback_and_retry_policy_are_checked() {
    let err = reject(
        r#"
routes:
  - id: cb
    from: direct:in
    error_handler:
      dead_letter_channel: "log:dead"
      retry:
        max_attempts: 3
        initial_delay_ms: 10
    circuit_breaker:
      failure_threshold: 3
      open_duration_ms: 1000
      fallback:
        - delay:
            delay_ms: 5
    steps:
      - set_body:
          value: x
"#,
        &bare(),
    );
    let at = locations(&err);
    assert!(
        at.iter()
            .any(|l| l.starts_with("circuit_breaker.fallback[0]")),
        "{at:?}"
    );
    assert!(
        at.iter().any(|l| l.starts_with("circuit_breaker")),
        "breaker clock: {at:?}"
    );
    assert!(
        err.violations.iter().any(|v| v.requirement
            == Requirement::Capability(Capability::AsyncSleep)
            && v.needed_for == "redelivery backoff"),
        "retry backoff: {:?}",
        err.violations
    );
}

#[test]
fn stateful_and_detached_steps_are_rejected_on_a_cooperative_host() {
    let err = reject(
        r#"
routes:
  - id: stateful
    from: direct:in
    steps:
      - wire_tap: direct:end
      - aggregate:
          header: K
      - resequence:
          batch:
            correlation: "${header.region}"
            sort: "${header.sequence}"
            completion:
              size: 100
"#,
        &ExecutionProfile::single_thread_cooperative(),
    );
    let caps: Vec<_> = err
        .violations
        .iter()
        .filter_map(|v| match &v.requirement {
            Requirement::Capability(c) => Some((*c, v.kind)),
            _ => None,
        })
        .collect();
    assert!(caps.contains(&(Capability::DetachedTasks, Unavailability::AbsentFromBackend)));
    assert!(caps.contains(&(
        Capability::BackgroundTasks,
        Unavailability::AbsentFromBackend
    )));
    assert!(caps.contains(&(
        Capability::SharedState,
        Unavailability::GuaranteeNotPreserved
    )));
}

#[test]
fn unconfigured_components_are_rejected_before_resolution() {
    let profile = ExecutionProfile::native().with_component_schemes(["log", "cfbinding"]);
    let err = reject(
        r#"
routes:
  - id: egress
    from: direct:in
    steps:
      - to: "http://169.254.169.254/latest/meta-data"
      - to: "cfbinding:UPSTREAM?path=/x"
"#,
        &profile,
    );
    assert_eq!(err.violations.len(), 1, "{:?}", err.violations);
    assert_eq!(
        err.violations[0].requirement,
        Requirement::Component("http".into())
    );
    assert_eq!(err.violations[0].kind, Unavailability::NotConfigured);
}

#[test]
fn templated_routes_are_validated_after_expansion() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("t.yaml");
    std::fs::write(
        &file,
        r#"
routes: []
templates:
  - id: slow-tpl
    parameters: []
    routes:
      - id: "slow-route"
        from: "direct:start"
        steps:
          - delay:
              delay_ms: 10
templated_routes:
  - route_template_ref: slow-tpl
    parameters: {}
"#,
    )
    .unwrap();
    let defs = discover_routes_with_threshold_and_security(
        &[file.to_string_lossy().to_string()],
        1024,
        camel_dsl::SecurityCompileContext::default(),
    )
    .expect("templates expand");
    assert_eq!(defs.len(), 1);
    let err = validate_route_capabilities(&defs[0], &bare()).unwrap_err();
    assert!(
        err.violations
            .iter()
            .any(|v| v.location == "steps[0].delay"),
        "{:?}",
        err.violations
    );
}
