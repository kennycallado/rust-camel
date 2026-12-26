//! Admission of `cache_peek_stale` and `resequence` routes against restricted
//! host profiles: each step's clock need is enforced at `add_route_definition`.

use std::sync::Arc;

use camel_api::{
    CamelError, HostCapability, HostRequirement, LanguageExpressionDef, ResequencePolicyConfig,
};
use camel_core::{
    BuilderStep, CamelContext, HostProfile, RouteControllerHandle, RouteDefinition,
    RuntimeExecutionAdapter,
};

fn restricted_providing(capabilities: &[HostCapability]) -> HostProfile {
    let mut profile = HostProfile::restricted("shared-state").with_consumer_schemes(["direct"]);
    for capability in capabilities {
        profile = profile.provides(*capability);
    }
    profile.into()
}

fn profile_providing_all_but(unprovided: &[HostCapability]) -> HostProfile {
    let mut profile = HostProfile::restricted("all-but-wall").with_consumer_schemes(["direct"]);
    for capability in HostCapability::ALL {
        if !unprovided.contains(capability) {
            profile = profile.provides(*capability);
        }
    }
    profile.into()
}

fn cache_peek_stale_route() -> RouteDefinition {
    RouteDefinition::new(
        "direct:swr",
        vec![BuilderStep::CachePeekStale {
            repository: Some("memory".to_string()),
            key: LanguageExpressionDef {
                language: "simple".to_string(),
                source: "swr-key".to_string(),
            },
            on_miss: camel_processor::PeekStaleMissPolicy::Stop,
        }],
    )
    .with_route_id("cache-peek-admission")
}

fn resequence_route() -> RouteDefinition {
    RouteDefinition::new(
        "direct:reseq",
        vec![BuilderStep::Resequence {
            policy_config: ResequencePolicyConfig::default(),
        }],
    )
    .with_route_id("resequence-admission")
}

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
async fn cache_peek_stale_route_rejected_without_wall_clock() {
    let profile = profile_providing_all_but(&[HostCapability::WallClock]);
    let (ctx, _handle) = build_profiled(profile).await;

    let error = ctx
        .add_route_definition(cache_peek_stale_route())
        .await
        .expect_err("route admitted despite missing WallClock for stale expiry check");
    let CamelError::HostCapability(error) = error else {
        panic!("admission must surface the typed variant, got {error:?}");
    };
    assert!(
        error.violations.iter().any(|violation| {
            violation.requirement == HostRequirement::Capability(HostCapability::WallClock)
                && violation.location == "steps[0].cache"
                && violation.needed_for == "stale-while-revalidate expiry check"
        }),
        "expected a WallClock violation for cache_peek_stale expiry check: {error}"
    );
}

#[tokio::test]
async fn cache_peek_stale_route_admitted_with_wall_clock() {
    let profile = restricted_providing(&[HostCapability::SharedState, HostCapability::WallClock]);
    let (ctx, _handle) = build_profiled(profile).await;

    ctx.add_route_definition(cache_peek_stale_route())
        .await
        .expect("cache_peek_stale route claims SharedState + WallClock");
}

#[tokio::test]
async fn resequence_route_rejected_without_monotonic_clock() {
    let profile = profile_providing_all_but(&[HostCapability::MonotonicClock]);
    let (ctx, _handle) = build_profiled(profile).await;

    let error = ctx
        .add_route_definition(resequence_route())
        .await
        .expect_err("route admitted despite missing MonotonicClock for warning rate limit");
    let CamelError::HostCapability(error) = error else {
        panic!("admission must surface the typed variant, got {error:?}");
    };
    assert!(
        error.violations.iter().any(|violation| {
            violation.requirement == HostRequirement::Capability(HostCapability::MonotonicClock)
                && violation.location == "steps[0].resequence"
                && violation.needed_for == "InOut warning rate limit"
        }),
        "expected a MonotonicClock violation for resequence warning rate limit: {error}"
    );
}

#[tokio::test]
async fn resequence_route_admitted_with_monotonic_clock() {
    let profile = restricted_providing(&[
        HostCapability::BackgroundTasks,
        HostCapability::SharedState,
        HostCapability::MonotonicClock,
    ]);
    let (ctx, _handle) = build_profiled(profile).await;

    ctx.add_route_definition(resequence_route())
        .await
        .expect("resequence route claims BackgroundTasks + SharedState + MonotonicClock");
}
