//! What host admission does at the two seams a route plan crosses: the managed
//! build (registration and hot-reload prepare) and the compile-only path
//! (direct compilation and dry run).
//!
//! Every test runs through a PUBLIC surface: `CamelContext::add_route_definition`,
//! the direct-compilation seam (a `with_execution_factory` capture of the
//! controller handle), `execute_reload_actions` (an `Add` action with a
//! function context exercises prepare; a `Swap` action without one exercises
//! dry compilation), and the public `RuntimeCommand::RegisterRoute` command
//! bus. Routes are built directly as [`RouteDefinition`]s: camel-core cannot
//! construct the YAML/JSON/canonical authoring forms.
//!
//! Native admission never rejects; a restricted profile rejects the same route
//! at every seam with the SAME typed [`CamelError::HostCapability`], and the
//! error keeps its violation fields intact all the way to the caller.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use camel_api::function::{FunctionDiff, FunctionId, PrepareToken};
use camel_api::runtime::CanonicalStepSpec;
use camel_api::{
    BoxProcessor, CamelError, CanonicalRouteSpec, Exchange, ExchangePatch, FunctionDefinition,
    FunctionInvocationError, FunctionInvoker, FunctionInvokerSync, HostCapability,
    HostCapabilityError, HostRequirement, IdentityProcessor, LanguageExpressionDef,
    OpaqueProcessor, RuntimeCommand, RuntimeCommandBus, ThrottleStrategy, ThrottlerConfig,
    Unavailability,
};
use camel_bean::BeanProcessor;
use camel_core::{
    BuilderStep, CamelContext, FunctionReloadContext, HostProfile, InMemoryCommandDedup,
    InMemoryEventPublisher, InMemoryProjectionStore, InMemoryRouteRepository, ReloadAction,
    RouteControllerHandle, RouteDefinition, RuntimeBus, RuntimeExecutionAdapter,
    execute_reload_actions,
};

/// The profile every rejection test admits against: `direct` ingress only,
/// no host capability, no producer scheme.
fn restricted_t() -> HostProfile {
    HostProfile::restricted("t")
        .with_consumer_schemes(["direct"])
        .into()
}

/// The profile every idempotent rejection test admits against: `direct`
/// ingress and shared state only, with neither host clock.
fn restricted_shared_state() -> HostProfile {
    HostProfile::restricted("shared-state")
        .with_consumer_schemes(["direct"])
        .provides(HostCapability::SharedState)
        .into()
}

/// The route all four rejection paths compile: a throttle needs a clock and
/// per-instance token-bucket state, neither of which a bare restricted
/// profile provides.
fn throttle_route() -> RouteDefinition {
    RouteDefinition::new(
        "direct:in",
        vec![BuilderStep::Throttle {
            config: ThrottlerConfig::new(5, Duration::from_secs(1))
                .strategy(ThrottleStrategy::Reject),
            steps: vec![],
        }],
    )
    .with_route_id("throttle-route")
}

/// The route all four rejection paths compile for the eager idempotent
/// consumer: bound to the builder's default `memory` entry, the only unmet
/// needs are the step-level and entry-declared monotonic clock.
fn eager_idem_route() -> RouteDefinition {
    RouteDefinition::new(
        "direct:in",
        vec![BuilderStep::IdempotentConsumer {
            repository: "memory".to_string(),
            expression: LanguageExpressionDef {
                language: "simple".to_string(),
                source: "${header.id}".to_string(),
            },
            steps: vec![],
            eager: true,
            remove_on_failure: false,
            on_missing_key: camel_processor::OnMissingKey::Fail,
            namespace: None,
            reservation_ttl: Some("30s".to_string()),
        }],
    )
    .with_route_id("idem-route")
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

/// The one violation admission reports on a bare restricted profile: the
/// throttle's per-instance token bucket.
fn assert_instance_local_violation(error: &HostCapabilityError) {
    assert_eq!(error.profile, "t", "{error}");
    let violation = error
        .violations
        .iter()
        .find(|violation| {
            violation.requirement == HostRequirement::Capability(HostCapability::InstanceLocalState)
        })
        .unwrap_or_else(|| panic!("no instance-local-state violation: {error}"));
    assert_eq!(violation.route_id, "throttle-route");
    assert_eq!(violation.kind, Unavailability::NotConfigured);
    assert_eq!(violation.reason, "not provided by this profile");
    assert_eq!(violation.location, "steps[0].throttle");
    assert_eq!(
        violation.needed_for,
        "token bucket (a rate limit per instance, not per deployment)"
    );
}

#[tokio::test]
async fn registration_rejects_with_the_typed_error() {
    let (ctx, _handle) = build_profiled(restricted_t()).await;

    let error = ctx
        .add_route_definition(throttle_route())
        .await
        .expect_err("a restricted profile cannot admit a throttle route");

    match error {
        CamelError::HostCapability(error) => assert_instance_local_violation(&error),
        other => panic!("registration must surface the typed variant, got {other:?}"),
    }
}

#[tokio::test]
async fn hot_reload_prepare_rejects() {
    let (ctx, _handle) = build_profiled(restricted_t()).await;
    let execution = ctx.runtime_execution_handle();
    let reload_ctx = FunctionReloadContext {
        invoker: Arc::new(NoopInvoker),
        generation: 1,
    };

    let errors = execute_reload_actions(
        vec![ReloadAction::Add {
            route_id: "throttle-route".to_string(),
        }],
        vec![throttle_route()],
        &execution,
        Duration::from_secs(1),
        Some(&reload_ctx),
    )
    .await;

    assert_eq!(errors.len(), 1, "prepare must report exactly one error");
    assert_eq!(errors[0].route_id, "throttle-route");
    assert!(
        errors[0].action.starts_with("Add"),
        "the rejection comes from the Add path: {}",
        errors[0].action
    );
    match &errors[0].error {
        CamelError::HostCapability(error) => assert_instance_local_violation(error),
        other => panic!("prepare must surface the typed variant, got {other:?}"),
    }
}

#[tokio::test]
async fn compilation_rejects_the_same_route() {
    let (_ctx, handle) = build_profiled(restricted_t()).await;

    let error = handle
        .compile_route_definition(throttle_route())
        .await
        .expect_err("the compile-only path must apply the same admission check");

    match error {
        CamelError::HostCapability(error) => assert_instance_local_violation(&error),
        other => panic!("compilation must surface the typed variant, got {other:?}"),
    }
}

#[tokio::test]
async fn dry_run_rejects() {
    let (ctx, _handle) = build_profiled(restricted_t()).await;
    let execution = ctx.runtime_execution_handle();

    let errors = execute_reload_actions(
        vec![ReloadAction::Swap {
            route_id: "throttle-route".to_string(),
        }],
        vec![throttle_route()],
        &execution,
        Duration::from_secs(1),
        None,
    )
    .await;

    assert_eq!(errors.len(), 1, "dry compilation must report one error");
    assert_eq!(errors[0].route_id, "throttle-route");
    assert_eq!(errors[0].action, "Swap (compile)");
    match &errors[0].error {
        CamelError::HostCapability(error) => assert_instance_local_violation(error),
        other => panic!("dry run must surface the typed variant, got {other:?}"),
    }
}

/// The eager consumer's own clock need (the step-level violation carries
/// this `needed_for`, distinct from the repository entry's matching
/// capability need).
fn assert_eager_monotonic_clock_violation(error: &HostCapabilityError) {
    assert_eq!(error.profile, "shared-state", "{error}");
    let violation = error
        .violations
        .iter()
        .find(|violation| {
            violation.requirement == HostRequirement::Capability(HostCapability::MonotonicClock)
                && violation.location == "steps[0].idempotent_consumer"
                && violation.needed_for == "abandoned-token takeover deadlines"
        })
        .unwrap_or_else(|| panic!("no eager monotonic-clock violation: {error}"));
    assert_eq!(violation.route_id, "idem-route");
}

#[tokio::test]
async fn registration_rejects_eager_idempotent_route_without_monotonic_clock() {
    let (ctx, _handle) = build_profiled(restricted_shared_state()).await;

    let error = ctx
        .add_route_definition(eager_idem_route())
        .await
        .expect_err("a restricted profile without the monotonic clock cannot admit it");

    match error {
        CamelError::HostCapability(error) => assert_eager_monotonic_clock_violation(&error),
        other => panic!("registration must surface the typed variant, got {other:?}"),
    }
}

#[tokio::test]
async fn hot_reload_prepare_rejects_eager_idempotent_route_without_monotonic_clock() {
    let (ctx, _handle) = build_profiled(restricted_shared_state()).await;
    let execution = ctx.runtime_execution_handle();
    let reload_ctx = FunctionReloadContext {
        invoker: Arc::new(NoopInvoker),
        generation: 1,
    };

    let errors = execute_reload_actions(
        vec![ReloadAction::Add {
            route_id: "idem-route".to_string(),
        }],
        vec![eager_idem_route()],
        &execution,
        Duration::from_secs(1),
        Some(&reload_ctx),
    )
    .await;

    assert_eq!(errors.len(), 1, "prepare must report exactly one error");
    assert_eq!(errors[0].route_id, "idem-route");
    assert!(
        errors[0].action.starts_with("Add"),
        "the rejection comes from the Add path: {}",
        errors[0].action
    );
    match &errors[0].error {
        CamelError::HostCapability(error) => assert_eager_monotonic_clock_violation(error),
        other => panic!("prepare must surface the typed variant, got {other:?}"),
    }
}

#[tokio::test]
async fn compilation_rejects_eager_idempotent_route_without_monotonic_clock() {
    let (_ctx, handle) = build_profiled(restricted_shared_state()).await;

    let error = handle
        .compile_route_definition(eager_idem_route())
        .await
        .expect_err("the compile-only path must apply the same admission check");

    match error {
        CamelError::HostCapability(error) => assert_eager_monotonic_clock_violation(&error),
        other => panic!("compilation must surface the typed variant, got {other:?}"),
    }
}

#[tokio::test]
async fn dry_run_rejects_eager_idempotent_route_without_monotonic_clock() {
    let (ctx, _handle) = build_profiled(restricted_shared_state()).await;
    let execution = ctx.runtime_execution_handle();

    let errors = execute_reload_actions(
        vec![ReloadAction::Swap {
            route_id: "idem-route".to_string(),
        }],
        vec![eager_idem_route()],
        &execution,
        Duration::from_secs(1),
        None,
    )
    .await;

    assert_eq!(errors.len(), 1, "dry compilation must report one error");
    assert_eq!(errors[0].route_id, "idem-route");
    assert_eq!(errors[0].action, "Swap (compile)");
    match &errors[0].error {
        CamelError::HostCapability(error) => assert_eager_monotonic_clock_violation(error),
        other => panic!("dry run must surface the typed variant, got {other:?}"),
    }
}

#[tokio::test]
async fn native_admits_every_route_and_adds_no_error() {
    let beans = Arc::new(std::sync::Mutex::new(camel_bean::BeanRegistry::new()));
    beans
        .lock()
        .expect("lock the bean registry")
        .register("svc", NoopBean)
        .expect("register the stub bean");

    let captured: Arc<std::sync::Mutex<Option<RouteControllerHandle>>> =
        Arc::new(std::sync::Mutex::new(None));
    let capture = Arc::clone(&captured);
    let ctx = CamelContext::builder()
        .beans(Arc::clone(&beans))
        .with_execution_factory(move |controller| {
            *capture.lock().expect("capture the controller handle") = Some(controller.clone());
            Arc::new(RuntimeExecutionAdapter::new(controller))
        })
        .build()
        .await
        .expect("build the native context");
    let handle = captured
        .lock()
        .expect("read the captured controller handle")
        .take()
        .expect("the execution factory runs during build");

    fn native_route() -> RouteDefinition {
        RouteDefinition::new(
            "direct:in",
            vec![
                BuilderStep::Throttle {
                    config: ThrottlerConfig::new(10, Duration::from_secs(1))
                        .strategy(ThrottleStrategy::Reject),
                    steps: vec![],
                },
                BuilderStep::Processor(OpaqueProcessor(BoxProcessor::new(IdentityProcessor))),
                BuilderStep::Bean {
                    name: "svc".to_string(),
                    method: "handle".to_string(),
                },
            ],
        )
        .with_route_id("native-route")
    }

    assert_eq!(ctx.host_profile().name(), "native");
    ctx.add_route_definition(native_route())
        .await
        .expect("native registration admits every route");
    handle
        .compile_route_definition(native_route())
        .await
        .expect("native compilation admits every route");
}

#[tokio::test]
async fn error_stays_typed_across_the_registration_port() {
    let (ctx, _handle) = build_profiled(restricted_t()).await;

    // `CamelContext::add_route_definition` crosses the `RouteRegistrationPort`
    // impl (and its internal command boundary) before returning. No text
    // flattening anywhere in that chain may hide the violation fields.
    let error = ctx
        .add_route_definition(throttle_route())
        .await
        .expect_err("the port must carry the rejection, not swallow it");

    let CamelError::HostCapability(error) = error else {
        panic!("the registration port flattened the typed variant: {error:?}");
    };
    assert_eq!(error.violations.len(), 2, "{error}");
    assert_instance_local_violation(&error);
}

#[tokio::test]
async fn register_route_command_keeps_the_variant_typed() {
    let (_ctx, handle) = build_profiled(restricted_t()).await;
    let bus = RuntimeBus::new(
        Arc::new(InMemoryRouteRepository::default()),
        Arc::new(InMemoryProjectionStore::default()),
        Arc::new(InMemoryEventPublisher::default()),
        Arc::new(InMemoryCommandDedup::default()),
    )
    .with_execution(Arc::new(RuntimeExecutionAdapter::new(handle)));

    let mut spec = CanonicalRouteSpec::new("cmd-route", "direct:in");
    spec.steps = vec![CanonicalStepSpec::To {
        uri: "log:out".to_string(),
    }];

    let error = bus
        .execute(RuntimeCommand::RegisterRoute {
            spec,
            command_id: "admission-command".to_string(),
            causation_id: None,
        })
        .await
        .expect_err("the command path must reject the unadmitted route");

    match error {
        CamelError::HostCapability(error) => {
            assert_eq!(error.profile, "t", "{error}");
            assert_eq!(error.violations.len(), 1, "{error}");
            let violation = error
                .violations
                .iter()
                .find(|violation| {
                    violation.requirement == HostRequirement::Component("log".to_string())
                })
                .unwrap_or_else(|| panic!("no component violation: {error}"));
            assert_eq!(violation.route_id, "cmd-route");
            assert_eq!(violation.kind, Unavailability::NotConfigured);
            assert_eq!(
                violation.reason,
                "scheme not among the configured components []"
            );
            assert_eq!(violation.location, "steps[0].to");
            assert_eq!(violation.needed_for, "send");
        }
        other => panic!("the command path flattened the typed variant: {other:?}"),
    }
}

/// A stub bean so the native route can carry a real bean step.
struct NoopBean;

#[async_trait]
impl BeanProcessor for NoopBean {
    async fn call(&self, _method: &str, _exchange: &mut Exchange) -> Result<(), CamelError> {
        Ok(())
    }

    fn methods(&self) -> Vec<String> {
        vec!["handle".to_string()]
    }
}

/// A stub function invoker: prepare must be reachable without a function
/// runtime; this route references no functions.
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
