//! Binding fixtures for named extensions (change `host-capability-contracts`,
//! task 3b.6; ADR-0103, SPEC R6 s2).
//!
//! A bean name is not an object: the declaration travels with the registry
//! entry, so the same [`HostProfile`] checked against two registries can
//! classify the same name differently. Admission reads the LIVE registry at
//! the moment it runs — registration and hot-reload prepare (`execute_reload_actions`)
//! carry every fixture, so an entry registered after the context was built is
//! visible to the next admission and a rebuilt registry never inherits an old
//! declaration.
//!
//! Every test runs through a public surface only: `CamelContext::builder()`'s
//! `beans` handle, `CamelContext::add_route_definition` and
//! `execute_reload_actions` with an `Add` action and a function context.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use camel_api::function::{FunctionDiff, FunctionId, PrepareToken};
use camel_api::{
    CamelError, Exchange, ExchangePatch, FunctionDefinition, FunctionInvocationError,
    FunctionInvoker, FunctionInvokerSync, HostCapabilityError, HostRequirement, HostRequirements,
    Unavailability,
};
use camel_bean::{BeanProcessor, BeanRegistry};
use camel_component_direct::DirectComponent;
use camel_core::{
    BuilderStep, CamelContext, FunctionReloadContext, HostProfile, ReloadAction, RouteDefinition,
    execute_reload_actions,
};

/// A shared bean-registry handle: the live source of bean declarations.
type SharedBeans = Arc<std::sync::Mutex<BeanRegistry>>;

/// `direct` ingress only, no host capability: the restricted profile every
/// fixture admits against.
fn restricted_t() -> HostProfile {
    HostProfile::restricted("t")
        .with_consumer_schemes(["direct"])
        .into()
}

/// A bean body whose one method is `handle`. Its shape is irrelevant: what a
/// route is judged on is the declaration recorded with the registry entry, and
/// both the classified and the plain entry below are resolvable with it.
struct HandleBean;

#[async_trait]
impl BeanProcessor for HandleBean {
    async fn call(&self, _method: &str, _exchange: &mut Exchange) -> Result<(), CamelError> {
        Ok(())
    }

    fn methods(&self) -> Vec<String> {
        vec!["handle".to_string()]
    }
}

fn empty_registry() -> SharedBeans {
    Arc::new(std::sync::Mutex::new(BeanRegistry::new()))
}

fn lock(beans: &SharedBeans) -> std::sync::MutexGuard<'_, BeanRegistry> {
    beans.lock().expect("lock the bean registry")
}

/// A route whose only step is a real `bean:` step against `name`, with the
/// method the registered bean exposes — so a rejection can only be about the
/// entry's declaration, never an unresolved method.
///
/// The ingress is named after the route: an `Add` action starts the route, and
/// the direct component allows one consumer per endpoint, so two admitted
/// routes on one context must not share an ingress.
fn bean_route(route_id: &str, name: &str) -> RouteDefinition {
    RouteDefinition::new(
        format!("direct://{route_id}"),
        vec![BuilderStep::Bean {
            name: name.to_string(),
            method: "handle".to_string(),
        }],
    )
    .with_route_id(route_id)
}

/// Build a context over `beans`: the SAME live handle admission reads, so a
/// registration made after this returns is visible to the next admission.
async fn build_with_beans(beans: SharedBeans) -> CamelContext {
    let mut ctx = CamelContext::builder()
        .host_profile(restricted_t())
        .beans(beans)
        .build()
        .await
        .expect("build the profiled context");
    // The reload `Add` path starts the route; a `direct` ingress must resolve.
    ctx.register_component(DirectComponent::new());
    ctx
}

/// Prepare an `Add` action through the public reload path, returning every
/// error the seam reported (empty on success).
async fn prepare_add(ctx: &CamelContext, definition: RouteDefinition) -> Vec<CamelError> {
    let execution = ctx.runtime_execution_handle();
    let reload_ctx = FunctionReloadContext {
        invoker: Arc::new(NoopInvoker),
        generation: 1,
    };
    let route_id = definition.route_id().to_string();
    execute_reload_actions(
        vec![ReloadAction::Add { route_id }],
        vec![definition],
        &execution,
        Duration::from_secs(5),
        Some(&reload_ctx),
    )
    .await
    .into_iter()
    .map(|failure| failure.error)
    .collect()
}

/// The one violation a bean step produces when its entry carries no
/// declaration a restricted host can accept: the unclassified bean at the
/// step, exactly once.
fn assert_unclassified_bean(error: &HostCapabilityError, route_id: &str, name: &str) {
    assert_eq!(error.profile, "t", "{error}");
    assert_eq!(error.violations.len(), 1, "exactly one violation: {error}");
    let violation = &error.violations[0];
    assert_eq!(violation.route_id, route_id, "{error}");
    assert_eq!(violation.location, "steps[0].bean", "{error}");
    assert_eq!(
        violation.requirement,
        HostRequirement::Unclassified(format!("bean '{name}'")),
        "{error}"
    );
    assert_eq!(violation.kind, Unavailability::NotConfigured, "{error}");
    assert_eq!(violation.needed_for, "named extension", "{error}");
}

/// The declaration follows the registry entry, not the name: the same profile
/// accepts a classified `foo` on one context and rejects a plain `foo` on
/// another, both beans resolvable.
#[tokio::test]
async fn declaration_follows_the_registry_entry() {
    let classified = empty_registry();
    lock(&classified)
        .register_classified("foo", HandleBean, HostRequirements::none())
        .expect("register the classified bean");
    let plain = empty_registry();
    lock(&plain)
        .register("foo", HandleBean)
        .expect("register the plain bean");

    // Both names resolve: the only difference between the hosts is the
    // declaration recorded with each entry.
    assert!(lock(&classified).get("foo").is_some());
    assert!(lock(&plain).get("foo").is_some());
    assert_eq!(
        lock(&classified).declared_requirements("foo"),
        HostRequirements::none()
    );
    assert_eq!(
        lock(&plain).declared_requirements("foo"),
        HostRequirements::Unknown
    );

    let accepted = build_with_beans(Arc::clone(&classified)).await;
    accepted
        .add_route_definition(bean_route("bean-classified", "foo"))
        .await
        .expect("a classified bean entry admits the bean step");

    let rejected = build_with_beans(Arc::clone(&plain)).await;
    let error = rejected
        .add_route_definition(bean_route("bean-plain", "foo"))
        .await
        .expect_err("an unclassified bean entry is rejected on a restricted profile");
    match error {
        CamelError::HostCapability(error) => assert_unclassified_bean(&error, "bean-plain", "foo"),
        other => panic!("registration must surface the typed variant, got {other:?}"),
    }
}

/// A bean name nobody registered has no declaration to read: exactly one
/// unclassified rejection at the bean step.
#[tokio::test]
async fn unregistered_bean_is_unknown() {
    let beans = empty_registry();
    assert!(
        lock(&beans).get("missing").is_none(),
        "the fixture name must be absent"
    );
    let ctx = build_with_beans(Arc::clone(&beans)).await;

    let error = ctx
        .add_route_definition(bean_route("bean-missing", "missing"))
        .await
        .expect_err("an absent bean name is rejected on a restricted profile");

    match error {
        CamelError::HostCapability(error) => {
            assert_unclassified_bean(&error, "bean-missing", "missing");
        }
        other => panic!("registration must surface the typed variant, got {other:?}"),
    }
    assert!(
        lock(&beans).get("missing").is_none(),
        "rejection must not register the name"
    );
}

/// Hot-reload prepare reads the live registry: an entry registered after the
/// context was built is visible, a classified late entry admits the route a
/// snapshot would have recorded as unknown, and a rebuilt registry never
/// inherits the old host's declaration for the same name.
#[tokio::test]
async fn hot_reload_reads_the_live_registry() {
    let beans = empty_registry();
    lock(&beans)
        .register_classified("foo", HandleBean, HostRequirements::none())
        .expect("register the host's classified bean");
    let ctx = build_with_beans(Arc::clone(&beans)).await;

    // A plain bean registered AFTER the build is visible at prepare time and
    // rejected on its declaration.
    lock(&beans)
        .register("late_plain", HandleBean)
        .expect("register the late plain bean");
    let errors = prepare_add(&ctx, bean_route("late-plain", "late_plain")).await;
    assert_eq!(errors.len(), 1, "prepare must report exactly one error");
    match &errors[0] {
        CamelError::HostCapability(error) => {
            assert_unclassified_bean(error, "late-plain", "late_plain");
        }
        other => panic!("prepare must surface the typed variant, got {other:?}"),
    }

    // The discriminating direction: a CLASSIFIED bean registered after the
    // build must admit the route. A build-time snapshot would have recorded
    // this name as unknown and rejected it.
    lock(&beans)
        .register_classified("late", HandleBean, HostRequirements::none())
        .expect("register the late classified bean");
    let errors = prepare_add(&ctx, bean_route("late-classified", "late")).await;
    assert!(
        errors.is_empty(),
        "a classified bean registered after the build admits the prepared route: {errors:?}"
    );

    // No stale inheritance: `foo` is classified on the first host. A rebuilt
    // registry holding the SAME name with a plain entry must reject it, so a
    // process-wide cache of the first host's classification cannot leak.
    let errors = prepare_add(&ctx, bean_route("foo-classified", "foo")).await;
    assert!(
        errors.is_empty(),
        "the first host's classified `foo` admits the prepared route: {errors:?}"
    );

    let rebuilt = empty_registry();
    lock(&rebuilt)
        .register("foo", HandleBean)
        .expect("register the rebuilt host's plain bean");
    assert!(
        lock(&rebuilt).get("foo").is_some(),
        "the rebuilt host's bean must be resolvable: the rejection is the \
         declaration, not an unresolved name"
    );
    assert_eq!(
        lock(&rebuilt).declared_requirements("foo"),
        HostRequirements::Unknown,
        "the rebuilt host's entry carries no declaration"
    );
    let rebuilt_ctx = build_with_beans(Arc::clone(&rebuilt)).await;
    let errors = prepare_add(&rebuilt_ctx, bean_route("foo-rebuilt", "foo")).await;
    assert_eq!(
        errors.len(),
        1,
        "the rebuilt registry rejects the same bean step"
    );
    match &errors[0] {
        CamelError::HostCapability(error) => assert_unclassified_bean(error, "foo-rebuilt", "foo"),
        other => panic!("prepare must surface the typed variant, got {other:?}"),
    }
}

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
