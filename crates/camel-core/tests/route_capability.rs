//! Load-time capability validation: typed rejection of steps the host cannot
//! run, nested walking, and the native profile never rejecting.

use std::time::Duration;

use camel_api::error_handler::ErrorHandlerConfig;
use camel_api::{DelayConfig, MulticastConfig, SplitterConfig, ThrottlerConfig, split_body_lines};
use camel_core::route_capability::{
    Capability, ExecutionProfile, Requirement, Unavailability, validate_route_capabilities,
};
use camel_core::{BuilderStep, RouteDefinition};

fn route(steps: Vec<BuilderStep>) -> RouteDefinition {
    RouteDefinition::new("direct:in", steps).with_route_id("r")
}

fn delay() -> BuilderStep {
    BuilderStep::Delay {
        config: DelayConfig::new(10),
    }
}

fn throttle() -> BuilderStep {
    BuilderStep::Throttle {
        config: ThrottlerConfig::new(5, Duration::from_secs(1)),
        steps: vec![],
    }
}

fn parallel_split() -> BuilderStep {
    BuilderStep::Split {
        config: SplitterConfig::new(split_body_lines()).parallel(true),
        steps: vec![],
    }
}

fn parallel_multicast() -> BuilderStep {
    BuilderStep::Multicast {
        steps: vec![],
        config: MulticastConfig::new().parallel(true),
    }
}

/// A host with no clock, no timers and no parallel branches at all.
fn bare_host() -> ExecutionProfile {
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

fn caps(err: &camel_core::route_capability::CapabilityError) -> Vec<(Capability, Unavailability)> {
    err.violations
        .iter()
        .filter_map(|v| match &v.requirement {
            Requirement::Capability(c) => Some((*c, v.kind)),
            Requirement::Component(_) => None,
        })
        .collect()
}

#[test]
fn native_profile_accepts_every_known_panicking_eip() {
    let r = route(vec![
        delay(),
        throttle(),
        parallel_split(),
        parallel_multicast(),
    ]);
    validate_route_capabilities(&r, &ExecutionProfile::native()).expect("native accepts all");
}

#[test]
fn the_four_panicking_eips_are_rejected_when_their_capabilities_are_missing() {
    let r = route(vec![
        delay(),
        throttle(),
        parallel_split(),
        parallel_multicast(),
    ]);
    let err = validate_route_capabilities(&r, &bare_host()).expect_err("must reject");
    let got = caps(&err);
    assert!(got.contains(&(Capability::AsyncSleep, Unavailability::AbsentFromTarget)));
    assert!(got.contains(&(Capability::MonotonicClock, Unavailability::AbsentFromTarget)));
    assert_eq!(
        got.iter()
            .filter(|(c, _)| *c == Capability::ParallelBranches)
            .count(),
        2,
        "split and multicast each report ParallelBranches: {got:?}"
    );
    let locations: Vec<_> = err.violations.iter().map(|v| v.location.as_str()).collect();
    assert!(locations.contains(&"steps[0].delay"), "{locations:?}");
    assert!(locations.contains(&"steps[1].throttle"), "{locations:?}");
    assert!(locations.contains(&"steps[2].split"), "{locations:?}");
    assert!(locations.contains(&"steps[3].multicast"), "{locations:?}");
}

#[test]
fn sequential_forms_do_not_need_parallel_branches() {
    let r = route(vec![BuilderStep::Split {
        config: SplitterConfig::new(split_body_lines()),
        steps: vec![],
    }]);
    validate_route_capabilities(&r, &bare_host()).expect("sequential split is fine");
}

#[test]
fn nested_steps_are_walked_with_a_path() {
    let nested = BuilderStep::Split {
        config: SplitterConfig::new(split_body_lines()),
        steps: vec![BuilderStep::Loop {
            config: camel_api::loop_eip::LoopConfig::new(camel_api::loop_eip::LoopMode::Count(2)),
            steps: vec![delay()],
        }],
    };
    let err = validate_route_capabilities(&route(vec![nested]), &bare_host()).unwrap_err();
    assert_eq!(err.violations.len(), 1);
    assert_eq!(
        err.violations[0].location,
        "steps[0].split.steps[0].loop.steps[0].delay"
    );
}

#[test]
fn error_handler_retry_and_dead_letter_channel_are_checked() {
    let handler = ErrorHandlerConfig::dead_letter_channel("kafka:dlq")
        .on_exception(|_| true)
        .retry(2)
        .build();
    let r = route(vec![BuilderStep::Stop]).with_error_handler(handler);
    let profile = bare_host().with_component_schemes(["log"]);
    let err = validate_route_capabilities(&r, &profile).unwrap_err();
    let got = caps(&err);
    assert!(got.contains(&(Capability::AsyncSleep, Unavailability::AbsentFromTarget)));
    assert!(
        err.violations
            .iter()
            .any(|v| v.requirement == Requirement::Component("kafka".into())
                && v.kind == Unavailability::NotConfigured)
    );
}

#[test]
fn dynamic_dispatch_and_opaque_steps_do_not_bypass_validation() {
    let profile = ExecutionProfile::single_thread_cooperative();
    let dynamic = BuilderStep::DeclarativeRoutingSlip {
        expression: camel_api::LanguageExpressionDef {
            language: "simple".into(),
            source: "${header.slip}".into(),
        },
        uri_delimiter: ",".into(),
        cache_size: 0,
        ignore_invalid_endpoints: false,
    };
    let err = validate_route_capabilities(&route(vec![dynamic]), &profile).unwrap_err();
    assert_eq!(
        caps(&err),
        vec![(Capability::DynamicDispatch, Unavailability::NotConfigured)]
    );
}

#[test]
fn stateful_steps_report_guarantee_not_preserved() {
    let profile = ExecutionProfile::single_thread_cooperative();
    let idem = BuilderStep::Cache {
        repository: None,
        key: camel_api::LanguageExpressionDef {
            language: "simple".into(),
            source: "${header.k}".into(),
        },
        ttl: None,
        max_entry_bytes: None,
        coalesce_misses: false,
        on_miss: vec![],
    };
    let err = validate_route_capabilities(&route(vec![idem]), &profile).unwrap_err();
    assert!(caps(&err).contains(&(
        Capability::SharedState,
        Unavailability::GuaranteeNotPreserved
    )));
}

#[test]
fn a_deployment_can_accept_a_weaker_guarantee_explicitly() {
    let strict = ExecutionProfile::single_thread_cooperative();
    let lenient = strict.clone().with(Capability::SharedState);
    let r = route(vec![BuilderStep::Sampling { period: 2 }, throttle()]);
    assert!(validate_route_capabilities(&r, &strict).is_err());
    validate_route_capabilities(&r, &lenient).expect("instance-local state accepted");
}

#[test]
fn script_language_and_simple_date_are_classified() {
    let profile = ExecutionProfile::native()
        .without(
            Capability::BlockingExecution,
            Unavailability::AbsentFromTarget,
            "no threads",
        )
        .without(
            Capability::WallClock,
            Unavailability::AbsentFromTarget,
            "no wall clock",
        );
    let script = BuilderStep::Script {
        language: "rhai".into(),
        script: "1".into(),
    };
    let date = BuilderStep::DeclarativeSetBody {
        value: camel_api::declarative::ValueSourceDef::Expression(
            camel_api::LanguageExpressionDef {
                language: "simple".into(),
                source: "${date:now:yyyy}".into(),
            },
        ),
    };
    let err = validate_route_capabilities(&route(vec![script, date]), &profile).unwrap_err();
    let got = caps(&err);
    assert!(got.contains(&(
        Capability::BlockingExecution,
        Unavailability::AbsentFromTarget
    )));
    assert!(got.contains(&(Capability::WallClock, Unavailability::AbsentFromTarget)));
}

fn controller(profile: ExecutionProfile) -> camel_core::DefaultRouteController {
    use std::sync::{Arc, Mutex};
    camel_core::DefaultRouteController::new(
        Arc::new(Mutex::new(camel_core::Registry::new())),
        Arc::new(camel_api::NoopPlatformService::default()),
    )
    .with_execution_profile(profile)
}

/// The compile path itself enforces the profile: a rejected route never
/// produces a pipeline, and the default controller is unchanged.
#[test]
fn compile_route_definition_enforces_the_profile() {
    let r = || route(vec![delay(), parallel_multicast()]);
    controller(ExecutionProfile::native())
        .compile_route_definition(r())
        .expect("native controller compiles the route as before");
    let err = match controller(bare_host()).compile_route_definition(r()) {
        Ok(_) => panic!("bare host must reject"),
        Err(e) => e,
    };
    let msg = err.to_string();
    assert!(msg.contains("execution profile 'bare'"), "{msg}");
    assert!(msg.contains("steps[0].delay"), "{msg}");
    assert!(msg.contains("steps[1].multicast"), "{msg}");
}
