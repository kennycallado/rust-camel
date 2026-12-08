//! What host admission does with the global error handler: the host-side
//! declaration installed beside it is consulted only for routes that rely on
//! it, replacing the handler lapses the declaration, and a rejection reports
//! the route's own violations together with the inherited ones.
//!
//! Every check runs through a public surface: `CamelContext`'s setters route
//! through the controller actor (the seam a host uses),
//! `add_route_definition` crosses the registration path, and the
//! direct-compilation seam is a `with_execution_factory` capture of the
//! controller handle. Routes are built directly as [`RouteDefinition`]s:
//! camel-core cannot construct the YAML/JSON/canonical authoring forms.

use std::sync::Arc;

use camel_api::error_handler::ErrorHandlerConfig;
use camel_api::{CamelError, HostCapability, HostRequirement, HostRequirements};
use camel_core::{
    BuilderStep, CamelContext, HostProfile, RouteControllerHandle, RouteDefinition,
    RuntimeExecutionAdapter,
};

/// The profile every rejection test admits against: `direct` ingress only, no
/// host capability, no producer scheme.
fn restricted_t() -> HostProfile {
    HostProfile::restricted("t")
        .with_consumer_schemes(["direct"])
        .into()
}

/// A global handler that would fail: it is declared to need a wall clock a
/// restricted profile does not provide.
fn failing_global_declaration() -> HostRequirements {
    HostRequirements::of([HostCapability::WallClock])
}

/// A route with no handler of its own: it relies on the global one.
fn inheriting_route(route_id: &str) -> RouteDefinition {
    RouteDefinition::new("direct:in", vec![]).with_route_id(route_id)
}

/// Build a context whose execution factory captures the controller handle, so
/// a test can call the handle's public compile method — the direct-compilation
/// seam. No new API is added; the factory builds the same adapter the default
/// path builds.
async fn build_profiled(profile: HostProfile) -> (CamelContext, RouteControllerHandle) {
    let captured: Arc<std::sync::Mutex<Option<RouteControllerHandle>>> =
        Arc::new(std::sync::Mutex::new(None));
    let capture = Arc::clone(&captured);
    let ctx = CamelContext::builder()
        .host_profile(profile)
        .with_execution_factory(move |controller| {
            *capture.lock().expect("capture the controller handle") = Some(controller.clone());
            Arc::new(RuntimeExecutionAdapter::new(controller))
        })
        .build()
        .await
        .expect("build the profiled context");
    let handle = captured
        .lock()
        .expect("read the captured controller handle")
        .take()
        .expect("the execution factory runs during build");
    (ctx, handle)
}

#[tokio::test]
async fn global_carrier_consulted_only_when_relied_upon() {
    let mut ctx = CamelContext::builder()
        .host_profile(restricted_t())
        .build()
        .await
        .expect("build the profiled context");
    ctx.set_error_handler_classified(ErrorHandlerConfig::log_only(), failing_global_declaration())
        .await;

    // The route carries its own handler, so the global declaration is never
    // consulted: the failing global does not reach it.
    let own_handler = RouteDefinition::new("direct:in", vec![])
        .with_route_id("own-handler-route")
        .with_error_handler(ErrorHandlerConfig::log_only());
    ctx.add_route_definition(own_handler)
        .await
        .expect("a route with its own handler never consults the global declaration");

    // The route relies on the global handler, so its declaration applies.
    let error = ctx
        .add_route_definition(inheriting_route("inheriting-route"))
        .await
        .expect_err("the relied-upon declaration is not provided");

    let CamelError::HostCapability(error) = error else {
        panic!("registration must surface the typed variant, got {error:?}");
    };
    assert_eq!(error.profile, "t", "{error}");
    assert_eq!(error.violations.len(), 1, "{error}");
    let violation = &error.violations[0];
    assert_eq!(violation.route_id, "inheriting-route");
    assert_eq!(
        violation.requirement,
        HostRequirement::Capability(HostCapability::WallClock)
    );
    assert!(
        violation.location.starts_with("global_error_handler"),
        "an inherited violation carries the handler prefix: {violation:?}"
    );
}

#[tokio::test]
async fn set_error_handler_resets_the_declaration() {
    let mut ctx = CamelContext::builder()
        .host_profile(restricted_t())
        .build()
        .await
        .expect("build the profiled context");
    ctx.set_error_handler_classified(ErrorHandlerConfig::log_only(), HostRequirements::none())
        .await;

    ctx.add_route_definition(inheriting_route("declared-route"))
        .await
        .expect("a handler declared to need nothing admits the route");

    // Replacing the handler without a new declaration lapses the old one.
    ctx.set_error_handler(ErrorHandlerConfig::log_only()).await;

    let error = ctx
        .add_route_definition(inheriting_route("replacement-route"))
        .await
        .expect_err("the replacement handler was never classified");

    let CamelError::HostCapability(error) = error else {
        panic!("registration must surface the typed variant, got {error:?}");
    };
    assert_eq!(error.profile, "t", "{error}");
    assert_eq!(error.violations.len(), 1, "{error}");
    let violation = &error.violations[0];
    assert_eq!(violation.route_id, "replacement-route");
    assert!(
        matches!(violation.requirement, HostRequirement::Unclassified(_)),
        "the lapsed declaration is unknown: {violation:?}"
    );
    assert!(
        violation.location.starts_with("global_error_handler"),
        "an inherited violation carries the handler prefix: {violation:?}"
    );
}

#[tokio::test]
async fn classified_inert_global_passes() {
    let mut ctx = CamelContext::builder()
        .host_profile(restricted_t())
        .build()
        .await
        .expect("build the profiled context");
    ctx.set_error_handler_classified(ErrorHandlerConfig::log_only(), HostRequirements::none())
        .await;

    ctx.add_route_definition(inheriting_route("inert-route"))
        .await
        .expect("a classified global handler that needs nothing admits an inheriting route");
}

/// The route both seams reject: its `to` scheme is not configured and it
/// relies on a global handler declared to need an unprovided wall clock.
fn local_and_inherited_route() -> RouteDefinition {
    RouteDefinition::new("direct:in", vec![BuilderStep::To("log:out".to_string())])
        .with_route_id("carrier-route")
}

/// One rejection, two violations, distinct locations: the route's own and the
/// inherited handler's.
fn assert_local_and_inherited(error: &CamelError) {
    let CamelError::HostCapability(error) = error else {
        panic!("admission must surface the typed variant, got {error:?}");
    };
    assert_eq!(error.profile, "t", "{error}");
    assert_eq!(error.violations.len(), 2, "{error}");

    let local = error
        .violations
        .iter()
        .find(|violation| violation.location == "steps[0].to")
        .unwrap_or_else(|| panic!("no local violation: {error}"));
    assert_eq!(local.route_id, "carrier-route");
    assert_eq!(
        local.requirement,
        HostRequirement::Component("log".to_string())
    );

    let inherited = error
        .violations
        .iter()
        .find(|violation| violation.location.starts_with("global_error_handler"))
        .unwrap_or_else(|| panic!("no inherited violation: {error}"));
    assert_eq!(inherited.route_id, "carrier-route");
    assert_eq!(
        inherited.requirement,
        HostRequirement::Capability(HostCapability::WallClock)
    );

    assert_ne!(
        local.location, inherited.location,
        "each violation keeps its own location"
    );
}

#[tokio::test]
async fn one_rejection_reports_local_and_inherited_violations() {
    let (ctx, handle) = build_profiled(restricted_t()).await;
    let mut ctx = ctx;
    ctx.set_error_handler_classified(ErrorHandlerConfig::log_only(), failing_global_declaration())
        .await;

    // Registration seam: the managed build.
    let registration = ctx
        .add_route_definition(local_and_inherited_route())
        .await
        .expect_err("the route's own scheme and the inherited declaration both fail");
    assert_local_and_inherited(&registration);

    // Direct-compilation seam: the compile-only path.
    let compilation = handle
        .compile_route_definition(local_and_inherited_route())
        .await
        .expect_err("the compile-only path must report the same combined rejection");
    assert_local_and_inherited(&compilation);
}
