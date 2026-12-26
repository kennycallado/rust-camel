//! Admission of `transacted`, `aggregate` and `wire_tap` routes against
//! restricted host profiles: each newly declared capability is enforced at
//! `add_route_definition`.

use std::sync::Arc;
use std::time::Duration;

use camel_api::{CamelError, HostCapability, HostRequirement};
use camel_core::{
    BuilderStep, CamelContext, HostProfile, RouteControllerHandle, RouteDefinition,
    RuntimeExecutionAdapter,
};

fn restricted_providing(capabilities: &[HostCapability]) -> HostProfile {
    let mut profile = HostProfile::restricted("exact-set").with_consumer_schemes(["direct"]);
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

fn profile_providing_all_but_with_components(
    unprovided: &[HostCapability],
    component_schemes: &[&str],
) -> HostProfile {
    let mut profile = HostProfile::restricted("all-but-wall")
        .with_consumer_schemes(["direct"])
        .with_component_schemes(component_schemes.iter().copied());
    for capability in HostCapability::ALL {
        if !unprovided.contains(capability) {
            profile = profile.provides(*capability);
        }
    }
    profile.into()
}

fn restricted_providing_with_components(
    capabilities: &[HostCapability],
    component_schemes: &[&str],
) -> HostProfile {
    let mut profile = HostProfile::restricted("exact-set")
        .with_consumer_schemes(["direct"])
        .with_component_schemes(component_schemes.iter().copied());
    for capability in capabilities {
        profile = profile.provides(*capability);
    }
    profile.into()
}

/// Test-only manager for the transacted walk seam: registration resolves the
/// manager by name, but the load walk never opens a session.
struct WalkSeamManager {
    datasource: &'static str,
}

impl camel_api::transaction::TransactionManager for WalkSeamManager {
    fn datasource(&self) -> &str {
        self.datasource
    }

    fn open_session(&self) -> camel_api::transaction::OpenSessionFuture<'_> {
        panic!("the load walk must never open a transaction session");
    }

    fn acquire_deadline(&self) -> Duration {
        Duration::from_secs(1)
    }
}

/// Datasource catalog supplying the PostgreSQL URL the transacted walk's
/// dialect stage needs. It serves no pool; the walk never opens a session or
/// connection.
struct PostgresUrlCatalog;

impl camel_api::datasource::DatasourceCatalog for PostgresUrlCatalog {
    fn get_config(&self, name: &str) -> Option<camel_api::datasource::DatasourceConfig> {
        (name == "pg").then(|| camel_api::datasource::DatasourceConfig {
            db_url: "postgres://localhost/pg".to_string(),
            provider: Some("sqlx".to_string()),
            max_connections: Some(5),
            min_connections: Some(1),
            idle_timeout_secs: None,
            max_lifetime_secs: None,
            ssl_mode: None,
            ssl_root_cert: None,
            ssl_cert: None,
            ssl_key: None,
            extra: std::collections::HashMap::new(),
        })
    }

    fn get_pool<'a>(&'a self, _name: &'a str) -> camel_api::datasource::GetPoolFuture<'a> {
        Box::pin(async { Err(CamelError::Config("test catalog serves no pool".into())) })
    }

    fn register_factory(
        &self,
        _kind: &str,
        _factory: Arc<dyn camel_api::datasource::PoolFactory>,
    ) -> Result<(), CamelError> {
        Ok(())
    }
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

async fn build_transacted_profiled(profile: HostProfile) -> (CamelContext, RouteControllerHandle) {
    let (ctx, handle) = build_profiled(profile).await;
    let manager: Arc<dyn camel_api::transaction::TransactionManager> =
        Arc::new(WalkSeamManager { datasource: "pg" });
    ctx.register_transaction_manager("pg", manager)
        .expect("register pg transaction manager");
    ctx.install_datasource_catalog(Arc::new(PostgresUrlCatalog))
        .expect("install postgres datasource catalog");
    (ctx, handle)
}

fn transacted_route() -> RouteDefinition {
    RouteDefinition::new(
        "direct:tx",
        vec![BuilderStep::Transacted {
            datasource: "pg".to_string(),
            steps: vec![],
        }],
    )
    .with_route_id("transacted-admission")
}

fn aggregate_route() -> RouteDefinition {
    let config = camel_api::AggregatorConfig::correlate_by("orderId")
        .complete_when_size(1)
        .build()
        .expect("valid aggregator config");
    RouteDefinition::new("direct:agg", vec![BuilderStep::Aggregate { config }])
        .with_route_id("aggregate-admission")
}

fn wire_tap_route() -> RouteDefinition {
    RouteDefinition::new(
        "direct:wt",
        vec![BuilderStep::WireTap {
            uri: "mock:tap".to_string(),
        }],
    )
    .with_route_id("wire-tap-admission")
}

#[tokio::test]
async fn transacted_route_rejected_without_monotonic_clock() {
    let profile = profile_providing_all_but(&[HostCapability::MonotonicClock]);
    let (ctx, _handle) = build_transacted_profiled(profile).await;

    let error = ctx
        .add_route_definition(transacted_route())
        .await
        .expect_err("route admitted despite missing MonotonicClock for block/open deadline clock");
    let CamelError::HostCapability(error) = error else {
        panic!("admission must surface the typed variant, got {error:?}");
    };
    assert!(
        error.violations.iter().any(|violation| {
            violation.requirement == HostRequirement::Capability(HostCapability::MonotonicClock)
                && violation.location == "steps[0].transacted"
                && violation.needed_for == "block/open deadline clock"
        }),
        "expected a MonotonicClock violation for transacted block/open deadline clock: {error}"
    );
}

#[tokio::test]
async fn transacted_route_rejected_without_async_sleep() {
    let profile = profile_providing_all_but(&[HostCapability::AsyncSleep]);
    let (ctx, _handle) = build_transacted_profiled(profile).await;

    let error = ctx
        .add_route_definition(transacted_route())
        .await
        .expect_err("route admitted despite missing AsyncSleep for block/open deadline sleep");
    let CamelError::HostCapability(error) = error else {
        panic!("admission must surface the typed variant, got {error:?}");
    };
    assert!(
        error.violations.iter().any(|violation| {
            violation.requirement == HostRequirement::Capability(HostCapability::AsyncSleep)
                && violation.location == "steps[0].transacted"
                && violation.needed_for == "block/open deadline sleep"
        }),
        "expected an AsyncSleep violation for transacted block/open deadline sleep: {error}"
    );
}

#[tokio::test]
async fn transacted_route_admitted_with_exact_declared_set() {
    let profile = restricted_providing(&[
        HostCapability::Transactions,
        HostCapability::MonotonicClock,
        HostCapability::AsyncSleep,
    ]);
    let (ctx, _handle) = build_transacted_profiled(profile).await;

    ctx.add_route_definition(transacted_route())
        .await
        .expect("transacted claims exactly Transactions + MonotonicClock + AsyncSleep");
}

#[tokio::test]
async fn aggregate_route_rejected_without_async_sleep() {
    let profile = profile_providing_all_but(&[HostCapability::AsyncSleep]);
    let (ctx, _handle) = build_profiled(profile).await;

    let error = ctx
        .add_route_definition(aggregate_route())
        .await
        .expect_err("route admitted despite missing AsyncSleep for timeout task sleep");
    let CamelError::HostCapability(error) = error else {
        panic!("admission must surface the typed variant, got {error:?}");
    };
    assert!(
        error.violations.iter().any(|violation| {
            violation.requirement == HostRequirement::Capability(HostCapability::AsyncSleep)
                && violation.location == "steps[0].aggregate"
                && violation.needed_for == "timeout task sleep / shutdown handoff timeout"
        }),
        "expected an AsyncSleep violation for aggregate timeout task sleep: {error}"
    );
}

#[tokio::test]
async fn aggregate_route_admitted_with_exact_declared_set() {
    let profile = restricted_providing(&[
        HostCapability::BackgroundTasks,
        HostCapability::MonotonicClock,
        HostCapability::SharedState,
        HostCapability::AsyncSleep,
    ]);
    let (ctx, _handle) = build_profiled(profile).await;

    ctx.add_route_definition(aggregate_route()).await.expect(
        "aggregate claims exactly BackgroundTasks + MonotonicClock + SharedState + AsyncSleep",
    );
}

#[tokio::test]
async fn wire_tap_route_rejected_without_async_sleep() {
    let profile =
        profile_providing_all_but_with_components(&[HostCapability::AsyncSleep], &["mock"]);
    let (mut ctx, _handle) = build_profiled(profile).await;
    ctx.register_component(camel_component_mock::MockComponent::new());

    let error = ctx
        .add_route_definition(wire_tap_route())
        .await
        .expect_err("route admitted despite missing AsyncSleep for shutdown drain grace timeout");
    let CamelError::HostCapability(error) = error else {
        panic!("admission must surface the typed variant, got {error:?}");
    };
    assert!(
        error.violations.iter().any(|violation| {
            violation.requirement == HostRequirement::Capability(HostCapability::AsyncSleep)
                && violation.location == "steps[0].wire_tap"
                && violation.needed_for == "shutdown drain grace timeout"
        }),
        "expected an AsyncSleep violation for wire_tap shutdown drain grace timeout: {error}"
    );
}

#[tokio::test]
async fn wire_tap_route_admitted_with_exact_declared_set() {
    let profile = restricted_providing_with_components(
        &[HostCapability::DetachedTasks, HostCapability::AsyncSleep],
        &["mock"],
    );
    let (mut ctx, _handle) = build_profiled(profile).await;
    ctx.register_component(camel_component_mock::MockComponent::new());

    ctx.add_route_definition(wire_tap_route())
        .await
        .expect("wire_tap claims exactly DetachedTasks + AsyncSleep");
}
