use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, trace};

#[cfg(test)]
use camel_api::StepLifecycle;
use camel_api::component_metadata::ComponentMetadata;
use camel_api::error_handler::ErrorHandlerConfig;
use camel_api::{
    CamelError, FunctionInvoker, HealthReport, HostRequirements, InFlightGauge, Lifecycle,
    MetricsCollector, MetricsHandle, PlatformIdentity, PlatformService, ReadinessGate,
    RouteTemplateSpec, RuntimeCommandBus, RuntimeQueryBus, TemplateInstanceRecord,
};
use camel_component_api::{Component, ComponentContext, ComponentRegistrar};
use camel_language_api::Language;
use camel_processor::aggregator::{LanguageEntry, LanguageOrigin};

use crate::health_registry::HealthCheckRegistry;
use crate::host_profile::{
    ExtensionKind, HostProfile, NamedExtensions, ResolvedExtension, SharedBeanRegistry,
    resolve_idempotent_entry, resolve_named_extension,
};
use crate::intercept::InterceptRules;
use crate::language_registry::LanguageRegistryError;
use crate::lifecycle::adapters::controller_actor::RouteControllerHandle;
use crate::lifecycle::adapters::route_controller::SharedLanguageRegistry;
use crate::lifecycle::application::route_definition::RouteDefinition;
use crate::lifecycle::application::runtime_bus::RuntimeBus;
use crate::registry::IdempotentRepositoryEntry;
use crate::registry::RegistryError;
use crate::shared::components::domain::Registry;
use crate::shared::observability::domain::{MetricsLeversConfig, TracerConfig};
use crate::startup_validation::ConfigCheck;
use crate::template::TemplateRegistry;

pub use crate::context_builder::CamelContextBuilder;

/// The CamelContext is the runtime engine that manages components, routes, and their lifecycle.
///
/// # Lifecycle
///
/// Call [`start()`](Self::start) to launch routes, then [`stop()`](Self::stop)
/// or [`abort()`](Self::abort) to shut down. A stopped context can be restarted
/// by calling `start()` again — the controller actor stays alive across stop/start
/// cycles; only [`abort()`](Self::abort) is destructive.
pub struct CamelContext {
    registry: Arc<std::sync::Mutex<Registry>>,
    route_controller: RouteControllerHandle,
    actor_join: Option<tokio::task::JoinHandle<()>>,
    supervision_join: Option<tokio::task::JoinHandle<()>>,
    runtime: Arc<RuntimeBus>,
    cancel_token: CancellationToken,
    /// Slot mirror of `cancel_token` (wasm wiring): written at build time
    /// and re-written by every [`start()`](Self::start) next to the token
    /// reset, so adapters that outlive a single boot
    /// (`RegistryComponentContext` in wasm bundles/beans, bound via
    /// `with_shutdown_slot`) resolve the CURRENT shutdown token per call
    /// instead of a stale pre-restart lineage. The `Arc<Mutex<..>>`
    /// shares only the slot — it does not extend the context's lifetime.
    shutdown_token_slot: Arc<std::sync::Mutex<CancellationToken>>,
    /// Shared late-bound metrics cell (rc-hrm1.3): the SAME handle instance
    /// seeds the route controller's `tracer_metrics` and the RuntimeBus
    /// collector, so a collector registered at any time — including after
    /// routes are added — is observed by all subsequent emission calls.
    metrics: Arc<MetricsHandle>,
    /// Snapshot of the metric-family levers from the last
    /// `set_tracer_config` call (default: components off). Read
    /// synchronously by `ComponentContext::component_metric_levers`
    /// — the controller actor holds its own copy for pipeline gating,
    /// which is not reachable from a sync context method.
    metrics_levers: MetricsLeversConfig,
    // Platform ports
    platform_service: Arc<dyn PlatformService>,
    languages: SharedLanguageRegistry,
    /// Shared bean registry: the live source of bean declarations for the
    /// named-extension lookup. The SAME handle the route controller compiles
    /// `bean:` steps against, so one registration is visible to both.
    beans: SharedBeanRegistry,
    shutdown_timeout: std::time::Duration,
    /// Graceful drain budget propagated to each route's consumer settle wait
    /// on context stop. Mirrors camel-config `default_drain_timeout_ms`
    /// (10_000 ms).
    drain_timeout: std::time::Duration,
    services: Vec<Box<dyn Lifecycle>>,
    health_registry: Arc<HealthCheckRegistry>,
    component_configs: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
    function_invoker: Option<Arc<dyn FunctionInvoker>>,
    template_registry: Arc<TemplateRegistry>,
    idempotent_repositories: crate::registry::SharedIdempotentRegistry,
    claim_check_repositories: crate::registry::SharedClaimCheckRegistry,
    cache_repositories: crate::registry::SharedCacheRegistry,
    /// Fail-closed startup validation registry (ADR-0033). Checks are drained
    /// and executed synchronously at the head of [`start()`](Self::start) before
    /// any route consumer is started.
    startup_checks: Vec<Box<dyn ConfigCheck>>,
    /// Build identity (dashboard-observability T3.2): re-published when a
    /// metrics collector registers late, because the composite does not
    /// replay past observations to new members.
    build_version: &'static str,
    build_git_sha: &'static str,
    /// Anchor for `camel_uptime_seconds` (context build time).
    build_started_at: std::time::Instant,
    /// Context-global accepted-not-completed gauge (drainclaim): every
    /// live `InFlightClaim` on this context increments it, and the last
    /// release fires the gauge's idle notification. The SAME `Arc`
    /// is installed into the route controller, so consumers, producers,
    /// and the inline dispatcher all mint claims against one gauge.
    in_flight_total: Arc<InFlightGauge>,
    /// The host profile this context admits routes against (default: native).
    /// Installed on the controller (and through it the compiler) at build
    /// time.
    host_profile: HostProfile,
}

impl std::fmt::Debug for CamelContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CamelContext")
            .field("host_profile", &self.host_profile.name())
            .field("build_version", &self.build_version)
            .finish_non_exhaustive()
    }
}

/// Parts bag used by [`CamelContextBuilder::build`] to construct a [`CamelContext`]
/// without accessing private fields from a sibling module.
pub(crate) struct FromParts {
    pub(crate) registry: Arc<std::sync::Mutex<Registry>>,
    pub(crate) route_controller: RouteControllerHandle,
    pub(crate) _actor_join: tokio::task::JoinHandle<()>,
    pub(crate) supervision_join: Option<tokio::task::JoinHandle<()>>,
    pub(crate) runtime: Arc<RuntimeBus>,
    pub(crate) cancel_token: CancellationToken,
    pub(crate) shutdown_token_slot: Arc<std::sync::Mutex<CancellationToken>>,
    pub(crate) metrics: Arc<MetricsHandle>,
    pub(crate) platform_service: Arc<dyn PlatformService>,
    pub(crate) languages: SharedLanguageRegistry,
    pub(crate) beans: SharedBeanRegistry,
    pub(crate) shutdown_timeout: std::time::Duration,
    pub(crate) drain_timeout: std::time::Duration,
    pub(crate) services: Vec<Box<dyn Lifecycle>>,
    pub(crate) health_registry: Arc<HealthCheckRegistry>,
    pub(crate) component_configs: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
    pub(crate) function_invoker: Option<Arc<dyn FunctionInvoker>>,
    pub(crate) template_registry: Arc<TemplateRegistry>,
    pub(crate) idempotent_repositories: crate::registry::SharedIdempotentRegistry,
    pub(crate) claim_check_repositories: crate::registry::SharedClaimCheckRegistry,
    pub(crate) cache_repositories: crate::registry::SharedCacheRegistry,
    pub(crate) startup_checks: Vec<Box<dyn ConfigCheck>>,
    pub(crate) build_version: &'static str,
    pub(crate) build_git_sha: &'static str,
    pub(crate) build_started_at: std::time::Instant,
    pub(crate) in_flight_total: Arc<InFlightGauge>,
    pub(crate) host_profile: HostProfile,
}

impl CamelContext {
    pub(crate) fn from_parts(parts: FromParts) -> Self {
        Self {
            registry: parts.registry,
            route_controller: parts.route_controller,
            actor_join: Some(parts._actor_join),
            supervision_join: parts.supervision_join,
            runtime: parts.runtime,
            cancel_token: parts.cancel_token,
            shutdown_token_slot: parts.shutdown_token_slot,
            metrics: parts.metrics,
            metrics_levers: MetricsLeversConfig::default(),
            platform_service: parts.platform_service,
            languages: parts.languages,
            beans: parts.beans,
            shutdown_timeout: parts.shutdown_timeout,
            drain_timeout: parts.drain_timeout,
            services: parts.services,
            health_registry: parts.health_registry,
            component_configs: parts.component_configs,
            function_invoker: parts.function_invoker,
            template_registry: parts.template_registry,
            idempotent_repositories: parts.idempotent_repositories,
            claim_check_repositories: parts.claim_check_repositories,
            cache_repositories: parts.cache_repositories,
            startup_checks: parts.startup_checks,
            build_version: parts.build_version,
            build_git_sha: parts.build_git_sha,
            build_started_at: parts.build_started_at,
            in_flight_total: parts.in_flight_total,
            host_profile: parts.host_profile,
        }
    }
}

/// Opaque handle for runtime side-effect execution operations.
///
/// This intentionally does not expose direct lifecycle mutation APIs to callers.
#[derive(Clone)]
pub struct RuntimeExecutionHandle {
    pub(crate) controller: RouteControllerHandle,
    pub(crate) runtime: Arc<RuntimeBus>,
    pub(crate) function_invoker: Option<Arc<dyn FunctionInvoker>>,
    /// Lifecycle handles to inject into the compiled pipeline during
    /// `apply_swap`.  Used in tests to simulate lifecycle-bearing routes
    /// (e.g. resequencer).  Always `None` in production.
    #[cfg(test)]
    #[allow(clippy::type_complexity)]
    pub(crate) test_lifecycle_inject: Arc<std::sync::Mutex<Option<Vec<Arc<dyn StepLifecycle>>>>>,
}

impl RuntimeExecutionHandle {
    pub(crate) async fn add_route_definition(
        &self,
        definition: RouteDefinition,
    ) -> Result<(), CamelError> {
        use crate::lifecycle::application::ports::RouteRegistrationPort;
        self.runtime.register_route(definition).await
    }

    /// Compile a route definition into a bare BoxProcessor (no lifecycle).
    /// Kept for tests; hot-reload uses the lifecycle-preserving variant instead.
    #[allow(dead_code)]
    pub(crate) async fn compile_route_definition(
        &self,
        definition: RouteDefinition,
    ) -> Result<camel_api::BoxProcessor, CamelError> {
        self.controller.compile_route_definition(definition).await
    }

    #[allow(dead_code)] // kept for potential future hot-reload paths
    pub(crate) async fn compile_route_definition_with_generation(
        &self,
        definition: RouteDefinition,
        generation: u64,
    ) -> Result<camel_api::BoxProcessor, CamelError> {
        self.controller
            .compile_route_definition_with_generation(definition, generation)
            .await
    }

    pub(crate) async fn compile_route_definition_pipeline(
        &self,
        definition: RouteDefinition,
        generation: u64,
    ) -> Result<crate::lifecycle::domain::CompiledPipeline, CamelError> {
        self.controller
            .compile_route_definition_pipeline(definition, generation)
            .await
    }

    /// Compile without function generation, returning full CompiledPipeline.
    /// Oracle Fix 1: stateless hot-reload path preserves lifecycle handles.
    pub(crate) async fn compile_route_definition_dry_pipeline(
        &self,
        definition: RouteDefinition,
    ) -> Result<crate::lifecycle::domain::CompiledPipeline, CamelError> {
        self.controller
            .compile_route_definition_dry_pipeline(definition)
            .await
    }

    pub(crate) async fn prepare_route_definition_with_generation(
        &self,
        definition: RouteDefinition,
        generation: u64,
    ) -> Result<crate::lifecycle::domain::route_compilation::PreparedRoute, CamelError> {
        self.controller
            .prepare_route_definition_with_generation(definition, generation)
            .await
    }

    pub(crate) async fn insert_prepared_route(
        &self,
        prepared: crate::lifecycle::domain::route_compilation::PreparedRoute,
    ) -> Result<(), CamelError> {
        self.controller.insert_prepared_route(prepared).await
    }

    pub(crate) async fn discard_prepared_staging(&self, route_id: &str) -> Result<(), CamelError> {
        self.controller.discard_prepared_staging(route_id).await
    }

    pub(crate) async fn remove_route_preserving_functions(
        &self,
        route_id: String,
    ) -> Result<(), CamelError> {
        self.controller
            .remove_route_preserving_functions(route_id)
            .await
    }

    pub(crate) async fn register_route_aggregate(
        &self,
        route_id: String,
    ) -> Result<(), CamelError> {
        self.runtime.register_aggregate_only(route_id).await
    }

    pub(crate) async fn swap_route_pipeline(
        &self,
        route_id: &str,
        pipeline: camel_api::BoxProcessor,
    ) -> Result<(), CamelError> {
        self.controller.swap_pipeline(route_id, pipeline).await
    }

    /// Stop the route via the reload path (graceful lifecycle drain).
    pub(crate) async fn stop_route_reload(&self, route_id: &str) -> Result<(), CamelError> {
        self.controller.stop_route_reload(route_id).await
    }

    /// Start the route via the reload path (re-create consumer).
    pub(crate) async fn start_route_reload(&self, route_id: &str) -> Result<(), CamelError> {
        self.controller.start_route_reload(route_id).await
    }

    /// Raw pipeline swap — bypasses the lifecycle/aggregate rejection check.
    /// Only safe after the route has been stopped (Restart path).
    pub(crate) async fn swap_route_pipeline_raw(
        &self,
        route_id: &str,
        pipeline: camel_api::BoxProcessor,
        lifecycle: Vec<Arc<dyn camel_api::StepLifecycle>>,
    ) -> Result<(), CamelError> {
        self.controller
            .swap_pipeline_raw(route_id, pipeline, lifecycle)
            .await
    }

    pub(crate) async fn execute_runtime_command(
        &self,
        cmd: camel_api::RuntimeCommand,
    ) -> Result<camel_api::RuntimeCommandResult, CamelError> {
        self.runtime.execute(cmd).await
    }

    pub(crate) async fn runtime_route_status(
        &self,
        route_id: &str,
    ) -> Result<Option<String>, CamelError> {
        match self
            .runtime
            .ask(camel_api::RuntimeQuery::GetRouteStatus {
                route_id: route_id.to_string(),
            })
            .await
        {
            Ok(camel_api::RuntimeQueryResult::RouteStatus { status, .. }) => Ok(Some(status)),
            Ok(_) => Err(CamelError::RouteError(
                "unexpected runtime query response for route status".to_string(),
            )),
            Err(CamelError::RouteError(msg)) if msg.contains("not found") => Ok(None),
            Err(err) => Err(err),
        }
    }

    pub(crate) async fn runtime_route_ids(&self) -> Result<Vec<String>, CamelError> {
        match self.runtime.ask(camel_api::RuntimeQuery::ListRoutes).await {
            Ok(camel_api::RuntimeQueryResult::Routes { route_ids }) => Ok(route_ids),
            Ok(_) => Err(CamelError::RouteError(
                "unexpected runtime query response for route listing".to_string(),
            )),
            Err(err) => Err(err),
        }
    }

    pub(crate) async fn route_source_hash(&self, route_id: &str) -> Option<u64> {
        self.controller.route_source_hash(route_id).await
    }

    pub(crate) async fn in_flight_count(&self, route_id: &str) -> Result<u64, CamelError> {
        if !self.controller.route_exists(route_id).await? {
            return Err(CamelError::RouteError(format!(
                "Route '{}' not found",
                route_id
            )));
        }
        Ok(self
            .controller
            .in_flight_count(route_id)
            .await?
            .unwrap_or(0))
    }

    /// Check whether the running route has lifecycle-bearing steps.
    pub(crate) async fn route_has_lifecycle(&self, route_id: &str) -> bool {
        self.controller
            .route_has_lifecycle(route_id)
            .await
            .unwrap_or(false)
    }

    pub(crate) fn function_invoker(&self) -> Option<Arc<dyn FunctionInvoker>> {
        self.function_invoker.clone()
    }

    #[cfg(test)]
    pub(crate) async fn force_start_route_for_test(
        &self,
        route_id: &str,
    ) -> Result<(), CamelError> {
        self.controller.start_route(route_id).await
    }

    pub async fn controller_route_count_for_test(&self) -> usize {
        self.controller.route_count().await.unwrap_or(0)
    }
}

#[async_trait::async_trait]
impl crate::hot_reload::ports::ReloadExecutorPort for RuntimeExecutionHandle {
    async fn add_route_definition(&self, definition: RouteDefinition) -> Result<(), CamelError> {
        RuntimeExecutionHandle::add_route_definition(self, definition).await
    }

    async fn compile_route_definition_pipeline(
        &self,
        definition: RouteDefinition,
        generation: u64,
    ) -> Result<crate::lifecycle::domain::CompiledPipeline, CamelError> {
        RuntimeExecutionHandle::compile_route_definition_pipeline(self, definition, generation)
            .await
    }

    async fn compile_route_definition_dry_pipeline(
        &self,
        definition: RouteDefinition,
    ) -> Result<crate::lifecycle::domain::CompiledPipeline, CamelError> {
        RuntimeExecutionHandle::compile_route_definition_dry_pipeline(self, definition).await
    }

    async fn prepare_route_definition_with_generation(
        &self,
        definition: RouteDefinition,
        generation: u64,
    ) -> Result<crate::lifecycle::domain::route_compilation::PreparedRoute, CamelError> {
        RuntimeExecutionHandle::prepare_route_definition_with_generation(
            self, definition, generation,
        )
        .await
    }

    async fn insert_prepared_route(
        &self,
        prepared: crate::lifecycle::domain::route_compilation::PreparedRoute,
    ) -> Result<(), CamelError> {
        RuntimeExecutionHandle::insert_prepared_route(self, prepared).await
    }

    async fn discard_prepared_staging(&self, route_id: &str) -> Result<(), CamelError> {
        RuntimeExecutionHandle::discard_prepared_staging(self, route_id).await
    }

    async fn remove_route_preserving_functions(&self, route_id: String) -> Result<(), CamelError> {
        RuntimeExecutionHandle::remove_route_preserving_functions(self, route_id).await
    }

    async fn register_route_aggregate(&self, route_id: String) -> Result<(), CamelError> {
        RuntimeExecutionHandle::register_route_aggregate(self, route_id).await
    }

    async fn swap_route_pipeline(
        &self,
        route_id: &str,
        pipeline: camel_api::BoxProcessor,
    ) -> Result<(), CamelError> {
        RuntimeExecutionHandle::swap_route_pipeline(self, route_id, pipeline).await
    }

    async fn stop_route_reload(&self, route_id: &str) -> Result<(), CamelError> {
        RuntimeExecutionHandle::stop_route_reload(self, route_id).await
    }

    async fn start_route_reload(&self, route_id: &str) -> Result<(), CamelError> {
        RuntimeExecutionHandle::start_route_reload(self, route_id).await
    }

    async fn swap_route_pipeline_raw(
        &self,
        route_id: &str,
        pipeline: camel_api::BoxProcessor,
        lifecycle: Vec<std::sync::Arc<dyn camel_api::StepLifecycle>>,
    ) -> Result<(), CamelError> {
        RuntimeExecutionHandle::swap_route_pipeline_raw(self, route_id, pipeline, lifecycle).await
    }

    async fn execute_runtime_command(
        &self,
        cmd: camel_api::RuntimeCommand,
    ) -> Result<camel_api::RuntimeCommandResult, CamelError> {
        RuntimeExecutionHandle::execute_runtime_command(self, cmd).await
    }

    async fn runtime_route_status(&self, route_id: &str) -> Result<Option<String>, CamelError> {
        RuntimeExecutionHandle::runtime_route_status(self, route_id).await
    }

    async fn in_flight_count(&self, route_id: &str) -> Result<u64, CamelError> {
        RuntimeExecutionHandle::in_flight_count(self, route_id).await
    }

    async fn route_has_lifecycle(&self, route_id: &str) -> bool {
        RuntimeExecutionHandle::route_has_lifecycle(self, route_id).await
    }

    #[cfg(test)]
    fn take_test_lifecycle_inject(
        &self,
    ) -> Option<Vec<std::sync::Arc<dyn camel_api::StepLifecycle>>> {
        self.test_lifecycle_inject.lock().unwrap().take()
    }
}

impl CamelContext {
    pub fn builder() -> CamelContextBuilder {
        CamelContextBuilder::new()
    }

    /// The host profile this context admits routes against.
    #[must_use]
    pub fn host_profile(&self) -> &HostProfile {
        &self.host_profile
    }

    #[cfg(test)]
    pub(crate) fn route_controller_handle_for_test(&self) -> &RouteControllerHandle {
        &self.route_controller
    }

    /// Set a global error handler applied to all routes without a per-route handler.
    ///
    /// A replacement is new code from the walk's point of view, so the
    /// declaration installed with the previous handler lapses to unknown; use
    /// [`set_error_handler_classified`](Self::set_error_handler_classified) to
    /// install a replacement together with its declaration.
    pub async fn set_error_handler(&mut self, config: ErrorHandlerConfig) {
        let _ = self.route_controller.set_error_handler(config).await;
    }

    /// Set a global error handler together with the host requirements it
    /// declares.
    ///
    /// The declaration is consulted at admission only for routes that rely on
    /// the handler (no handler of their own).
    pub async fn set_error_handler_classified(
        &mut self,
        config: ErrorHandlerConfig,
        requirements: HostRequirements,
    ) {
        let _ = self
            .route_controller
            .set_error_handler_classified(config, requirements)
            .await;
    }

    /// Install per-bind public-exposure acknowledgements (ADR-0061).
    /// Built by the CLI from `CamelConfig.binds`; the per-bind gate fails
    /// closed on non-loopback binds until acknowledged.
    pub async fn set_bind_exposure_acks(
        &mut self,
        acks: crate::lifecycle::adapters::route_controller_trait::BindExposureAcks,
    ) {
        let _ = self.route_controller.set_bind_exposure_acks(acks).await;
    }

    /// Enable or disable tracing globally.
    pub async fn set_tracing(&mut self, enabled: bool) {
        let config = TracerConfig {
            enabled,
            ..Default::default()
        };
        // Keep the lever snapshot in lockstep with what is forwarded
        // (this path resets the levers to their defaults).
        self.metrics_levers = config.metrics_levers.clone();
        let _ = self.route_controller.set_tracer_config(config).await;
    }

    /// Configure tracing with full config.
    pub async fn set_tracer_config(&mut self, config: TracerConfig) {
        // Snapshot the levers for the sync `component_metric_levers`
        // surface before the config moves into the controller actor.
        self.metrics_levers = config.metrics_levers.clone();
        let _ = self.route_controller.set_tracer_config(config).await;
    }

    /// Builder-style: enable tracing with default config.
    pub async fn with_tracing(mut self) -> Self {
        self.set_tracing(true).await;
        self
    }

    /// Builder-style: configure tracing with custom config.
    /// Note: tracing subscriber initialization (stdout/file output) is handled
    /// separately via init_tracing_subscriber (called in camel-config bridge).
    pub async fn with_tracer_config(mut self, config: TracerConfig) -> Self {
        self.set_tracer_config(config).await;
        self
    }

    /// Register a lifecycle service (Apache Camel: addService pattern)
    ///
    /// For services exposing `as_function_invoker()`, the invoker is propagated
    /// to the route controller so that subsequent route definitions with function
    /// steps work correctly.
    ///
    /// Prefer [`CamelContextBuilder::with_lifecycle`] when possible, which wires
    /// the invoker at build time before any routes are added.
    pub fn with_lifecycle<L: Lifecycle + 'static>(mut self, service: L) -> Self {
        self.add_lifecycle(service);
        self
    }

    /// `&mut self` sibling of [`Self::with_lifecycle`]: register a lifecycle
    /// service on a context the caller still owns. Required by the
    /// `camel_bundles::boot` path (ADR-0069 section 10), which receives a
    /// `&mut CamelContext` and cannot run the consuming builder.
    pub fn add_lifecycle<L: Lifecycle + 'static>(&mut self, service: L) {
        if let Some(collector) = service.as_metrics_collector() {
            // Late-bound registration (compose, never replace): the shared
            // handle fans the collector into every emission path seeded at
            // build time — context slot, controller tracer path, RuntimeBus.
            self.metrics.register(collector);
            // The composite does not replay past observations to a newly
            // registered collector, so re-publish the identity gauges: a
            // collector wired post-build (e.g. configure_context's
            // PrometheusService) still reports build info and uptime.
            self.metrics
                .record_build_info(self.build_version, self.build_git_sha);
            self.metrics
                .record_uptime(self.build_started_at.elapsed().as_secs_f64());
        }
        if let Some(invoker) = service.as_function_invoker() {
            self.function_invoker = Some(invoker.clone());
            if let Err(e) = self.route_controller.try_set_function_invoker(invoker) {
                tracing::debug!("Failed to propagate function invoker to route controller: {e}");
            }
        }

        self.services.push(Box::new(service));
    }

    /// Register a component with this context.
    ///
    /// Delegates to [`register_component_dyn`](Self::register_component_dyn)
    /// so metadata harvesting happens regardless of which entry point
    /// is used.
    pub fn register_component<C: Component + 'static>(&mut self, component: C) {
        self.register_component_dyn(Arc::new(component));
    }

    /// Install route send-point interception rules (pre-first-use only).
    ///
    /// Returns `CamelError::Config` once frozen: after the first route is
    /// registered or the context is started, compiled pipelines have
    /// captured the rule set and it cannot change. Builder-time rules via
    /// [`CamelContextBuilder::with_intercept_rules`] bypass this gate.
    pub async fn set_intercept_rules(&self, rules: InterceptRules) -> Result<(), CamelError> {
        self.route_controller.set_intercept_rules(rules).await
    }

    /// Register a startup `ConfigCheck` to be evaluated at the head of
    /// [`start()`](Self::start). Established by ADR-0033.
    ///
    /// Checks are drained and executed synchronously before any route consumer
    /// is started. If any check returns `Err`, `start()` fails closed with
    /// `CamelError::Config(_)` and no route is started. The check list is
    /// consumed (moved) during `start()` so this method may be called multiple
    /// times to register an arbitrary number of checks.
    pub fn add_startup_check(&mut self, check: Box<dyn ConfigCheck>) {
        self.startup_checks.push(check);
    }

    /// Register a language with this context, keyed by name.
    ///
    /// Returns `Err(LanguageRegistryError::AlreadyRegistered)` if a language
    /// with the same name is already registered. Use
    /// [`resolve_language`](Self::resolve_language) to check before
    /// registering, or choose a distinct name.
    pub fn register_language(
        &mut self,
        name: impl Into<String>,
        lang: Box<dyn Language>,
    ) -> Result<(), LanguageRegistryError> {
        self.register_language_classified(name, lang, HostRequirements::Unknown)
    }

    /// Register a language with this context, keyed by name, recording the
    /// host requirements it declares.
    ///
    /// Mirrors [`register_language`](Self::register_language) exactly: the
    /// same error, and the same duplicate contract. The declaration travels
    /// with the entry, so the named-extension lookup returns it for `name`;
    /// the name alone never carries a claim. A custom implementation
    /// registered under a built-in spelling keeps its `Registered` origin.
    pub fn register_language_classified(
        &mut self,
        name: impl Into<String>,
        lang: Box<dyn Language>,
        requirements: HostRequirements,
    ) -> Result<(), LanguageRegistryError> {
        let name = name.into();
        let mut languages = self
            .languages
            .lock()
            .expect("mutex poisoned: another thread panicked while holding this lock"); // allow-unwrap
        if languages.contains_key(&name) {
            return Err(LanguageRegistryError::AlreadyRegistered { name });
        }
        languages.insert(
            name,
            LanguageEntry::new(Arc::from(lang), LanguageOrigin::Registered, requirements),
        );
        Ok(())
    }

    /// Resolve a language by name. Returns `None` if not registered.
    pub fn resolve_language(&self, name: &str) -> Option<Arc<dyn Language>> {
        let languages = self
            .languages
            .lock()
            .expect("mutex poisoned: another thread panicked while holding this lock"); // allow-unwrap
        languages
            .get(name)
            .map(|entry| Arc::clone(entry.language()))
    }

    /// Add a route definition to this context.
    ///
    /// The route must have an ID. Steps are resolved immediately using registered components.
    pub async fn add_route_definition(
        &self,
        definition: RouteDefinition,
    ) -> Result<(), CamelError> {
        use crate::lifecycle::application::ports::RouteRegistrationPort;
        debug!(
            from = definition.from_uri(),
            route_id = %definition.route_id(),
            "Adding route definition"
        );
        self.runtime.register_route(definition).await
    }

    /// Access the component registry.
    pub fn registry(&self) -> std::sync::MutexGuard<'_, Registry> {
        self.registry
            .lock()
            .expect("mutex poisoned: another thread panicked while holding this lock") // allow-unwrap
    }

    /// Access the shared component registry Arc.
    pub fn registry_arc(&self) -> Arc<std::sync::Mutex<Registry>> {
        Arc::clone(&self.registry)
    }

    /// Get runtime execution handle for file-watcher integrations.
    pub fn runtime_execution_handle(&self) -> RuntimeExecutionHandle {
        RuntimeExecutionHandle {
            controller: self.route_controller.clone(),
            runtime: Arc::clone(&self.runtime),
            function_invoker: self.function_invoker.clone(),
            #[cfg(test)]
            test_lifecycle_inject: Arc::new(std::sync::Mutex::new(None)),
        }
    }

    /// Get the metrics collector (the shared late-bound handle).
    pub fn metrics(&self) -> Arc<dyn MetricsCollector> {
        Arc::clone(&self.metrics) as Arc<dyn MetricsCollector>
    }

    /// Canonical accepted-not-completed count for the whole context
    /// (drainclaim): the number of exchanges accepted through a counted
    /// path (seda enqueue, `ConsumerContext::send`, inline dispatch)
    /// whose pipelines have not completed yet.
    ///
    /// A single atomic load — the drain verdict is linearizable by
    /// construction; a read of zero states that no counted exchange is
    /// awaiting completion. Distinct from the per-route `drain_in_flight`
    /// stop-bookkeeping (ADR-0043), which is untouched.
    pub fn total_in_flight(&self) -> u64 {
        self.in_flight_total.total()
    }

    /// Clone of the shared in-flight gauge (drainclaim): the runner seam
    /// for notification-based settle — await `idle()` for the zero
    /// transition instead of polling [`Self::total_in_flight`].
    pub fn in_flight_gauge(&self) -> Arc<InFlightGauge> {
        Arc::clone(&self.in_flight_total)
    }

    /// Get the platform service.
    pub fn platform_service(&self) -> Arc<dyn PlatformService> {
        Arc::clone(&self.platform_service)
    }

    /// Get the readiness gate port.
    pub fn readiness_gate(&self) -> Arc<dyn ReadinessGate> {
        self.platform_service.readiness_gate()
    }

    /// Get the platform identity.
    pub fn platform_identity(&self) -> PlatformIdentity {
        self.platform_service.identity()
    }

    /// Get the leadership service port.
    pub fn leadership(&self) -> Arc<dyn camel_api::LeadershipService> {
        self.platform_service.leadership()
    }

    /// Get runtime command/query bus handle.
    pub fn runtime(&self) -> Arc<dyn camel_api::RuntimeHandle> {
        self.runtime.clone()
    }

    /// Transaction-manager registry used by canonical route lowering.
    ///
    /// Read-only handle: boot registers one manager per catalog datasource
    /// (sqltrans-exec step 9). A canonical `transacted` block on a registered
    /// datasource passes the load walk and lowers to a running segment at
    /// route compile (executor slice, bd rc-ggo3d).
    pub fn transaction_registry(&self) -> Arc<crate::TransactionManagerRegistry> {
        self.runtime.transaction_registry()
    }

    /// Register the [`camel_api::TransactionManager`] for `datasource`.
    ///
    /// Duplicate-rejecting: the existing manager is preserved and
    /// [`crate::RegistryError::AlreadyRegistered`] is returned. Bundle boot
    /// calls this once per catalog datasource.
    pub fn register_transaction_manager(
        &self,
        datasource: impl Into<String>,
        manager: Arc<dyn camel_api::TransactionManager>,
    ) -> Result<(), crate::RegistryError> {
        self.runtime
            .register_transaction_manager(datasource, manager)
    }

    /// Install the boot's datasource catalog for transaction URL resolution.
    ///
    /// Canonical lowering resolves a `transacted` block's datasource URL
    /// through this catalog; without it the dialect stage stays fail-closed
    /// with `DialectUnprovable` naming the datasource.
    pub fn install_datasource_catalog(
        &self,
        catalog: Arc<dyn camel_api::datasource::DatasourceCatalog>,
    ) -> Result<(), CamelError> {
        self.runtime.install_datasource_catalog(catalog)
    }

    /// Build a producer context wired to this runtime.
    pub fn producer_context(&self) -> camel_api::ProducerContext {
        camel_api::ProducerContext::new().with_runtime(self.runtime())
    }

    /// Query route status via runtime read-model.
    pub async fn runtime_route_status(&self, route_id: &str) -> Result<Option<String>, CamelError> {
        match self
            .runtime()
            .ask(camel_api::RuntimeQuery::GetRouteStatus {
                route_id: route_id.to_string(),
            })
            .await
        {
            Ok(camel_api::RuntimeQueryResult::RouteStatus { status, .. }) => Ok(Some(status)),
            Ok(_) => Err(CamelError::RouteError(
                "unexpected runtime query response for route status".to_string(),
            )),
            Err(CamelError::RouteError(msg)) if msg.contains("not found") => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Start all routes. Each route's consumer will begin producing exchanges.
    ///
    /// Only routes with `auto_startup == true` will be started, in order of their
    /// `startup_order` (lower values start first).
    ///
    /// Algorithm lives in `lifecycle::application::context_lifecycle::start_context`
    /// (Tier C C2). Public signature is unchanged.
    pub async fn start(&mut self) -> Result<(), CamelError> {
        crate::lifecycle::application::context_lifecycle::start_context(
            &mut self.services,
            &mut self.startup_checks,
            &self.runtime,
            &self.route_controller,
            &mut self.cancel_token,
            &self.shutdown_token_slot,
        )
        .await?;
        // Trip the intercept-rules freeze so it applies even with zero
        // routes. A failed `start_context` above returns early — a failed
        // start does not freeze.
        self.route_controller.mark_started().await
    }

    /// Graceful shutdown with default 30-second timeout.
    pub async fn stop(&mut self) -> Result<(), CamelError> {
        self.stop_timeout(self.shutdown_timeout).await
    }

    /// Graceful shutdown with custom timeout.
    ///
    /// Note: The timeout parameter is currently not propagated to the
    /// RouteController's per-route shutdown timeout. The RouteController
    /// uses a hardcoded 5-second default (`DEFAULT_SHUTDOWN_TIMEOUT`).
    /// Full propagation is planned for a future version.
    ///
    /// Algorithm lives in `lifecycle::application::context_lifecycle::stop_context`
    /// (Tier C C2). Public signature is unchanged.
    pub async fn stop_timeout(&mut self, _timeout: std::time::Duration) -> Result<(), CamelError> {
        crate::lifecycle::application::context_lifecycle::stop_context(
            &self.cancel_token,
            &mut self.supervision_join,
            &self.runtime,
            &self.route_controller,
            &mut self.services,
            self.drain_timeout,
        )
        .await
    }

    /// Get the graceful shutdown timeout used by [`stop()`](Self::stop).
    pub fn shutdown_timeout(&self) -> std::time::Duration {
        self.shutdown_timeout
    }

    /// Set the graceful shutdown timeout used by [`stop()`](Self::stop).
    pub fn set_shutdown_timeout(&mut self, timeout: std::time::Duration) {
        self.shutdown_timeout = timeout;
    }

    /// Get the graceful drain budget propagated to route consumers on
    /// [`stop()`](Self::stop). Defaults to 10 seconds, mirroring
    /// camel-config's `default_drain_timeout_ms`.
    pub fn drain_timeout(&self) -> std::time::Duration {
        self.drain_timeout
    }

    /// Set the graceful drain budget propagated to route consumers on
    /// [`stop()`](Self::stop).
    pub fn set_drain_timeout(&mut self, timeout: std::time::Duration) {
        self.drain_timeout = timeout;
    }

    /// Test-only: take the actor join handle out of the context.
    /// Used to verify the actor exits gracefully after stop().
    #[cfg(test)]
    pub(crate) fn take_actor_join(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        self.actor_join.take()
    }

    /// Immediate abort — kills all tasks without draining.
    ///
    /// Algorithm lives in `lifecycle::application::context_lifecycle::abort_context`
    /// (Tier C C2). Public signature is unchanged. The use-case routes
    /// through `RouteOrderingPort` + `RouteDestructiveTeardownPort`; the
    /// same underlying `RouteControllerHandle` is passed twice as both
    /// trait objects.
    pub async fn abort(&mut self) {
        crate::lifecycle::application::context_lifecycle::abort_context(
            &self.cancel_token,
            &mut self.supervision_join,
            &self.runtime,
            &self.route_controller as &dyn crate::lifecycle::application::ports::RouteOrderingPort,
            &self.route_controller
                as &dyn crate::lifecycle::application::ports::RouteDestructiveTeardownPort,
            &mut self.services,
            self.health_registry.cancel_token(),
            &mut self.actor_join,
        )
        .await
    }

    /// Check health status of all registered services and lifecycle services.
    pub async fn health_check(&self) -> HealthReport {
        use camel_api::HealthSource;
        self.health_report().await
    }

    pub fn health_registry(&self) -> Arc<HealthCheckRegistry> {
        Arc::clone(&self.health_registry)
    }

    /// Store a component config. Overwrites any previously stored config of the same type.
    pub fn set_component_config<T: 'static + Send + Sync>(&mut self, config: T) {
        self.component_configs
            .insert(TypeId::of::<T>(), Box::new(config));
    }

    /// Retrieve a stored component config by type. Returns None if not stored.
    pub fn get_component_config<T: 'static + Send + Sync>(&self) -> Option<&T> {
        self.component_configs
            .get(&TypeId::of::<T>())
            .and_then(|b| b.downcast_ref::<T>())
    }

    // --- Component Metadata ---

    /// Get a component's harvested metadata by URI scheme.
    pub fn component_metadata(&self, scheme: &str) -> Option<ComponentMetadata> {
        self.registry.lock().ok()?.get_metadata(scheme)
    }

    /// Get metadata for every registered component.
    pub fn all_component_metadata(&self) -> Vec<ComponentMetadata> {
        self.registry
            .lock()
            .expect("mutex poisoned: another thread panicked while holding this lock") // allow-unwrap
            .all_metadata()
    }

    /// Get a metadata catalog handle implementing
    /// [`ComponentMetadataCatalog`](camel_api::component_metadata::ComponentMetadataCatalog).
    ///
    /// The returned handle shares the same `Arc<Mutex<Registry>>` as the
    /// context, so registrations made through one are visible through the
    /// other.
    pub fn metadata_catalog(
        &self,
    ) -> crate::component_metadata_catalog::RuntimeComponentMetadataCatalog {
        crate::component_metadata_catalog::RuntimeComponentMetadataCatalog::new(Arc::clone(
            &self.registry,
        ))
    }

    // --- Route Template Registry (data-only) ---

    /// Register a route template specification.
    ///
    /// Returns `Err(CamelError)` if a template with the same ID is already registered.
    pub fn add_route_template(&self, spec: RouteTemplateSpec) -> Result<(), CamelError> {
        self.template_registry.register(spec)
    }

    /// Retrieve a route template specification by its ID.
    pub fn get_route_template(&self, id: &str) -> Option<RouteTemplateSpec> {
        self.template_registry.get(id)
    }

    /// Return all registered template IDs.
    pub fn template_ids(&self) -> Vec<String> {
        self.template_registry.template_ids()
    }

    /// Record a newly instantiated template instance.
    pub fn record_template_instance(&self, record: TemplateInstanceRecord) {
        self.template_registry.record_instance(record)
    }

    /// Return all instance records for a given template ID.
    pub fn template_instances(&self, template_id: &str) -> Vec<TemplateInstanceRecord> {
        self.template_registry.instances(template_id)
    }

    // --- Idempotent Repository Registry ---

    /// Register an idempotent repository.
    ///
    /// Records the repository with [`HostRequirements::Unknown`]; a
    /// restricted host profile rejects routes bound to an undeclared entry as
    /// unclassified. Returns `Err(RegistryError::AlreadyRegistered)` if a
    /// repository with the same name is already registered.
    pub fn register_idempotent_repository(
        &mut self,
        name: impl Into<String>,
        repo: Arc<dyn camel_api::IdempotentRepository>,
    ) -> Result<(), RegistryError> {
        self.idempotent_repositories
            .register(name, Arc::new(IdempotentRepositoryEntry::unknown(repo)))
    }

    /// Register an idempotent repository together with its declared host
    /// requirements.
    ///
    /// Plain [`register_idempotent_repository`](Self::register_idempotent_repository)
    /// registration records [`HostRequirements::Unknown`]; a restricted host
    /// profile rejects a route bound to an undeclared entry as unclassified.
    ///
    /// # Errors
    ///
    /// Returns `Err(RegistryError::AlreadyRegistered)` if a repository with
    /// the same name is already registered. The original object and its
    /// declaration are preserved.
    pub fn register_idempotent_repository_classified(
        &mut self,
        name: impl Into<String>,
        repo: Arc<dyn camel_api::IdempotentRepository>,
        requirements: HostRequirements,
    ) -> Result<(), RegistryError> {
        self.idempotent_repositories
            .register_classified(name, repo, requirements)
    }

    /// Retrieve an idempotent repository by name.
    pub fn idempotent_repository(
        &self,
        name: &str,
    ) -> Option<Arc<dyn camel_api::IdempotentRepository>> {
        self.idempotent_repositories.repository(name)
    }

    // --- Claim Check Repository Registry ---

    /// Register a claim check repository.
    ///
    /// Returns `Err(RegistryError::AlreadyRegistered)` if a repository with
    /// the same name is already registered.
    pub fn register_claim_check_repository(
        &mut self,
        name: impl Into<String>,
        repo: Arc<dyn camel_api::ClaimCheckRepository>,
    ) -> Result<(), RegistryError> {
        self.claim_check_repositories.register(name, repo)
    }

    /// Retrieve a claim check repository by name.
    pub fn claim_check_repository(
        &self,
        name: &str,
    ) -> Option<Arc<dyn camel_api::ClaimCheckRepository>> {
        self.claim_check_repositories.get(name)
    }

    // --- Cache Repository Registry ---

    /// Register a cache repository.
    ///
    /// Returns `Err(RegistryError::AlreadyRegistered)` if a repository with
    /// the same name is already registered.
    pub fn register_cache_repository(
        &mut self,
        name: impl Into<String>,
        repo: Arc<dyn camel_api::CacheRepository>,
    ) -> Result<(), RegistryError> {
        self.cache_repositories.register(name, repo)
    }

    /// Replace an existing cache repository, returning the evicted value.
    ///
    /// Returns `None` if no repository was registered under `name`.
    pub fn replace_cache_repository(
        &mut self,
        name: impl Into<String>,
        repo: Arc<dyn camel_api::CacheRepository>,
    ) -> Option<Arc<dyn camel_api::CacheRepository>> {
        self.cache_repositories.register_or_replace(name, repo)
    }

    /// Retrieve a cache repository by name.
    pub fn cache_repository(&self, name: &str) -> Option<Arc<dyn camel_api::CacheRepository>> {
        self.cache_repositories.get(name)
    }

    /// Access the shutdown cancellation token.
    ///
    /// Repositories that need to bind background sweep tasks to context
    /// shutdown (e.g. `RedbCacheRepository`) can `child_token()` from this.
    pub fn shutdown_token(&self) -> CancellationToken {
        self.cancel_token.clone()
    }

    /// Access the shutdown-token slot that mirrors
    /// [`shutdown_token()`](Self::shutdown_token).
    ///
    /// The slot is seeded at build time with the initial token and
    /// re-written by every [`start()`](Self::start), immediately adjacent
    /// to the Runtime token reset so the two cannot drift. Hand it to
    /// `RegistryComponentContext::with_shutdown_slot` when constructing
    /// adapter contexts that must resolve the CURRENT boot's shutdown
    /// token across stop/start cycles. The returned `Arc` shares the
    /// slot, not the context: it does not keep the context alive.
    pub fn shutdown_token_slot(&self) -> Arc<std::sync::Mutex<CancellationToken>> {
        Arc::clone(&self.shutdown_token_slot)
    }
}

/// Dropping the context is a NON-graceful termination of the controller
/// actor and supervision tasks: both background tasks are aborted, so an
/// outstanding controller command is interrupted at its await point (the
/// same cancellation class as [`abort()`](Self::abort); ADR-0018
/// sequencing is not extended to the drop path). Route and service
/// teardown remains the caller's [`stop()`](Self::stop) responsibility.
/// [`stop()`](Self::stop) → [`start()`](Self::start) restart semantics are
/// unchanged, because Drop fires only when the context value itself is
/// discarded — a stopped-but-alive context keeps its actor for restart.
/// If a join handle was already taken (e.g. via the test-only
/// `take_actor_join`), the corresponding
/// `Option` is `None` and Drop skips it.
impl Drop for CamelContext {
    fn drop(&mut self) {
        if let Some(handle) = self.actor_join.take() {
            handle.abort();
        }
        if let Some(handle) = self.supervision_join.take() {
            handle.abort();
        }
    }
}

impl NamedExtensions for CamelContext {
    fn resolve(&self, kind: ExtensionKind, name: &str) -> ResolvedExtension {
        // The shared rule implementations live in `host_profile`; both
        // lookups delegate there so a bean, language or idempotent-repository
        // name resolves the same way wherever admission reads it.
        match kind {
            ExtensionKind::IdempotentRepository => {
                resolve_idempotent_entry(&self.idempotent_repositories, name)
            }
            ExtensionKind::Bean | ExtensionKind::Language => {
                resolve_named_extension(&self.languages, &self.beans, kind, name)
            }
        }
    }
}

impl ComponentRegistrar for CamelContext {
    fn register_component_dyn(&mut self, component: Arc<dyn Component>) {
        let scheme = component.scheme().to_string();
        self.registry
            .lock()
            .expect("mutex poisoned: another thread panicked while holding this lock") // allow-unwrap
            .register(component);
        trace!(scheme, "Registered component");
    }
}

impl ComponentContext for CamelContext {
    fn resolve_component(&self, scheme: &str) -> Option<Arc<dyn Component>> {
        self.registry.lock().ok()?.get(scheme)
    }

    fn resolve_language(&self, name: &str) -> Option<Arc<dyn Language>> {
        self.languages
            .lock()
            .ok()?
            .get(name)
            .map(|entry| Arc::clone(entry.language()))
    }

    fn metrics(&self) -> Arc<dyn MetricsCollector> {
        Arc::clone(&self.metrics) as Arc<dyn MetricsCollector>
    }

    /// Snapshot of the `[observability.metrics].components` levers
    /// (dashboard-observability Task 4.1): gates only the uniform
    /// component-operations family offered through
    /// `RuntimeObservability::component_metrics(component)`. Error-family
    /// emission is never lever-gated, so it is not part of this flag.
    fn component_metric_levers(&self) -> camel_api::ComponentMetricsLevers {
        self.metrics_levers.component_metrics_levers()
    }

    fn health(&self) -> Arc<dyn camel_component_api::HealthCheckRegistry> {
        // The concrete HealthCheckRegistry struct implements the trait via
        // the impl added in health_registry.rs.
        Arc::clone(&self.health_registry) as Arc<dyn camel_component_api::HealthCheckRegistry>
    }

    fn platform_service(&self) -> Arc<dyn PlatformService> {
        Arc::clone(&self.platform_service)
    }

    fn register_route_health_check(
        &self,
        route_id: &str,
        check: Arc<dyn camel_api::AsyncHealthCheck>,
    ) {
        self.health_registry.register_for_route(route_id, check);
    }

    fn unregister_route_health_check(&self, route_id: &str) {
        self.health_registry.unregister_for_route(route_id);
    }

    /// The context-global accepted-not-completed gauge (drainclaim):
    /// producers created through this context capture it once at
    /// `create_producer` and mint `InFlightClaim`s against it.
    fn in_flight_counter(&self) -> Option<Arc<InFlightGauge>> {
        Some(Arc::clone(&self.in_flight_total))
    }

    /// The Runtime-owned shutdown token, so producer-side and
    /// processor-side code (which has no `ConsumerContext`) observes
    /// Runtime shutdown through the `ComponentContext` surface.
    fn shutdown_token(&self) -> Option<CancellationToken> {
        Some(CamelContext::shutdown_token(self))
    }
}

#[async_trait::async_trait]
impl camel_api::HealthSource for CamelContext {
    async fn liveness(&self) -> camel_api::HealthStatus {
        let has_failed = self
            .services
            .iter()
            .any(|s| s.status() == camel_api::ServiceStatus::Failed);
        if has_failed {
            camel_api::HealthStatus::Unhealthy
        } else {
            camel_api::HealthStatus::Healthy
        }
    }

    async fn readiness(&self) -> camel_api::HealthStatus {
        let has_failed = self
            .services
            .iter()
            .any(|s| s.status() == camel_api::ServiceStatus::Failed);
        if has_failed {
            return camel_api::HealthStatus::Unhealthy;
        }
        let has_stopped = self
            .services
            .iter()
            .any(|s| s.status() == camel_api::ServiceStatus::Stopped);
        if has_stopped {
            return camel_api::HealthStatus::Degraded;
        }
        self.health_registry.check_all().await.status
    }

    async fn health_report(&self) -> camel_api::HealthReport {
        let mut report = self.health_registry.check_all().await;
        let mut worst = report.status;
        for service in &self.services {
            let svc_status = service.status();
            let health = match svc_status {
                camel_api::ServiceStatus::Started => camel_api::HealthStatus::Healthy,
                camel_api::ServiceStatus::Stopped => camel_api::HealthStatus::Degraded,
                camel_api::ServiceStatus::Failed => camel_api::HealthStatus::Unhealthy,
                // Forward-safe fail-closed: an unknown future ServiceStatus keeps
                // the pod NotReady (no traffic) rather than guessing Degraded.
                _ => camel_api::HealthStatus::Unhealthy,
            };
            if matches!(worst, camel_api::HealthStatus::Healthy)
                && matches!(
                    health,
                    camel_api::HealthStatus::Degraded | camel_api::HealthStatus::Unhealthy
                )
            {
                worst = health;
            }
            if matches!(worst, camel_api::HealthStatus::Degraded)
                && matches!(health, camel_api::HealthStatus::Unhealthy)
            {
                worst = health;
            }
            report.services.push(camel_api::ServiceHealth {
                name: service.name().to_string(),
                status: svc_status,
                message: None,
            });
        }
        report.status = worst;
        report
    }

    async fn startup(&self) -> camel_api::HealthStatus {
        camel_api::HealthStatus::Healthy
    }
}

#[cfg(test)]
#[path = "context_tests.rs"]
mod context_tests;
