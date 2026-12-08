//! Route-level host-capability validation, exercised through the public API.
//!
//! Each route is built directly as a [`RouteDefinition`] (the DSL is not
//! classified yet), so these tests pin what the admission checker does to the
//! route plan itself: which needs become violations, where they are located,
//! and which ones a permissive profile may waive. The step-table unit tests
//! live next to the collector; this file is the route-level contract.

use std::time::Duration;

use camel_api::BoxProcessor;
use camel_api::ClassifiedProcessor;
use camel_api::DelayConfig;
use camel_api::HostCapability;
use camel_api::HostCapabilityError;
use camel_api::HostCapabilityViolation;
use camel_api::HostRequirement;
use camel_api::HostRequirements;
use camel_api::IdentityProcessor;
use camel_api::LanguageExpressionDef;
use camel_api::OpaqueProcessor;
use camel_api::ThrottleStrategy;
use camel_api::ThrottlerConfig;
use camel_api::Unavailability;
use camel_api::circuit_breaker::CircuitBreakerConfig;
use camel_api::declarative::ValueSourceDef;
use camel_api::error_handler::ErrorHandlerConfig;
use camel_core::BuilderStep;
use camel_core::RouteDefinition;
use camel_core::host_profile::EngineLanguage;
use camel_core::host_profile::ExtensionKind;
use camel_core::host_profile::HostProfile;
use camel_core::host_profile::NamedExtensions;
use camel_core::host_profile::NoExtensions;
use camel_core::host_profile::ResolvedExtension;
use camel_core::host_profile::validate_route_capabilities;

/// A restricted profile that allows the `direct` ingress and the `log` egress
/// and provides every host capability except those named.
fn restricted_providing_all_but(unprovided: &[HostCapability]) -> HostProfile {
    let mut profile = HostProfile::restricted("worker")
        .with_consumer_schemes(["direct"])
        .with_component_schemes(["log"]);
    for capability in HostCapability::ALL {
        if !unprovided.contains(capability) {
            profile = profile.provides(*capability);
        }
    }
    HostProfile::from(profile)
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
    // `Reject` keeps the step to its clock and its token bucket; the default
    // `Delay` strategy would add a timer this test does not assert.
    BuilderStep::Throttle {
        config: ThrottlerConfig::new(5, Duration::from_secs(1)).strategy(ThrottleStrategy::Reject),
        steps: vec![],
    }
}

fn opaque() -> BuilderStep {
    BuilderStep::Processor(OpaqueProcessor(BoxProcessor::new(IdentityProcessor)))
}

fn simple(source: &str) -> LanguageExpressionDef {
    LanguageExpressionDef {
        language: "simple".to_string(),
        source: source.to_string(),
    }
}

/// A named-extension lookup that answers exactly the given pairs and reports
/// every other name as unregistered.
#[derive(Debug)]
struct StubExtensions {
    entries: Vec<(ExtensionKind, &'static str, ResolvedExtension)>,
}

impl StubExtensions {
    fn new(entries: Vec<(ExtensionKind, &'static str, ResolvedExtension)>) -> Self {
        Self { entries }
    }
}

impl NamedExtensions for StubExtensions {
    fn resolve(&self, kind: ExtensionKind, name: &str) -> ResolvedExtension {
        self.entries
            .iter()
            .find(|(entry_kind, entry_name, _)| *entry_kind == kind && *entry_name == name)
            .map_or(ResolvedExtension::Unresolved, |(_, _, resolved)| {
                resolved.clone()
            })
    }
}

fn at<'a>(error: &'a HostCapabilityError, location: &str) -> Vec<&'a HostCapabilityViolation> {
    error
        .violations
        .iter()
        .filter(|violation| violation.location == location)
        .collect()
}

/// The requirements reported at `location`, in walk order.
fn requirements_at(error: &HostCapabilityError, location: &str) -> Vec<HostRequirement> {
    at(error, location)
        .into_iter()
        .map(|violation| violation.requirement.clone())
        .collect()
}

fn expect_rejected(result: Result<(), HostCapabilityError>) -> HostCapabilityError {
    match result {
        Ok(()) => panic!("the route was admitted; expected a host-capability rejection"),
        Err(error) => error,
    }
}

#[test]
fn restricted_rejects_unprovided_capability_and_unclassified() {
    let profile =
        HostProfile::from(HostProfile::restricted("worker").with_consumer_schemes(["direct"]));

    let error = expect_rejected(validate_route_capabilities(
        &route(vec![throttle(), opaque()]),
        &profile,
        &NoExtensions,
    ));

    assert_eq!(error.profile, "worker", "{error}");
    assert_eq!(error.violations.len(), 3, "{error}");
    for violation in &error.violations {
        assert_eq!(violation.route_id, "r", "{violation:?}");
    }

    let mut throttle_requirements = requirements_at(&error, "steps[0].throttle");
    throttle_requirements.sort_by_key(|requirement| format!("{requirement:?}"));
    assert_eq!(
        throttle_requirements,
        vec![
            HostRequirement::Capability(HostCapability::InstanceLocalState),
            HostRequirement::Capability(HostCapability::MonotonicClock),
        ],
        "a bare restricted profile provides neither the clock nor the token bucket: {error}"
    );

    let processor = at(&error, "steps[1].processor");
    assert_eq!(processor.len(), 1, "{error}");
    assert!(
        matches!(
            &processor[0].requirement,
            HostRequirement::Unclassified(what) if what.contains("pre-built processor")
        ),
        "{:?}",
        processor[0]
    );
    assert_eq!(processor[0].kind, Unavailability::NotConfigured);
}

#[test]
fn native_accepts_everything() {
    let steps = vec![
        delay(),
        throttle(),
        BuilderStep::Cache {
            repository: None,
            key: simple("${header.k}"),
            ttl: None,
            max_entry_bytes: None,
            coalesce_misses: false,
            on_miss: vec![],
        },
        BuilderStep::Bean {
            name: "svc".to_string(),
            method: "handle".to_string(),
        },
        BuilderStep::Enrich {
            uri: "http://resource".to_string(),
            strategy: Some("custom".to_string()),
            timeout_ms: Some(1_000),
        },
        BuilderStep::PollEnrich {
            uri: "mock:poll".to_string(),
            strategy: None,
            timeout_ms: None,
        },
        opaque(),
    ];

    assert_eq!(
        validate_route_capabilities(&route(steps), &HostProfile::native(), &NoExtensions),
        Ok(()),
        "native admission must never reject, whatever the route needs"
    );
}

#[test]
fn state_capabilities_are_distinct() {
    let instance_local = HostProfile::from(
        HostProfile::restricted("instance")
            .with_consumer_schemes(["direct"])
            .accepting_instance_state(),
    );
    let stub = StubExtensions::new(vec![(
        ExtensionKind::Language,
        "simple",
        ResolvedExtension::EngineBuiltIn(EngineLanguage::Simple),
    )]);

    // Per-instance counters are the promise `accepting_instance_state` makes.
    assert_eq!(
        validate_route_capabilities(
            &route(vec![BuilderStep::Sampling { period: 2 }]),
            &instance_local,
            &stub,
        ),
        Ok(()),
        "an instance-local profile admits a per-instance sample counter"
    );

    // Shared state is a different promise: the same profile rejects a cache.
    let error = expect_rejected(validate_route_capabilities(
        &route(vec![BuilderStep::Cache {
            repository: None,
            key: simple("${header.k}"),
            ttl: None,
            max_entry_bytes: None,
            coalesce_misses: false,
            on_miss: vec![],
        }]),
        &instance_local,
        &stub,
    ));
    assert!(
        requirements_at(&error, "steps[0].cache")
            .contains(&HostRequirement::Capability(HostCapability::SharedState)),
        "the cache repository is shared, not instance-local: {error}"
    );

    // Durable state is a third promise: a step that declares it is rejected
    // through the same route-level check, and the profile itself reports it
    // unavailable.
    let error = expect_rejected(validate_route_capabilities(
        &route(vec![BuilderStep::Classified(ClassifiedProcessor::new(
            BoxProcessor::new(IdentityProcessor),
            HostRequirements::of([HostCapability::DurableState]),
        ))]),
        &instance_local,
        &stub,
    ));
    assert_eq!(
        requirements_at(&error, "steps[0].processor"),
        vec![HostRequirement::Capability(HostCapability::DurableState)],
        "a declared durable-state need is rejected, not waived: {error}"
    );
    assert!(
        instance_local
            .availability(HostCapability::DurableState)
            .is_err(),
        "accepting instance-local state must not grant durable state"
    );
    assert!(
        instance_local
            .availability(HostCapability::InstanceLocalState)
            .is_ok()
    );
}

#[test]
fn enrich_needs_producer_scheme_poll_enrich_consumer_scheme() {
    // Everything but the timer: an enrich must not claim one even with a
    // configured `timeout_ms`, because the main loop discards it.
    let profile = restricted_providing_all_but(&[HostCapability::AsyncSleep]);

    let enrich = expect_rejected(validate_route_capabilities(
        &route(vec![BuilderStep::Enrich {
            uri: "http://resource".to_string(),
            strategy: Some("custom".to_string()),
            timeout_ms: Some(1_000),
        }]),
        &profile,
        &NoExtensions,
    ));
    assert_eq!(enrich.violations.len(), 1, "{enrich}");
    assert_eq!(
        enrich.violations[0].requirement,
        HostRequirement::Component("http".to_string()),
        "enrich targets a producer scheme: {enrich}"
    );

    // A pollEnrich opens a polling consumer and waits for its timeout, so it
    // needs the consumer scheme and a timer.
    let poll = expect_rejected(validate_route_capabilities(
        &route(vec![BuilderStep::PollEnrich {
            uri: "mock:poll".to_string(),
            strategy: None,
            timeout_ms: None,
        }]),
        &profile,
        &NoExtensions,
    ));
    assert_eq!(poll.violations.len(), 2, "{poll}");
    assert!(
        requirements_at(&poll, "steps[0].poll_enrich")
            .contains(&HostRequirement::Component("mock".to_string())),
        "{poll}"
    );
    assert!(
        requirements_at(&poll, "steps[0].poll_enrich")
            .contains(&HostRequirement::Capability(HostCapability::AsyncSleep)),
        "{poll}"
    );
}

#[test]
fn accepting_unclassified_waives_only_unknown() {
    let lenient = HostProfile::from(
        HostProfile::restricted("lenient")
            .with_consumer_schemes(["direct"])
            .accepting_unclassified(),
    );

    // The opaque processor is waived; the known unmet capability is not, and
    // no other violation is invented.
    let error = expect_rejected(validate_route_capabilities(
        &route(vec![opaque(), delay()]),
        &lenient,
        &NoExtensions,
    ));
    assert_eq!(error.violations.len(), 1, "{error}");
    assert_eq!(error.violations[0].location, "steps[1].delay");
    assert_eq!(
        error.violations[0].requirement,
        HostRequirement::Capability(HostCapability::AsyncSleep)
    );
    assert_eq!(error.violations[0].kind, Unavailability::NotConfigured);
}

#[test]
fn language_table_pinned() {
    let stub = StubExtensions::new(vec![
        (
            ExtensionKind::Language,
            "simple",
            ResolvedExtension::EngineBuiltIn(EngineLanguage::Simple),
        ),
        (
            ExtensionKind::Language,
            "rhai",
            ResolvedExtension::EngineBuiltIn(EngineLanguage::Rhai),
        ),
    ]);
    let profile = restricted_providing_all_but(&[
        HostCapability::WallClock,
        HostCapability::BlockingExecution,
    ]);

    let error = expect_rejected(validate_route_capabilities(
        &route(vec![
            BuilderStep::DeclarativeSetBody {
                value: ValueSourceDef::Expression(simple("${date:now:yyyy}")),
            },
            BuilderStep::Script {
                language: "rhai".to_string(),
                script: "1".to_string(),
            },
        ]),
        &profile,
        &stub,
    ));

    assert_eq!(error.violations.len(), 2, "{error}");
    assert_eq!(
        requirements_at(&error, "steps[0].set"),
        vec![HostRequirement::Capability(HostCapability::WallClock)],
        "the simple date function reads the wall clock: {error}"
    );
    assert_eq!(
        requirements_at(&error, "steps[1].script"),
        vec![HostRequirement::Capability(
            HostCapability::BlockingExecution
        )],
        "rhai runs on a blocking worker: {error}"
    );
}

#[test]
fn registry_declared_bean_checked_against_availability() {
    // The bean resolves through the registry, and its registered declaration
    // is what the profile must provide: the name grants nothing.
    let stub = StubExtensions::new(vec![(
        ExtensionKind::Bean,
        "svc",
        ResolvedExtension::Registered(HostRequirements::of([HostCapability::AsyncSleep])),
    )]);
    let profile = restricted_providing_all_but(&[HostCapability::AsyncSleep]);

    let error = expect_rejected(validate_route_capabilities(
        &route(vec![BuilderStep::Bean {
            name: "svc".to_string(),
            method: "handle".to_string(),
        }]),
        &profile,
        &stub,
    ));

    assert_eq!(error.violations.len(), 1, "{error}");
    let violation = &error.violations[0];
    assert_eq!(violation.location, "steps[0].bean");
    assert_eq!(
        violation.requirement,
        HostRequirement::Capability(HostCapability::AsyncSleep)
    );
    assert_eq!(violation.kind, Unavailability::NotConfigured);
}

#[test]
fn error_handler_retry_dead_letter_and_breaker_are_walked() {
    let handler = ErrorHandlerConfig::dead_letter_channel("kafka:dlq")
        .on_exception(|_| true)
        .retry(2)
        .build();
    let profile = restricted_providing_all_but(&[
        HostCapability::AsyncSleep,
        HostCapability::MonotonicClock,
        HostCapability::InstanceLocalState,
    ]);

    let error = expect_rejected(validate_route_capabilities(
        &route(vec![BuilderStep::Stop])
            .with_error_handler(handler)
            .with_circuit_breaker(CircuitBreakerConfig::new())
            .with_circuit_breaker_fallback(vec![BuilderStep::To("mock:fallback".to_string())]),
        &profile,
        &NoExtensions,
    ));

    assert_eq!(
        requirements_at(&error, "error_handler.dead_letter_channel"),
        vec![HostRequirement::Component("kafka".to_string())],
        "the dead-letter URI is a producer endpoint: {error}"
    );
    assert_eq!(
        requirements_at(&error, "error_handler.policies[0].retry"),
        vec![HostRequirement::Capability(HostCapability::AsyncSleep)],
        "redelivery backoff waits: {error}"
    );
    assert!(
        requirements_at(&error, "circuit_breaker.circuit_breaker")
            .contains(&HostRequirement::Capability(HostCapability::MonotonicClock)),
        "the breaker measures its windows against a monotonic clock: {error}"
    );
    assert!(
        requirements_at(&error, "circuit_breaker.circuit_breaker").contains(
            &HostRequirement::Capability(HostCapability::InstanceLocalState)
        ),
        "breakers keep state per instance: {error}"
    );
    assert_eq!(
        requirements_at(&error, "circuit_breaker.fallback[0].to"),
        vec![HostRequirement::Component("mock".to_string())],
        "the fallback pipeline is walked like the route: {error}"
    );
    assert!(
        error.violations.iter().any(|violation| {
            violation.location == "extensions.extension_points"
                && matches!(violation.requirement, HostRequirement::Unclassified(_))
        }),
        "the handler policy and the pre-resolved fallback are undeclared extension points: {error}"
    );
    assert_eq!(error.violations.len(), 6, "{error}");
}
