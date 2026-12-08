//! Four-surface parity fixtures for host admission (change
//! `host-capability-contracts`, task 3a.5; ADR-0103, SPEC CB s4).
//!
//! A route needing `SharedState` is authored four ways — YAML, JSON, a
//! canonical v2 document and the Rust builder — and admitted through every
//! public seam a route crosses: registration (`add_route_definition`), direct
//! compilation (the `with_execution_factory` capture of the controller
//! handle), hot-reload prepare (`execute_reload_actions` with an `Add` action
//! and a function context) and dry compilation (`Swap` without one).
//!
//! The admission verdict is the parity fact. A restricted profile rejects all
//! four surfaces with the same typed [`CamelError::HostCapability`], naming
//! the same route id and `SharedState`; the native profile produces no
//! host-capability error on any of them. The scheme axis is separate from the
//! capability axis (a producer `http` and a consumer `http` are different
//! questions), and a declarative literal lowering is admitted where the
//! builder's classified lowering is — each surface keeping its own lowered
//! step type.
//!
//! Task 3b.6 adds the DSL-side binding fixtures: a declarative circuit-breaker
//! fallback's claim reaches the checker at both its walked location and the
//! route's extension-point declaration, a custom language is judged by its
//! registry declaration rather than its spelling (the engine's own `simple`
//! rules stay in force), and a pure route-local error handler is admitted
//! wherever its author vouched for it.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use camel_api::function::{FunctionDiff, FunctionId, PrepareToken};
use camel_api::{
    AggregatorConfig, BoxProcessor, BoxProcessorExt, CamelError, Exchange, ExchangePatch,
    FunctionDefinition, FunctionInvocationError, FunctionInvoker, FunctionInvokerSync,
    HostCapability, HostCapabilityError, HostCapabilityViolation, HostRequirement,
    HostRequirements, LanguageExpressionDef, SplitSource, SplitterConfig, Unavailability,
};
use camel_builder::{RouteBuilder, StepAccumulator};
use camel_component_direct::DirectComponent;
use camel_component_mock::MockComponent;
use camel_core::route_controller::SharedLanguageRegistry;
use camel_core::{
    BuilderStep, CamelContext, EngineLanguage, ExtensionKind, FunctionReloadContext, HostProfile,
    NamedExtensions, NoExtensions, ReloadAction, ResolvedExtension, RouteControllerHandle,
    RouteDefinition, RuntimeExecutionAdapter, execute_reload_actions,
};
use camel_dsl::{ValueSourceDef, parse_canonical_json, parse_json, parse_yaml};
use camel_processor::aggregator::{EngineLanguageKind, LanguageEntry, LanguageOrigin};

/// The route id every surface of the shared-state fixture must name.
const SHARED_STATE_ROUTE_ID: &str = "aggregate-shared-state";

/// One authoring surface: a diagnostic label and a factory producing a fresh
/// route definition each time a seam consumes one.
type Surface = (&'static str, fn() -> RouteDefinition);

/// `direct` ingress only, no host capability: the profile all four surfaces
/// of the shared-state fixture are rejected by.
fn restricted_t() -> HostProfile {
    HostProfile::restricted("t")
        .with_consumer_schemes(["direct"])
        .into()
}

/// Consumer `http` allowed, producer schemes explicitly empty: the
/// scheme-separation fixture's profile.
fn restricted_http_consumer() -> HostProfile {
    HostProfile::restricted("t")
        .with_consumer_schemes(["http"])
        .with_component_schemes(std::iter::empty::<&str>())
        .into()
}

/// `direct` ingress and producer `http`, no host capability: the profile a
/// plain `enrich` is admitted on without any timer permission.
fn restricted_producer_http() -> HostProfile {
    HostProfile::restricted("t")
        .with_consumer_schemes(["direct"])
        .with_component_schemes(["http"])
        .into()
}

/// Producer `http` only, no consumer scheme at all: the producer-only
/// direction the `poll_enrich` consumer axis is checked against.
fn restricted_producer_only_http() -> HostProfile {
    HostProfile::restricted("t")
        .with_consumer_schemes(std::iter::empty::<&str>())
        .with_component_schemes(["http"])
        .into()
}

/// `http` on both axes, no host capability: the profile both an `enrich` and a
/// `poll_enrich` resource are scheme-admitted on.
fn restricted_http_both_axes() -> HostProfile {
    HostProfile::restricted("t")
        .with_consumer_schemes(["http"])
        .with_component_schemes(["http"])
        .into()
}

/// `direct` ingress and producer `mock`, no host capability: the profile the
/// typo'd-enrichment-strategy fixture compiles under.
fn restricted_producer_mock() -> HostProfile {
    HostProfile::restricted("t")
        .with_consumer_schemes(["direct"])
        .with_component_schemes(["mock"])
        .into()
}

// ───────────────────────── the four authoring surfaces ─────────────────────────

/// One route with an aggregate that completes on size only (no timeout and no
/// `force_completion_on_stop`), so the lifecycle split does not claim it and
/// the compile-only seams can represent it.
const AGGREGATE_YAML: &str = r#"
routes:
  - id: aggregate-shared-state
    from: direct://in
    steps:
      - aggregate:
          header: bucket
          completion_size: 2
          strategy: collect_all
"#;

/// The same route as a declarative JSON document.
const AGGREGATE_JSON: &str = r#"{
  "routes": [
    {
      "id": "aggregate-shared-state",
      "from": "direct://in",
      "steps": [
        {
          "aggregate": {
            "header": "bucket",
            "completion_size": 2,
            "strategy": "collect_all"
          }
        }
      ]
    }
  ]
}"#;

/// The same route as a canonical v2 document.
const AGGREGATE_CANONICAL_JSON: &str = r#"{
  "routes": [
    {
      "route_id": "aggregate-shared-state",
      "from": "direct://in",
      "version": 2,
      "steps": [
        {
          "step": "aggregate",
          "config": {
            "header": "bucket",
            "completion_size": 2,
            "strategy": "collect_all"
          }
        }
      ]
    }
  ]
}"#;

/// Take the single route a one-route document lowers to.
fn one_route(mut routes: Vec<RouteDefinition>) -> RouteDefinition {
    assert_eq!(routes.len(), 1, "the fixture document declares one route");
    routes.remove(0)
}

fn aggregate_route_yaml() -> RouteDefinition {
    one_route(parse_yaml(AGGREGATE_YAML).expect("the YAML fixture parses"))
}

fn aggregate_route_json() -> RouteDefinition {
    one_route(parse_json(AGGREGATE_JSON).expect("the JSON fixture parses"))
}

fn aggregate_route_canonical() -> RouteDefinition {
    one_route(parse_canonical_json(AGGREGATE_CANONICAL_JSON).expect("the canonical fixture parses"))
}

fn aggregate_route_builder() -> RouteDefinition {
    let config = AggregatorConfig::correlate_by("bucket")
        .complete_when_size(2)
        .build()
        .expect("the aggregate config builds");
    RouteDefinition::new("direct://in", vec![BuilderStep::Aggregate { config }])
        .with_route_id(SHARED_STATE_ROUTE_ID)
}

// ───────────────────────────── the public seams ─────────────────────────────

/// One public entry point a route crosses on its way to execution.
#[derive(Clone, Copy, Debug)]
enum Seam {
    /// `CamelContext::add_route_definition`.
    Registration,
    /// The controller handle's `compile_route_definition`, captured through
    /// `with_execution_factory` (the direct-compilation seam).
    DirectCompilation,
    /// `execute_reload_actions` with an `Add` action and a function context
    /// (hot-reload prepare).
    ReloadPrepare,
    /// `execute_reload_actions` with a `Swap` action and no function context
    /// (dry compilation).
    ReloadDryCompile,
}

const SEAMS: [Seam; 4] = [
    Seam::Registration,
    Seam::DirectCompilation,
    Seam::ReloadPrepare,
    Seam::ReloadDryCompile,
];

/// Build a context whose execution factory captures the controller handle, so
/// the test can call the handle's public compile method — the
/// direct-compilation seam. The factory builds the same adapter the default
/// path builds; no new API is added.
async fn build_profiled(profile: HostProfile) -> (CamelContext, RouteControllerHandle) {
    let captured: Arc<std::sync::Mutex<Option<RouteControllerHandle>>> =
        Arc::new(std::sync::Mutex::new(None));
    let capture = Arc::clone(&captured);
    let mut ctx = CamelContext::builder()
        .host_profile(profile)
        .with_execution_factory(move |controller| {
            *capture.lock().expect("capture the controller handle") = Some(controller.clone());
            Arc::new(RuntimeExecutionAdapter::new(controller))
        })
        .build()
        .await
        .expect("build the profiled context");
    // The reload `Add` path starts the route; a `direct` ingress must resolve.
    ctx.register_component(DirectComponent::new());
    let handle = captured
        .lock()
        .expect("read the captured controller handle")
        .take()
        .expect("the execution factory runs during build");
    (ctx, handle)
}

/// Admit a freshly authored route through one seam, returning the first error
/// the seam reports (`Ok` when it reports none).
async fn admit(
    profile: HostProfile,
    seam: Seam,
    make: fn() -> RouteDefinition,
) -> Result<(), CamelError> {
    match seam {
        Seam::Registration => {
            let (ctx, _handle) = build_profiled(profile).await;
            ctx.add_route_definition(make()).await.map(|_| ())
        }
        Seam::DirectCompilation => {
            let (_ctx, handle) = build_profiled(profile).await;
            handle.compile_route_definition(make()).await.map(|_| ())
        }
        Seam::ReloadPrepare | Seam::ReloadDryCompile => {
            let (ctx, _handle) = build_profiled(profile).await;
            let execution = ctx.runtime_execution_handle();
            let definition = make();
            let route_id = definition.route_id().to_string();
            let reload_ctx = FunctionReloadContext {
                invoker: Arc::new(NoopInvoker),
                generation: 1,
            };
            let (action, function_ctx) = match seam {
                Seam::ReloadPrepare => (
                    ReloadAction::Add {
                        route_id: route_id.clone(),
                    },
                    Some(&reload_ctx),
                ),
                _ => (
                    ReloadAction::Swap {
                        route_id: route_id.clone(),
                    },
                    None,
                ),
            };
            let mut errors = execute_reload_actions(
                vec![action],
                vec![definition],
                &execution,
                Duration::from_secs(1),
                function_ctx,
            )
            .await;
            match errors.len() {
                0 => Ok(()),
                1 => Err(errors.remove(0).error),
                other => panic!("{seam:?} reported {other} errors for one action: {errors:?}"),
            }
        }
    }
}

// ──────────────────────────────── fixtures ────────────────────────────────

/// Four routes, one per authoring surface, needing `SharedState` on a
/// restricted profile all produce the typed host-capability error naming the
/// same route id and capability; the native profile produces no such error on
/// any surface.
#[tokio::test]
async fn aggregate_shared_state() {
    let forms: [Surface; 4] = [
        ("yaml", aggregate_route_yaml),
        ("json", aggregate_route_json),
        ("canonical", aggregate_route_canonical),
        ("builder", aggregate_route_builder),
    ];

    for (form, make) in forms {
        for seam in SEAMS {
            let outcome = admit(restricted_t(), seam, make).await;
            let error = match outcome {
                Err(CamelError::HostCapability(error)) => error,
                other => panic!(
                    "surface `{form}` at {seam:?} must be rejected with the typed host-capability error, got: {other:?}"
                ),
            };
            assert_eq!(error.profile, "t", "surface `{form}` at {seam:?}");
            assert!(
                !error.violations.is_empty(),
                "surface `{form}` at {seam:?} reported no violation: {error}"
            );
            for violation in &error.violations {
                assert_eq!(
                    violation.route_id, SHARED_STATE_ROUTE_ID,
                    "surface `{form}` at {seam:?}: every violation names the one route: {error}"
                );
            }
            assert!(
                error.violations.iter().any(|violation| {
                    violation.requirement
                        == HostRequirement::Capability(HostCapability::SharedState)
                }),
                "surface `{form}` at {seam:?} must name SharedState: {error}"
            );
        }
    }

    for (form, make) in forms {
        let definition = make();
        assert_eq!(
            definition.route_id(),
            SHARED_STATE_ROUTE_ID,
            "surface `{form}` must author the same route id"
        );
        let profile = HostProfile::native();
        // The size-only aggregate is representable through every real path, so
        // no surface trips the compile-only aggregate-split rejection. State
        // the validate-stage fact directly: native host admission passes.
        camel_core::host_profile::validate_route_capabilities(
            &definition,
            &profile,
            &camel_core::NoExtensions,
        )
        .unwrap_or_else(|error| {
            panic!("surface `{form}` must pass native host admission: {error}")
        });

        for seam in SEAMS {
            match admit(profile.clone(), seam, make).await {
                Ok(()) => {}
                Err(CamelError::HostCapability(error)) => panic!(
                    "surface `{form}` at {seam:?} produced a host-capability error on native: {error:?}"
                ),
                Err(error) => {
                    // The `Swap` seam compiles the route and then requires an
                    // active route to replace. These fixtures register none, so
                    // its only native failure is that existing swap
                    // precondition — never a host verdict, never a compile
                    // rejection of the route itself. Only the dry-compile seam
                    // can report it.
                    assert!(
                        matches!(seam, Seam::ReloadDryCompile)
                            && matches!(
                                &error,
                                CamelError::RouteError(message)
                                    if message == "Route 'aggregate-shared-state' not found"
                            ),
                        "surface `{form}` at {seam:?} failed for an unexpected reason: {error:?}"
                    );
                }
            }
        }
    }
}

/// A producer `http` and a consumer `http` are separate axes: allowing the
/// consumer scheme leaves exactly one violation, the producer one, at the
/// `to` step, with no capability violation at all.
#[tokio::test]
async fn scheme_separation() {
    const SCHEME_YAML: &str = r#"
routes:
  - id: scheme-separation
    from: http://in
    steps:
      - to: http://out
"#;

    let definition = one_route(parse_yaml(SCHEME_YAML).expect("the scheme fixture parses"));
    let (ctx, _handle) = build_profiled(restricted_http_consumer()).await;
    let error = ctx
        .add_route_definition(definition)
        .await
        .expect_err("the producer scheme is not among the configured components");

    let CamelError::HostCapability(error) = error else {
        panic!("scheme admission must surface the typed variant, got {error:?}");
    };
    assert_eq!(error.profile, "t", "{error}");
    assert_eq!(
        error.violations.len(),
        1,
        "exactly one violation: the producer scheme: {error}"
    );
    let violation = &error.violations[0];
    assert_eq!(violation.route_id, "scheme-separation");
    assert_eq!(
        violation.requirement,
        HostRequirement::Component("http".to_string())
    );
    assert_eq!(violation.kind, Unavailability::NotConfigured);
    assert_eq!(violation.location, "steps[0].to");
    assert!(
        !error
            .violations
            .iter()
            .any(|violation| matches!(violation.requirement, HostRequirement::Capability(_))),
        "no capability violation belongs on the scheme axis: {error}"
    );
}

/// A declarative literal lowering and the builder's classified lowering are
/// both admitted by a profile that provides no capability, and each keeps its
/// own lowered step type: the verdict is the parity fact, never one surface's
/// type standing in for the other's.
#[tokio::test]
async fn literal_lowering_accepted() {
    const SET_BODY_YAML: &str = r#"
routes:
  - id: set-body-literal
    from: direct://in
    steps:
      - set_body: hello
"#;

    let yaml_route = one_route(parse_yaml(SET_BODY_YAML).expect("the set_body fixture parses"));
    let yaml_step = yaml_route.steps()[0].clone();
    let (ctx, _handle) = build_profiled(restricted_t()).await;
    ctx.add_route_definition(yaml_route)
        .await
        .expect("a declarative set_body literal passes host admission");

    let BuilderStep::DeclarativeSetBody { value } = yaml_step else {
        panic!("the YAML set_body must stay a declarative carrier, got: {yaml_step:?}");
    };
    assert!(
        matches!(&value, ValueSourceDef::Literal(literal) if literal == "hello"),
        "the YAML set_body must carry the walked literal value, got: {value:?}"
    );

    let builder_route = RouteBuilder::from("direct://in")
        .route_id("set-body-literal")
        .set_body("hello")
        .build()
        .expect("the builder route builds");
    let builder_step = builder_route.steps()[0].clone();
    let (ctx, _handle) = build_profiled(restricted_t()).await;
    ctx.add_route_definition(builder_route)
        .await
        .expect("a classified builder set_body passes host admission");

    assert!(
        matches!(&builder_step, BuilderStep::Classified(_)),
        "the builder set_body must lower to a classified processor, got: {builder_step:?}"
    );
}

// ──────────────────── splitter claim and enrichment roles ────────────────────

/// The programmatic `Split` walker arm reads the `SplitterConfig` bound claim
/// instead of assuming every split expression is a closure: a built-in
/// splitter is classified and admitted on a profile that provides nothing,
/// while a closure expression stays unclassified and is rejected as such.
#[tokio::test]
async fn splitter_bound_claim_reaches_the_checker() {
    let claimed = RouteBuilder::from("direct://in")
        .route_id("split-body-lines")
        .split(SplitterConfig::body_lines())
        .end_split()
        .build()
        .expect("the claimed splitter route builds");
    match claimed.steps() {
        [BuilderStep::Split { config, .. }] => assert_eq!(
            config.expression_requirements(),
            &HostRequirements::none(),
            "the built-in splitter must reach the walk with its `none` claim"
        ),
        other => panic!("the builder split must lower to a `Split` step, got: {other:?}"),
    }
    camel_core::host_profile::validate_route_capabilities(
        &claimed,
        &restricted_t(),
        &camel_core::NoExtensions,
    )
    .expect("a classified split expression passes host admission");
    let (ctx, _handle) = build_profiled(restricted_t()).await;
    ctx.add_route_definition(claimed)
        .await
        .expect("a classified split expression is admitted on the registration seam");

    let closure = RouteBuilder::from("direct://in")
        .route_id("split-closure")
        .split(SplitterConfig::new(SplitSource::Sync(Arc::new(
            |_exchange: &Exchange| Ok(Vec::new()),
        ))))
        .end_split()
        .build()
        .expect("the closure splitter route builds");
    let error = camel_core::host_profile::validate_route_capabilities(
        &closure,
        &restricted_t(),
        &camel_core::NoExtensions,
    )
    .expect_err("an expression nobody classified is rejected on a restricted profile");
    assert_eq!(error.violations.len(), 1, "{error}");
    let violation = &error.violations[0];
    assert_eq!(violation.route_id, "split-closure");
    assert_eq!(violation.location, "steps[0].split");
    assert_eq!(
        violation.requirement,
        HostRequirement::Unclassified("split expression closure".to_string()),
        "{error}"
    );
    assert_eq!(violation.kind, Unavailability::NotConfigured);
}

/// A producer `http` and a consumer `http` are separate axes for enrichment
/// too: an `enrich` resource is refused where no producer scheme is configured,
/// and a `poll_enrich` resource is admitted on the scheme axis where the
/// consumer scheme is configured.
#[tokio::test]
async fn enrich_producer_list_poll_enrich_consumer_list() {
    let enrich = RouteBuilder::from("direct://in")
        .route_id("enrich-producer")
        .enrich("http://resource/output")
        .build()
        .expect("the enrich route builds");
    let error = camel_core::host_profile::validate_route_capabilities(
        &enrich,
        &restricted_t(),
        &camel_core::NoExtensions,
    )
    .expect_err("an enrich resource is a producer and no producer scheme is configured");
    assert_eq!(error.violations.len(), 1, "{error}");
    let violation = &error.violations[0];
    assert_eq!(violation.route_id, "enrich-producer");
    assert_eq!(violation.location, "steps[0].enrich");
    assert_eq!(
        violation.requirement,
        HostRequirement::Component("http".to_string())
    );
    assert_eq!(violation.kind, Unavailability::NotConfigured);

    let poll = RouteBuilder::from("http://in")
        .route_id("poll-enrich-consumer")
        .poll_enrich("http://resource/poll", 1_000)
        .build()
        .expect("the poll_enrich route builds");
    let error = camel_core::host_profile::validate_route_capabilities(
        &poll,
        &restricted_http_consumer(),
        &camel_core::NoExtensions,
    )
    .expect_err("the poll timeout needs AsyncSleep, which this profile does not provide");
    assert_eq!(
        error.violations.len(),
        1,
        "the poll timeout is the ONLY violation: the consumer scheme is configured, so the \
         scheme axis is clean: {error}"
    );
    assert!(
        !error.violations.iter().any(
            |violation| violation.requirement == HostRequirement::Component("http".to_string())
        ),
        "the consumer scheme is configured, so the scheme axis is clean: {error}"
    );
    assert!(
        error.violations.iter().any(|violation| {
            violation.location == "steps[0].poll_enrich"
                && violation.requirement == HostRequirement::Capability(HostCapability::AsyncSleep)
        }),
        "the only violation is the poll timeout: {error}"
    );
}

/// The producer-only direction: configuring `http` as a producer does not make
/// it a configured consumer, so a `poll_enrich` resource is still rejected on
/// the consumer axis.
#[tokio::test]
async fn poll_enrich_rejected_on_producer_only_profile() {
    let poll = RouteBuilder::from("direct://in")
        .route_id("poll-enrich-producer-only")
        .poll_enrich("http://resource/poll", 1_000)
        .build()
        .expect("the poll_enrich route builds");

    let error = camel_core::host_profile::validate_route_capabilities(
        &poll,
        &restricted_producer_only_http(),
        &camel_core::NoExtensions,
    )
    .expect_err("a producer scheme list does not admit a polling consumer");
    let violation = error
        .violations
        .iter()
        .find(|violation| violation.location == "steps[0].poll_enrich")
        .unwrap_or_else(|| panic!("no poll-resource violation: {error}"));
    assert_eq!(
        violation.requirement,
        HostRequirement::Component("http".to_string())
    );
    assert_eq!(violation.kind, Unavailability::NotConfigured);
    assert!(
        violation.reason.contains("consumers"),
        "the poll resource is judged on the consumer axis: {error}"
    );
}

/// A plain `enrich` is a producer call, not a wait: a profile that allows the
/// producer scheme admits it without providing `AsyncSleep`.
#[tokio::test]
async fn enrich_with_producer_scheme_passes_without_timer_permission() {
    let profile = restricted_producer_http();
    assert!(
        profile.availability(HostCapability::AsyncSleep).is_err(),
        "the fixture profile must not provide AsyncSleep"
    );
    let enrich = RouteBuilder::from("direct://in")
        .route_id("enrich-no-timer")
        .enrich("http://resource/output")
        .build()
        .expect("the enrich route builds");

    camel_core::host_profile::validate_route_capabilities(
        &enrich,
        &profile,
        &camel_core::NoExtensions,
    )
    .expect("enrich claims no timer, so the missing AsyncSleep is not a violation");
}

/// The poll timeout is a capability claim on its own: with `AsyncSleep`
/// unprovided, a `poll_enrich` whose timeout is omitted still needs it, while a
/// plain `enrich` claims nothing.
#[tokio::test]
async fn poll_enrich_default_timeout_needs_async_sleep_enrich_does_not() {
    let profile = restricted_http_both_axes();
    let enrich = RouteBuilder::from("http://in")
        .route_id("enrich-no-timer-claim")
        .enrich("http://resource/output")
        .build()
        .expect("the enrich route builds");
    camel_core::host_profile::validate_route_capabilities(
        &enrich,
        &profile,
        &camel_core::NoExtensions,
    )
    .expect("enrich never claims AsyncSleep, even with no timeout configured");

    let poll = RouteDefinition::new(
        "http://in",
        vec![BuilderStep::PollEnrich {
            uri: "http://resource/poll".to_string(),
            strategy: None,
            timeout_ms: None,
        }],
    )
    .with_route_id("poll-enrich-default-timeout");
    let error = camel_core::host_profile::validate_route_capabilities(
        &poll,
        &profile,
        &camel_core::NoExtensions,
    )
    .expect_err("the effective default timeout is still a wait");
    assert_eq!(error.violations.len(), 1, "{error}");
    let violation = &error.violations[0];
    assert_eq!(violation.route_id, "poll-enrich-default-timeout");
    assert_eq!(violation.location, "steps[0].poll_enrich");
    assert_eq!(
        violation.requirement,
        HostRequirement::Capability(HostCapability::AsyncSleep)
    );
    assert_eq!(violation.kind, Unavailability::NotConfigured);
}

/// A typo'd enrichment strategy is a lowering configuration error, not a host
/// verdict: host admission passes and compilation reports the existing
/// [`CamelError::ProcessorError`].
#[tokio::test]
async fn unknown_enrich_strategy_is_a_configuration_error_not_host_capability() {
    let profile = restricted_producer_mock();
    let route = RouteDefinition::new(
        "direct://in",
        vec![BuilderStep::Enrich {
            uri: "mock:enrich".to_string(),
            strategy: Some("useEnrichedBoddy".to_string()),
            timeout_ms: None,
        }],
    )
    .with_route_id("enrich-typo-strategy");
    camel_core::host_profile::validate_route_capabilities(
        &route,
        &profile,
        &camel_core::NoExtensions,
    )
    .expect("the typo is not a host-capability question");

    let (mut ctx, handle) = build_profiled(profile).await;
    ctx.register_component(MockComponent::new());
    let error = handle
        .compile_route_definition(route)
        .await
        .expect_err("the lowering rejects an unknown enrichment strategy");
    assert!(
        !matches!(error, CamelError::HostCapability(_)),
        "a configuration error must stay out of the host verdict: {error:?}"
    );
    assert!(
        matches!(
            &error,
            CamelError::ProcessorError(message) if message.contains("unknown EnrichmentStrategy")
        ),
        "unexpected error: {error:?}"
    );
}

/// The canonical v2 path keeps its own rejections: a route-local error handler
/// and a classified step are still refused by the existing errors, never by a
/// host-capability verdict.
#[tokio::test]
async fn unchanged_canonical_rejections() {
    const ERROR_HANDLER_YAML: &str = r#"
routes:
  - id: route-local-error-handler
    from: direct://in
    error_handler:
      dead_letter_channel: log:dlc
    steps:
      - log: hello
"#;

    let error = camel_dsl::parse_yaml_to_canonical(ERROR_HANDLER_YAML, false)
        .expect_err("canonical v2 cannot represent a route-local error handler");
    assert!(
        !matches!(error, CamelError::HostCapability(_)),
        "the error-handler rejection is a canonical-contract error, not a host verdict: {error:?}"
    );
    assert!(
        matches!(
            &error,
            CamelError::RouteError(message)
                if message.contains("routes with error_handler cannot use the canonical/hot-reload path")
        ),
        "unexpected error: {error:?}"
    );

    let builder = RouteBuilder::from("direct://in")
        .route_id("classified-canonical")
        .process_classified(
            BoxProcessor::from_fn(|exchange: Exchange| async move { Ok(exchange) }),
            HostRequirements::none(),
        );
    let error = builder
        .build_canonical()
        .expect_err("canonical v2 must reject a classified step");
    assert!(
        !matches!(error, CamelError::HostCapability(_)),
        "the classified-step rejection is a canonical-contract error, not a host verdict: {error:?}"
    );
    assert!(
        matches!(
            &error,
            CamelError::RouteError(message)
                if message.contains("canonical v2 does not support step `processor`")
        ),
        "unexpected error: {error:?}"
    );
}

// ───────────────── DSL-side binding fixtures (task 3b.6) ─────────────────

/// `direct` ingress and consumer `http`, with the clock and per-instance state
/// provided: the profile the circuit-breaker fallback fixture is judged on, so
/// the only unprovided capability left is the fallback's own poll timeout.
fn restricted_breaker_host() -> HostProfile {
    HostProfile::restricted("t")
        .with_consumer_schemes(["direct", "http"])
        .provides(HostCapability::MonotonicClock)
        .provides(HostCapability::InstanceLocalState)
        .into()
}

/// `direct` ingress and producer `mock`, no host capability: the profile a
/// pure route-local error handler (a DLC and no policies) is admitted on.
fn restricted_direct_mock() -> HostProfile {
    HostProfile::restricted("t")
        .with_consumer_schemes(["direct"])
        .with_component_schemes(["mock"])
        .into()
}

/// The single violation a one-claim rejection must report.
fn only_violation(error: &HostCapabilityError) -> &HostCapabilityViolation {
    assert_eq!(
        error.violations.len(),
        1,
        "exactly one violation expected: {error}"
    );
    &error.violations[0]
}

/// A declarative circuit-breaker fallback whose step needs an unprovided
/// capability is reported twice: at the walked fallback location and at the
/// route's extension-point declaration, which the DSL's reset-then-union fold
/// filled with the fallback's own claim.
#[tokio::test]
async fn dsl_breaker_fallback_claim_reaches_the_check() {
    const BREAKER_FALLBACK_YAML: &str = r#"
routes:
  - id: breaker-fallback-claim
    from: direct://in
    circuit_breaker:
      failure_threshold: 3
      open_duration_ms: 60000
      fallback:
        - poll_enrich:
            uri: http://resource/poll
            timeout: 500
"#;

    let route =
        one_route(parse_yaml(BREAKER_FALLBACK_YAML).expect("the breaker fallback fixture parses"));
    let profile = restricted_breaker_host();
    assert!(
        profile.availability(HostCapability::AsyncSleep).is_err(),
        "the fixture profile must not provide AsyncSleep"
    );

    let error =
        camel_core::host_profile::validate_route_capabilities(&route, &profile, &NoExtensions)
            .expect_err("the fallback poll timeout is an unprovided capability");
    assert_eq!(
        error.violations.len(),
        2,
        "the walked claim and the declared claim, once each: {error}"
    );
    for violation in &error.violations {
        assert_eq!(
            violation.route_id, "breaker-fallback-claim",
            "every violation names the one route: {error}"
        );
        assert_eq!(
            violation.requirement,
            HostRequirement::Capability(HostCapability::AsyncSleep),
            "{error}"
        );
        assert_eq!(violation.kind, Unavailability::NotConfigured, "{error}");
    }
    let walked = error
        .violations
        .iter()
        .find(|violation| violation.location == "circuit_breaker.fallback[0].poll_enrich")
        .unwrap_or_else(|| panic!("no violation at the walked fallback step: {error}"));
    assert_eq!(walked.needed_for, "poll timeout");
    let declared = error
        .violations
        .iter()
        .find(|violation| violation.location == "extensions.extension_points")
        .unwrap_or_else(|| {
            panic!("the DSL's reset-then-union fold must declare the fallback claim: {error}")
        });
    assert_eq!(
        declared.needed_for,
        "error-handler, circuit-breaker and security extension points"
    );
}

/// A language entry is judged by the declaration stored with it, never by its
/// spelling: a custom `jsonpath` registered to need `BlockingExecution` is
/// rejected where the capability is absent and admitted where it is provided,
/// a plain registration is unclassified, and an absent name is unknown. The
/// engine keeps its own rules: `simple` reads the wall clock only for an actual
/// `date:` function.
#[tokio::test]
async fn custom_language_declaration() {
    let base = CamelContext::builder()
        .build()
        .await
        .expect("build the base context");
    let simple = base
        .resolve_language("simple")
        .expect("the base context registers the simple language");

    // One explicit language table per leg: an engine `simple` entry plus, when
    // the leg needs one, a `jsonpath` entry this fixture registered itself. A
    // supplied table is used as-is, so "explicit" means exactly that.
    let build = |profile: HostProfile, jsonpath: Option<LanguageEntry>| {
        let simple = Arc::clone(&simple);
        async move {
            let mut table: HashMap<String, LanguageEntry> = HashMap::new();
            table.insert(
                "simple".to_string(),
                LanguageEntry::engine(simple, EngineLanguageKind::Simple),
            );
            if let Some(entry) = jsonpath {
                table.insert("jsonpath".to_string(), entry);
            }
            let registry: SharedLanguageRegistry = Arc::new(std::sync::Mutex::new(table));
            let mut ctx = CamelContext::builder()
                .host_profile(profile)
                .languages(registry)
                .build()
                .await
                .expect("build the explicit-language context");
            ctx.register_component(DirectComponent::new());
            ctx
        }
    };
    let route = |route_id: &str, language: &str, source: &str| {
        RouteDefinition::new(
            format!("direct://{route_id}"),
            vec![BuilderStep::DeclarativeSetBody {
                value: ValueSourceDef::Expression(LanguageExpressionDef {
                    language: language.to_string(),
                    source: source.to_string(),
                }),
            }],
        )
        .with_route_id(route_id)
    };

    // Setup guard: the fixture registry carries no jsonpath built-in, so the
    // fixture's own entry is what admission reads. Feature unification that
    // installs the built-in must fail this fixture loudly, never silently.
    let absent = build(restricted_t(), None).await;
    assert_eq!(
        absent.resolve(ExtensionKind::Language, "jsonpath"),
        ResolvedExtension::Unresolved,
        "the fixture registry must not carry the jsonpath built-in"
    );
    assert_eq!(
        absent.resolve(ExtensionKind::Language, "simple"),
        ResolvedExtension::EngineBuiltIn(EngineLanguage::Simple),
        "the engine entry keeps its engine origin"
    );

    // Absent name: the spelling alone grants nothing.
    let error = absent
        .add_route_definition(route("language-absent", "jsonpath", "$.items"))
        .await
        .expect_err("an absent language name is unclassified");
    let CamelError::HostCapability(error) = error else {
        panic!("the absent name must surface the typed host-capability variant: {error:?}");
    };
    let violation = only_violation(&error);
    assert_eq!(violation.location, "steps[0].set");
    assert_eq!(
        violation.requirement,
        HostRequirement::Unclassified("language 'jsonpath'".to_string())
    );
    assert_eq!(violation.kind, Unavailability::NotConfigured);

    // A custom implementation under the built-in `jsonpath` spelling, declared
    // to need BlockingExecution — a declaration the built-in jsonpath rule
    // (which needs nothing) could never produce. The declaration, not the
    // spelling, is what admission reads.
    let blocking = HostCapability::BlockingExecution;
    let custom = || {
        LanguageEntry::new(
            Arc::clone(&simple),
            LanguageOrigin::Registered,
            HostRequirements::of([blocking]),
        )
    };
    let denied = build(restricted_t(), Some(custom())).await;
    let error = denied
        .add_route_definition(route("language-declared-denied", "jsonpath", "$.items"))
        .await
        .expect_err("BlockingExecution is not provided by this profile");
    let CamelError::HostCapability(error) = error else {
        panic!("the declared need must surface the typed host-capability variant: {error:?}");
    };
    let violation = only_violation(&error);
    assert_eq!(violation.location, "steps[0].set");
    assert_eq!(violation.requirement, HostRequirement::Capability(blocking));
    assert_eq!(violation.kind, Unavailability::NotConfigured);

    let providing = HostProfile::restricted("t")
        .with_consumer_schemes(["direct"])
        .provides(blocking)
        .into();
    let admitted = build(providing, Some(custom())).await;
    admitted
        .add_route_definition(route("language-declared-admitted", "jsonpath", "$.items"))
        .await
        .expect("the declared capability is provided, so the entry is admitted");

    // Plain registration records no declaration, so the same spelling becomes
    // unclassified even though the entry resolves.
    let plain = build(
        restricted_t(),
        Some(LanguageEntry::registered(Arc::clone(&simple))),
    )
    .await;
    assert_eq!(
        plain.resolve(ExtensionKind::Language, "jsonpath"),
        ResolvedExtension::Registered(HostRequirements::Unknown),
        "a plain registration resolves with an unknown declaration"
    );
    let error = plain
        .add_route_definition(route("language-plain", "jsonpath", "$.items"))
        .await
        .expect_err("an unclassified language entry is rejected on a restricted profile");
    let CamelError::HostCapability(error) = error else {
        panic!("the unclassified entry must surface the typed host-capability variant: {error:?}");
    };
    let violation = only_violation(&error);
    assert_eq!(violation.location, "steps[0].set");
    assert_eq!(
        violation.requirement,
        HostRequirement::Unclassified("language 'jsonpath'".to_string())
    );

    // The engine's classification of `simple` stays in force: a real
    // `${date:...}` call reads the wall clock, plain text with the same letters
    // does not.
    let mut engine = CamelContext::builder()
        .host_profile(restricted_t())
        .build()
        .await
        .expect("build the built-in-language context");
    engine.register_component(DirectComponent::new());
    let error = engine
        .add_route_definition(route("language-simple-date", "simple", "${date:now:yyyy}"))
        .await
        .expect_err("the date function reads the wall clock, which this profile lacks");
    let CamelError::HostCapability(error) = error else {
        panic!("the date function must surface the typed host-capability variant: {error:?}");
    };
    let violation = only_violation(&error);
    assert_eq!(violation.location, "steps[0].set");
    assert_eq!(
        violation.requirement,
        HostRequirement::Capability(HostCapability::WallClock)
    );
    engine
        .add_route_definition(route("language-simple-plain", "simple", "hello ${body}"))
        .await
        .expect("a simple expression with no date function needs no capability");
}

/// A route-local error handler authored by the DSL or vouched for by the Rust
/// builder is admitted: the handler is a pure DLC with no policy, so it is no
/// opaque extension point. Canonical v2 still refuses the route with its own
/// existing error, never a host-capability verdict.
#[tokio::test]
async fn handler_parity_admits_pure_dsl_and_builder_vouches() {
    const PURE_HANDLER_YAML: &str = r#"
routes:
  - id: route-local-handler
    from: direct://in
    error_handler:
      dead_letter_channel: mock:dlc
    steps:
      - set_body: hello
"#;
    const PURE_HANDLER_JSON: &str = r#"{
  "routes": [
    {
      "id": "route-local-handler",
      "from": "direct://in",
      "error_handler": {
        "dead_letter_channel": "mock:dlc"
      },
      "steps": [
        {
          "set_body": "hello"
        }
      ]
    }
  ]
}"#;

    let builder = RouteBuilder::from("direct://in")
        .route_id("route-local-handler")
        .set_body("hello")
        .dead_letter_channel("mock:dlc")
        .build()
        .expect("the builder route builds")
        // The builder installed the handler, so its author vouches for the
        // policy-free extension point exactly as the DSL lowering does.
        .with_extension_requirements(HostRequirements::none());

    let forms: [(&str, RouteDefinition); 3] = [
        (
            "yaml",
            one_route(parse_yaml(PURE_HANDLER_YAML).expect("the YAML handler fixture parses")),
        ),
        (
            "json",
            one_route(parse_json(PURE_HANDLER_JSON).expect("the JSON handler fixture parses")),
        ),
        ("builder", builder),
    ];
    for (form, definition) in forms {
        let handler = definition
            .error_handler_config()
            .unwrap_or_else(|| panic!("surface `{form}` must carry the route-local handler"));
        assert!(
            handler.policies.is_empty(),
            "surface `{form}` must author the pure handler the fixture admits"
        );
        let mut ctx = CamelContext::builder()
            .host_profile(restricted_direct_mock())
            .build()
            .await
            .expect("build the handler fixture context");
        ctx.register_component(DirectComponent::new());
        ctx.register_component(MockComponent::new());
        ctx.add_route_definition(definition)
            .await
            .unwrap_or_else(|error| {
                panic!("surface `{form}` must be admitted with no host verdict: {error}")
            });
    }

    // Canonical v2 keeps its own rejection: the error-handler limitation is a
    // canonical-contract fact, not a host-capability one.
    let error = camel_dsl::parse_yaml_to_canonical(PURE_HANDLER_YAML, false)
        .expect_err("canonical v2 cannot represent a route-local error handler");
    assert!(
        !matches!(error, CamelError::HostCapability(_)),
        "the error-handler rejection is a canonical-contract error, not a host verdict: {error:?}"
    );
    assert!(
        matches!(
            &error,
            CamelError::RouteError(message)
                if message.contains("routes with error_handler cannot use the canonical/hot-reload path")
        ),
        "unexpected error: {error:?}"
    );
}

// ───────────────────────────── test doubles ─────────────────────────────

/// A stub function invoker: prepare must be reachable without a function
/// runtime; these fixtures reference no functions.
struct NoopInvoker;

impl FunctionInvokerSync for NoopInvoker {
    fn stage_pending(&self, _: FunctionDefinition, _: Option<&str>, _: u64) {}
    fn discard_staging(&self, _: u64) {}
    fn begin_reload(&self) -> u64 {
        0
    }
    fn function_refs_for_route(&self, _: &str) -> Vec<(FunctionId, Option<String>)> {
        Vec::new()
    }
    fn staged_refs_for_route(&self, _: &str, _: u64) -> Vec<(FunctionId, Option<String>)> {
        Vec::new()
    }
    fn staged_defs_for_route(&self, _: &str, _: u64) -> Vec<(FunctionDefinition, Option<String>)> {
        Vec::new()
    }
}

#[async_trait]
impl FunctionInvoker for NoopInvoker {
    async fn register(
        &self,
        _: FunctionDefinition,
        _: Option<&str>,
    ) -> Result<(), FunctionInvocationError> {
        Ok(())
    }

    async fn unregister(
        &self,
        _: &FunctionId,
        _: Option<&str>,
    ) -> Result<(), FunctionInvocationError> {
        Ok(())
    }

    async fn invoke(
        &self,
        _: &FunctionId,
        _: &Exchange,
    ) -> Result<ExchangePatch, FunctionInvocationError> {
        Ok(ExchangePatch::default())
    }

    async fn prepare_reload(
        &self,
        _: FunctionDiff,
        _: u64,
    ) -> Result<PrepareToken, FunctionInvocationError> {
        Ok(PrepareToken::default())
    }

    async fn finalize_reload(
        &self,
        _: &FunctionDiff,
        _: u64,
    ) -> Result<(), FunctionInvocationError> {
        Ok(())
    }

    async fn rollback_reload(
        &self,
        _: PrepareToken,
        _: u64,
    ) -> Result<(), FunctionInvocationError> {
        Ok(())
    }

    async fn commit_staged(&self) -> Result<(), FunctionInvocationError> {
        Ok(())
    }
}
