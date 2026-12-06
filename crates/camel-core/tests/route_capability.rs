//! Load-time capability validation: typed rejection of steps the host cannot
//! run, nested walking, and the native profile never rejecting.

use std::time::Duration;

use camel_api::capability::Requirements;
use camel_api::error_handler::ErrorHandlerConfig;
use camel_api::{
    BoxProcessor, CamelError, ClassifiedProcessor, DelayConfig, IdentityProcessor, MulticastConfig,
    OpaqueProcessor, SplitterConfig, ThrottlerConfig, split_body_lines,
};
use camel_core::route_capability::{
    Capability, ExecutionProfile, ExtensionKind, Requirement, Unavailability,
    validate_route_capabilities,
};
use camel_core::{BuilderStep, RouteDefinition};

/// The cooperative host with the endpoints these routes use: `direct:` in,
/// `log:`/`direct:` out. A restricted profile allows no scheme by default.
fn host() -> ExecutionProfile {
    ExecutionProfile::single_thread_cooperative()
        .with_consumer_schemes(["direct"])
        .with_component_schemes(["direct", "log"])
}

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
            Requirement::Component(_) | Requirement::Unclassified(_) => None,
            _ => None,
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
    let profile = host();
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
    let profile = host();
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
fn a_deployment_can_accept_per_instance_state_explicitly() {
    let strict = host();
    let lenient = strict.clone().accepting_instance_state();
    let r = route(vec![BuilderStep::Sampling { period: 2 }, throttle()]);
    let err = validate_route_capabilities(&r, &strict).expect_err("instance state not accepted");
    assert!(caps(&err).contains(&(
        Capability::InstanceLocalState,
        Unavailability::NotConfigured
    )));
    validate_route_capabilities(&r, &lenient).expect("instance-local state accepted");
}

/// Accepting per-instance state must not make shared or durable state
/// available: those are different promises.
#[test]
fn accepting_instance_state_does_not_enable_shared_or_durable_state() {
    let lenient = host().accepting_instance_state();
    assert!(lenient.availability(Capability::InstanceLocalState).is_ok());
    assert!(lenient.availability(Capability::SharedState).is_err());
    assert!(lenient.availability(Capability::DurableState).is_err());
    let aggregate = BuilderStep::Aggregate {
        config: camel_api::aggregator::AggregatorConfig::correlate_by("K")
            .complete_when_size(2)
            .build()
            .expect("valid aggregator config"),
    };
    let err = validate_route_capabilities(&route(vec![aggregate]), &lenient).unwrap_err();
    assert!(caps(&err).contains(&(
        Capability::SharedState,
        Unavailability::GuaranteeNotPreserved
    )));
}

/// A restricted profile lists what it provides, so a capability that did not
/// exist when the host was written is unavailable. `ALL` is the list of every
/// capability this version knows.
#[test]
fn restricted_profiles_provide_nothing_by_default() {
    let empty = ExecutionProfile::restricted("empty");
    for c in Capability::ALL.iter().copied() {
        assert!(empty.availability(c).is_err(), "{c:?} must not be provided");
    }
    let provided: Vec<_> = Capability::ALL
        .iter()
        .copied()
        .filter(|c| host().availability(*c).is_ok())
        .collect();
    assert_eq!(
        provided,
        vec![
            Capability::MonotonicClock,
            Capability::WallClock,
            Capability::AsyncSleep,
            Capability::ParallelBranches,
        ],
        "the Worker-shaped profile provides exactly these; widening it is a deliberate change"
    );
}

/// The native profile is open-world: everything is available unless removed.
#[test]
fn native_profile_provides_every_capability() {
    for c in Capability::ALL.iter().copied() {
        assert!(ExecutionProfile::native().availability(c).is_ok(), "{c:?}");
    }
}

struct NoLayer;

impl camel_api::ProcessorLayer for NoLayer {
    fn wrap(&self, inner: BoxProcessor) -> Result<BoxProcessor, CamelError> {
        Ok(inner)
    }
}

fn opaque() -> BuilderStep {
    BuilderStep::Processor(OpaqueProcessor(BoxProcessor::new(IdentityProcessor)))
}

fn classified(req: Requirements) -> BuilderStep {
    BuilderStep::Classified(ClassifiedProcessor::new(
        BoxProcessor::new(IdentityProcessor),
        req,
    ))
}

fn unclassified_of(err: &camel_core::route_capability::CapabilityError) -> Vec<String> {
    err.violations
        .iter()
        .filter_map(|v| match &v.requirement {
            Requirement::Unclassified(w) => Some(w.clone()),
            _ => None,
        })
        .collect()
}

/// Unknown is not "needs nothing": a restricted host rejects an opaque
/// processor, accepts one declared to need nothing, and still checks the
/// capabilities a declared one lists.
#[test]
fn unknown_requirements_are_rejected_but_declared_empty_ones_are_not() {
    let host = host();
    let err = validate_route_capabilities(&route(vec![opaque()]), &host).unwrap_err();
    assert_eq!(unclassified_of(&err), ["pre-built processor"]);
    assert_eq!(err.violations[0].location, "steps[0].processor");

    validate_route_capabilities(&route(vec![classified(Requirements::none())]), &host)
        .expect("declared-empty is accepted");
    validate_route_capabilities(
        &route(vec![classified(Requirements::of([Capability::AsyncSleep]))]),
        &host,
    )
    .expect("provided capability is accepted");

    let err = validate_route_capabilities(
        &route(vec![classified(Requirements::of([
            Capability::BlockingExecution,
        ]))]),
        &host,
    )
    .unwrap_err();
    assert_eq!(
        caps(&err),
        vec![(
            Capability::BlockingExecution,
            Unavailability::AbsentFromTarget
        )]
    );

    let err = validate_route_capabilities(&route(vec![classified(Requirements::unknown())]), &host)
        .unwrap_err();
    assert_eq!(unclassified_of(&err), ["pre-built processor"]);
}

#[test]
fn a_host_can_accept_unclassified_extension_points_explicitly() {
    let host = host().accepting_unclassified();
    validate_route_capabilities(&route(vec![opaque()]), &host).expect("explicitly accepted");
}

/// The native profile keeps accepting opaque processors: no behaviour change.
#[test]
fn native_accepts_opaque_processors() {
    validate_route_capabilities(&route(vec![opaque()]), &ExecutionProfile::native())
        .expect("native is open-world");
}

/// Extension-point audit: every opaque or named extension point is either
/// classified by its constructor, resolved by the host, or rejected. The
/// table is the contract; each row is a distinct way a closure or a named
/// extension enters a route.
#[test]
fn extension_point_audit() {
    use camel_api::LanguageExpressionDef;
    let host = host();
    let expr = |language: &str| LanguageExpressionDef {
        language: language.into(),
        source: "x".into(),
    };
    let rejected: Vec<(&str, BuilderStep)> = vec![
        ("pre-built processor", opaque()),
        (
            "filter closure",
            BuilderStep::Filter {
                predicate: camel_api::FilterPredicate::new(|_| true),
                steps: vec![],
            },
        ),
        (
            "bean by name",
            BuilderStep::Bean {
                name: "b".into(),
                method: "m".into(),
            },
        ),
        (
            "custom language",
            BuilderStep::Validate {
                predicate: expr("my-lang"),
            },
        ),
        (
            "named enrich strategy",
            BuilderStep::Enrich {
                uri: "direct:x".into(),
                strategy: Some("my-strategy".into()),
                timeout_ms: None,
            },
        ),
        (
            "custom split aggregation",
            BuilderStep::Split {
                config: SplitterConfig::new(split_body_lines()).aggregation(
                    camel_api::AggregationStrategy::Custom(std::sync::Arc::new(|a, _| a)),
                ),
                steps: vec![],
            },
        ),
        (
            "layer factory",
            BuilderStep::Layered {
                factory: camel_api::LayerFactory::new(NoLayer),
                steps: vec![],
            },
        ),
    ];
    for (name, step) in rejected {
        let err = validate_route_capabilities(&route(vec![step]), &host)
            .expect_err(&format!("{name} must be rejected"));
        assert!(
            !unclassified_of(&err).is_empty(),
            "{name}: expected an unclassified violation, got {:?}",
            err.violations
        );
    }
}

#[test]
fn host_classification_of_beans_languages_and_strategies() {
    use camel_api::LanguageExpressionDef;
    let bean = BuilderStep::Bean {
        name: "b".into(),
        method: "m".into(),
    };
    let lang = BuilderStep::Validate {
        predicate: LanguageExpressionDef {
            language: "my-lang".into(),
            source: "x".into(),
        },
    };
    let host = host()
        .classify_extension(ExtensionKind::Bean, "b", Requirements::none())
        .classify_extension(
            ExtensionKind::Language,
            "my-lang",
            Requirements::of([Capability::BlockingExecution]),
        );
    validate_route_capabilities(&route(vec![bean]), &host).expect("classified bean accepted");
    let err = validate_route_capabilities(&route(vec![lang]), &host).unwrap_err();
    assert_eq!(
        caps(&err),
        vec![(
            Capability::BlockingExecution,
            Unavailability::AbsentFromTarget
        )],
        "a classified language still needs what it declared"
    );
}

/// Error-handler policy matchers, `on_steps` and a pre-resolved breaker
/// fallback are not `BuilderStep`s; the route's declared extension
/// requirements stand in for them, and unknown is rejected.
#[test]
fn error_handler_extension_points_follow_the_declared_requirements() {
    let host = host();
    let handler = || {
        ErrorHandlerConfig::log_only()
            .on_exception(|_| true)
            .build()
    };
    let r = route(vec![BuilderStep::Stop]).with_error_handler(handler());
    let err = validate_route_capabilities(&r, &host).expect_err("undeclared matcher is unknown");
    assert!(!unclassified_of(&err).is_empty(), "{:?}", err.violations);

    let r = route(vec![BuilderStep::Stop])
        .with_error_handler(handler())
        .with_extension_requirements(Requirements::none());
    validate_route_capabilities(&r, &host).expect("declared-empty is accepted");

    let r = route(vec![BuilderStep::Stop])
        .with_error_handler(handler())
        .with_extension_requirements(Requirements::of([Capability::BlockingExecution]));
    let err = validate_route_capabilities(&r, &host).unwrap_err();
    assert_eq!(
        caps(&err),
        vec![(
            Capability::BlockingExecution,
            Unavailability::AbsentFromTarget
        )]
    );

    // No error handler: nothing to declare, nothing to reject.
    validate_route_capabilities(&route(vec![BuilderStep::Stop]), &host)
        .expect("no extension points");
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

/// The typed error survives compilation: callers match the variant instead of
/// parsing text.
#[test]
fn compile_returns_the_typed_capability_error() {
    let err = match controller(bare_host()).compile_route_definition(route(vec![delay()])) {
        Ok(_) => panic!("bare host must reject"),
        Err(e) => e,
    };
    match err {
        CamelError::Capability(e) => {
            assert_eq!(e.profile, "bare");
            assert_eq!(e.violations[0].location, "steps[0].delay");
        }
        other => panic!("expected CamelError::Capability, got {other:?}"),
    }
}

/// ... and registration: `add_route_definition` on a context built with an
/// execution profile surfaces the same variant, not a stringified wrapper.
#[tokio::test]
async fn registration_returns_the_typed_capability_error() {
    let ctx = camel_core::CamelContext::builder()
        .execution_profile(bare_host())
        .build()
        .await
        .expect("context builds");
    let err = ctx
        .add_route_definition(route(vec![delay()]))
        .await
        .expect_err("registration must reject");
    match err {
        CamelError::Capability(e) => {
            assert_eq!(e.profile, "bare");
            assert_eq!(e.violations.len(), 1);
        }
        other => panic!("expected CamelError::Capability, got {other:?}"),
    }
    // A rejection leaves nothing registered: the id is free for a route the
    // host can run.
    ctx.add_route_definition(route(vec![BuilderStep::Stop]))
        .await
        .expect("rejected route left no aggregate behind");
}

/// A context built without a profile is the native host: nothing changes.
#[tokio::test]
async fn a_context_without_a_profile_registers_every_route() {
    let mut ctx = camel_core::CamelContext::builder()
        .build()
        .await
        .expect("context builds");
    ctx.register_component(camel_component_direct::DirectComponent::new());
    ctx.add_route_definition(route(vec![delay(), parallel_multicast(), opaque()]))
        .await
        .expect("native accepts everything");
}

fn parallel_split_over_lines() -> RouteDefinition {
    let upper = camel_api::ProcessorFn::new(|mut ex: camel_api::Exchange| async move {
        let text = ex.input.body.as_text().unwrap_or_default().to_uppercase();
        ex.input.body = camel_api::Body::Text(text);
        Ok(ex)
    });
    route(vec![BuilderStep::Split {
        config: SplitterConfig::new(split_body_lines()).parallel(true),
        steps: vec![
            classified(Requirements::none()),
            BuilderStep::Classified(ClassifiedProcessor::pure(BoxProcessor::new(upper))),
        ],
    }])
}

fn run_without_runtime(profile: ExecutionProfile) -> Result<camel_api::Exchange, CamelError> {
    use tower::ServiceExt;
    let pipeline = controller(profile)
        .compile_route_definition(parallel_split_over_lines())
        .expect("route compiles");
    let exchange = camel_api::Exchange::new(camel_api::Message::new("a\nb"));
    futures::executor::block_on(pipeline.oneshot(exchange))
}

/// The host-selected mode reaches the parallel EIPs through the compiled
/// pipeline: a cooperative profile runs a parallel split with no Tokio runtime.
#[test]
fn a_cooperative_profile_runs_parallel_branches_without_a_runtime() {
    let profile = host().accepting_unclassified();
    run_without_runtime(profile).expect("cooperative host runs the split");
}

/// The default profile keeps spawning tasks; with no runtime that is a typed
/// failure, not a panic, and the route is not silently run cooperatively.
#[test]
fn the_native_profile_still_needs_a_runtime_for_parallel_branches() {
    let err = run_without_runtime(ExecutionProfile::native()).expect_err("no runtime, Tasks mode");
    assert!(
        err.to_string().contains("BranchConcurrency::Cooperative"),
        "{err}"
    );
}

// ── Components are an allowlist too ─────────────────────────────────────

#[test]
fn a_restricted_profile_allows_no_component_unless_configured() {
    let bare = ExecutionProfile::single_thread_cooperative();
    let r = route(vec![BuilderStep::To("exec:rm?args=-rf".into())]);
    let err = validate_route_capabilities(&r, &bare).unwrap_err();
    let schemes: Vec<_> = err
        .violations
        .iter()
        .filter_map(|v| match &v.requirement {
            Requirement::Component(s) => Some((v.location.as_str(), s.as_str())),
            _ => None,
        })
        .collect();
    assert!(schemes.contains(&("from", "direct")), "{schemes:?}");
    assert!(schemes.contains(&("steps[0].to", "exec")), "{schemes:?}");
    assert!(
        validate_route_capabilities(&r, &host()).is_err(),
        "exec is not in host()"
    );
}

#[test]
fn consumer_and_producer_schemes_are_separate_allowlists() {
    // Serving `http` ingress must not allow `http` egress.
    let ingress_only = ExecutionProfile::single_thread_cooperative()
        .with_consumer_schemes(["http"])
        .with_component_schemes(["log"]);
    let ok = RouteDefinition::new("http://w/a", vec![BuilderStep::To("log:x".into())])
        .with_route_id("a");
    validate_route_capabilities(&ok, &ingress_only).expect("http in, log out");
    let ssrf = RouteDefinition::new(
        "http://w/b",
        vec![BuilderStep::To("http://169.254.169.254/".into())],
    )
    .with_route_id("b");
    let err = validate_route_capabilities(&ssrf, &ingress_only).unwrap_err();
    assert_eq!(err.violations.len(), 1, "{:?}", err.violations);
    assert_eq!(err.violations[0].location, "steps[0].to");
}

#[test]
fn unit_of_work_hooks_are_checked_against_the_producer_schemes() {
    let r = route(vec![BuilderStep::Stop]).with_unit_of_work(camel_api::UnitOfWorkConfig {
        on_complete: Some("log:ok".into()),
        on_failure: Some("kafka:dlq".into()),
    });
    let err = validate_route_capabilities(&r, &host()).unwrap_err();
    assert_eq!(err.violations.len(), 1, "{:?}", err.violations);
    assert_eq!(
        err.violations[0].requirement,
        Requirement::Component("kafka".into())
    );
}

#[test]
fn log_throw_and_aggregate_expressions_go_through_language_classification() {
    use camel_api::LanguageExpressionDef;
    use camel_api::declarative::ValueSourceDef;
    let custom = || {
        ValueSourceDef::Expression(LanguageExpressionDef {
            language: "my-lang".into(),
            source: "x".into(),
        })
    };
    let log = BuilderStep::DeclarativeLog {
        level: camel_processor::LogLevel::Info,
        message: custom(),
    };
    let throw = BuilderStep::DeclarativeThrow {
        code: "C".into(),
        kind: None,
        message: Some(custom()),
        data: None,
    };
    let rhai_log = BuilderStep::DeclarativeLog {
        level: camel_processor::LogLevel::Info,
        message: ValueSourceDef::Expression(LanguageExpressionDef {
            language: "rhai".into(),
            source: "1".into(),
        }),
    };
    for (name, step) in [("log", log), ("throw", throw)] {
        let err = validate_route_capabilities(&route(vec![step]), &host())
            .expect_err(&format!("{name} with an unclassified language"));
        assert!(
            !unclassified_of(&err).is_empty(),
            "{name}: {:?}",
            err.violations
        );
    }
    let err = validate_route_capabilities(&route(vec![rhai_log]), &host()).unwrap_err();
    assert_eq!(
        caps(&err),
        vec![(
            Capability::BlockingExecution,
            Unavailability::AbsentFromTarget
        )]
    );
}

/// Replacing the error handler after the requirements were declared must not
/// leave the old declaration vouching for the new closures.
#[test]
fn replacing_the_error_handler_resets_the_declared_requirements() {
    let declared = route(vec![BuilderStep::Stop]).with_extension_requirements(Requirements::none());
    assert_eq!(declared.extension_requirements(), &Requirements::none());
    let swapped = declared.with_error_handler(
        ErrorHandlerConfig::log_only()
            .on_exception(|_| true)
            .build(),
    );
    assert!(swapped.extension_requirements().is_unknown());
    let err = validate_route_capabilities(&swapped, &host()).unwrap_err();
    assert!(!unclassified_of(&err).is_empty(), "{:?}", err.violations);
}

/// The global handler only applies to routes without their own handler.
#[test]
fn the_global_handler_is_not_checked_for_routes_with_their_own() {
    let own = route(vec![BuilderStep::Stop])
        .with_error_handler(ErrorHandlerConfig::log_only())
        .with_extension_requirements(Requirements::none());
    let mut ctl = controller(host());
    ctl.set_error_handler(
        ErrorHandlerConfig::log_only()
            .on_exception(|_| true)
            .build(),
    );
    ctl.compile_route_definition(own)
        .expect("a route with its own handler ignores the global one");
}

/// A route that relies on the global handler is checked against it: the
/// controller cannot classify the handler's closures, so a restricted host
/// rejects the route even though the route itself is fully declared.
#[test]
fn a_route_relying_on_the_global_handler_is_rejected_when_it_has_policies() {
    let plain = || route(vec![BuilderStep::Stop]).with_extension_requirements(Requirements::none());
    let mut ctl = controller(host());
    ctl.compile_route_definition(plain())
        .expect("without a global handler the route compiles");
    ctl.set_error_handler(
        ErrorHandlerConfig::log_only()
            .on_exception(|_| true)
            .build(),
    );
    let err = match ctl.compile_route_definition(plain()) {
        Ok(_) => panic!("the global handler's closure is unclassified"),
        Err(e) => e,
    };
    let msg = err.to_string();
    assert!(msg.contains("error-handler"), "{msg}");
}

// ── Registration keeps the host's branch mode ───────────────────────────

/// The branch mode reaches routes installed through `add_route` (the
/// registration path), not only the ones compiled on the side.
#[tokio::test]
async fn registration_installs_the_hosts_branch_mode() {
    let mut ctl = controller(host().accepting_unclassified());
    ctl.add_route(parallel_split_over_lines())
        .await
        .expect("registers");
    let pipeline = ctl
        .get_pipeline("r")
        .expect("pipeline of the registered route");
    use tower::ServiceExt;
    let ex = camel_api::Exchange::new(camel_api::Message::new("a\nb"));
    // A thread with no Tokio runtime: Cooperative must not need one.
    let out = std::thread::spawn(move || futures::executor::block_on(pipeline.oneshot(ex)))
        .join()
        .expect("thread");
    out.expect("cooperative mode ran the split without a runtime");
}

// ── Security policy and authenticator are extension points ──────────────

mod security {
    use camel_api::security_policy::{
        AuthContext, AuthorizationDecision, Principal, SecurityPolicy, SecurityPolicyConfig,
    };

    pub struct Allow;

    fn principal() -> Principal {
        Principal {
            subject: "t".into(),
            issuer: "i".into(),
            audience: vec![],
            scopes: vec![],
            roles: vec![],
            claims: serde_json::Value::Null,
        }
    }

    #[async_trait::async_trait]
    impl SecurityPolicy for Allow {
        async fn evaluate(
            &self,
            _exchange: &mut camel_api::Exchange,
            _auth: &AuthContext<'_>,
        ) -> Result<AuthorizationDecision, camel_api::CamelError> {
            Ok(AuthorizationDecision::Granted {
                principal: principal(),
            })
        }
    }

    pub struct Auth;

    #[async_trait::async_trait]
    impl camel_auth::TokenAuthenticator for Auth {
        async fn authenticate_bearer(
            &self,
            _token: &str,
        ) -> Result<Principal, camel_api::CamelError> {
            Ok(principal())
        }
    }

    pub fn config() -> SecurityPolicyConfig {
        SecurityPolicyConfig::new(Allow)
    }
}

/// A policy runs on every exchange and an authenticator may do I/O. Nobody
/// classified either, so a restricted host rejects them until the route
/// declares what they need, and attaching one after a declaration
/// invalidates it.
#[test]
fn security_policy_and_authenticator_are_unclassified_until_declared() {
    let secured = route(vec![BuilderStep::Stop]).with_security_policy(security::config());
    let err = validate_route_capabilities(&secured, &host()).unwrap_err();
    assert!(
        unclassified_of(&err)
            .iter()
            .any(|w| w.contains("security policy")),
        "{:?}",
        err.violations
    );

    let declared = secured.with_extension_requirements(Requirements::none());
    validate_route_capabilities(&declared, &host()).expect("a declared policy passes");

    let authenticated = declared.with_security_authenticator(std::sync::Arc::new(security::Auth));
    assert!(
        authenticated.extension_requirements().is_unknown(),
        "attaching an authenticator resets the declaration"
    );
    assert!(validate_route_capabilities(&authenticated, &host()).is_err());

    let needs_clock =
        authenticated.with_extension_requirements(Requirements::of([Capability::MonotonicClock]));
    validate_route_capabilities(&needs_clock, &host()).expect("the host provides a clock");
    let err = validate_route_capabilities(&needs_clock, &bare_host()).unwrap_err();
    assert_eq!(
        caps(&err),
        vec![(Capability::MonotonicClock, Unavailability::AbsentFromTarget)]
    );
}
