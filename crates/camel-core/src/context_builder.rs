use std::collections::HashMap;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

use camel_api::{
    BranchConcurrency, CamelError, FunctionInvoker, HostCapability, HostRequirements,
    InFlightGauge, Lifecycle, MetricsCollector, MetricsHandle, NoopPlatformService,
    PlatformService, SupervisionConfig,
};
use camel_language_api::Language;
use camel_processor::aggregator::{EngineLanguageKind, LanguageEntry};

use super::context::{CamelContext, FromParts};
use crate::cache::memory::MemoryCacheRepository;
use crate::claim_check::memory_repository::MemoryClaimCheckRepository;
use crate::health_registry::HealthCheckRegistry;
use crate::host_profile::HostProfile;
use crate::idempotent::memory_repository::MemoryIdempotentRepository;
use crate::intercept::InterceptRules;
use crate::lifecycle::adapters::RuntimeExecutionAdapter;
use crate::lifecycle::adapters::controller_actor::{
    RouteControllerHandle, spawn_controller_actor, spawn_supervision_task,
};
use crate::lifecycle::adapters::route_controller::{
    DefaultRouteController, SharedLanguageRegistry,
};
use crate::lifecycle::application::ports::RuntimeExecutionPort;
use crate::lifecycle::application::runtime_bus::RuntimeBus;
use crate::registry::{
    CacheRegistry, ClaimCheckRegistry, IdempotentRegistry, IdempotentRepositoryEntry,
};
use crate::shared::components::domain::Registry;
use crate::startup_validation::ConfigCheck;
use crate::template::TemplateRegistry;

type ExecutionFactory =
    Arc<dyn Fn(RouteControllerHandle) -> Arc<dyn RuntimeExecutionPort> + Send + Sync>;

pub struct CamelContextBuilder {
    registry: Option<Arc<std::sync::Mutex<Registry>>>,
    languages: Option<SharedLanguageRegistry>,
    metrics: Option<Arc<dyn MetricsCollector>>,
    // Platform ports
    platform_service: Option<Arc<dyn PlatformService>>,
    supervision_config: Option<SupervisionConfig>,
    runtime_store: Option<crate::lifecycle::adapters::InMemoryRuntimeStore>,
    shutdown_timeout: std::time::Duration,
    drain_timeout: std::time::Duration,
    beans: Option<Arc<std::sync::Mutex<camel_bean::BeanRegistry>>>,
    function_invoker: Option<Arc<dyn FunctionInvoker>>,
    lifecycle_services: Vec<Box<dyn Lifecycle>>,
    execution_factory: Option<ExecutionFactory>,
    health_registry: Option<Arc<HealthCheckRegistry>>,
    template_registry: Option<Arc<TemplateRegistry>>,
    intercept_rules: Option<InterceptRules>,
    host_profile: HostProfile,
    branch_concurrency: BranchConcurrency,
}

/// Push `camel_uptime_seconds` onto the collector every 60s.
///
/// The Prometheus endpoint is pull-based — no periodic path in
/// camel-prometheus reaches the collector — so the runtime pushes the
/// gauge itself. The task exits when `shutdown` (the context's token)
/// fires; uptime is anchored at `started` (context build time), so the
/// first scrape after a restart reads near zero.
fn spawn_uptime_refresh(
    metrics: Arc<dyn MetricsCollector>,
    shutdown: CancellationToken,
    started: std::time::Instant,
) {
    tokio::spawn(async move {
        // The interval's first tick fires immediately; uptime was already
        // recorded once at build, so consume it and refresh every 60s after.
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
        interval.tick().await;
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                _ = interval.tick() => {
                    metrics.record_uptime(started.elapsed().as_secs_f64());
                }
            }
        }
    });
}

impl CamelContextBuilder {
    pub fn new() -> Self {
        Self {
            registry: None,
            languages: None,
            metrics: None,
            platform_service: None,
            supervision_config: None,
            runtime_store: None,
            shutdown_timeout: std::time::Duration::from_secs(5),
            drain_timeout: std::time::Duration::from_secs(10),
            beans: None,
            function_invoker: None,
            lifecycle_services: Vec::new(),
            execution_factory: None,
            health_registry: None,
            template_registry: None,
            intercept_rules: None,
            host_profile: HostProfile::default(),
            branch_concurrency: BranchConcurrency::Tasks,
        }
    }

    pub fn registry(mut self, registry: Arc<std::sync::Mutex<Registry>>) -> Self {
        self.registry = Some(registry);
        self
    }

    pub fn languages(mut self, languages: SharedLanguageRegistry) -> Self {
        self.languages = Some(languages);
        self
    }

    /// Install the host profile this context admits routes against.
    ///
    /// Defaults to [`HostProfile::native`]: open-world admission that never
    /// rejects. The profile flows into the route controller and the compiler;
    /// named extension points resolve through the context's live registries
    /// at admission time.
    pub fn host_profile(mut self, profile: HostProfile) -> Self {
        self.host_profile = profile;
        self
    }

    /// Set the host-selected branch execution mode for parallel EIPs.
    ///
    /// An independent setting, never inferred from the ambient runtime.
    /// Defaults to [`BranchConcurrency::Tasks`], which keeps native
    /// behaviour; [`BranchConcurrency::Cooperative`] polls branches
    /// cooperatively on the calling task.
    pub fn branch_concurrency(mut self, mode: BranchConcurrency) -> Self {
        self.branch_concurrency = mode;
        self
    }

    pub fn with_execution_factory(
        mut self,
        factory: impl Fn(RouteControllerHandle) -> Arc<dyn RuntimeExecutionPort> + Send + Sync + 'static,
    ) -> Self {
        self.execution_factory = Some(Arc::new(factory));
        self
    }

    pub fn metrics(mut self, metrics: Arc<dyn MetricsCollector>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    /// Set a custom platform service.
    pub fn platform_service(mut self, platform_service: Arc<dyn PlatformService>) -> Self {
        self.platform_service = Some(platform_service);
        self
    }

    pub fn supervision(mut self, config: SupervisionConfig) -> Self {
        self.supervision_config = Some(config);
        self
    }

    pub fn runtime_store(
        mut self,
        store: crate::lifecycle::adapters::InMemoryRuntimeStore,
    ) -> Self {
        self.runtime_store = Some(store);
        self
    }

    pub fn shutdown_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.shutdown_timeout = timeout;
        self
    }

    pub fn drain_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.drain_timeout = timeout;
        self
    }

    pub fn health_registry(mut self, registry: Arc<HealthCheckRegistry>) -> Self {
        self.health_registry = Some(registry);
        self
    }

    /// Inject a shared `BeanRegistry` for bean resolution across routes.
    pub fn beans(mut self, beans: Arc<std::sync::Mutex<camel_bean::BeanRegistry>>) -> Self {
        self.beans = Some(beans);
        self
    }

    /// Register a lifecycle service (e.g., FunctionRuntimeService) at builder time.
    ///
    /// This is the recommended path for services that need to be wired into the
    /// route controller before any routes are added. The function invoker (if any)
    /// is extracted and passed to the `DefaultRouteController` during `build()`.
    pub fn with_lifecycle<L: Lifecycle + 'static>(mut self, service: L) -> Self {
        if let Some(collector) = service.as_metrics_collector() {
            self.metrics = Some(collector);
        }
        if let Some(invoker) = service.as_function_invoker() {
            self.function_invoker = Some(invoker);
        }
        self.lifecycle_services.push(Box::new(service));
        self
    }

    /// Set a custom `TemplateRegistry` for route template storage.
    ///
    /// If not provided, a default empty registry is created during `build()`.
    pub fn template_registry(mut self, registry: Arc<TemplateRegistry>) -> Self {
        self.template_registry = Some(registry);
        self
    }

    /// Set route send-point interception rules at build time.
    ///
    /// The rules are installed on a fresh controller, where the
    /// first-use freeze cannot have tripped yet.
    pub fn with_intercept_rules(mut self, rules: InterceptRules) -> Self {
        self.intercept_rules = Some(rules);
        self
    }

    fn built_in_languages() -> SharedLanguageRegistry {
        crate::language_registry::from_config(&camel_language_api::LanguagesConfig::default())
    }

    fn build_runtime(
        controller: RouteControllerHandle,
        store: crate::lifecycle::adapters::InMemoryRuntimeStore,
        execution_factory: Option<ExecutionFactory>,
        health_registry: Arc<HealthCheckRegistry>,
        metrics: Arc<dyn MetricsCollector>,
        transaction_managers: Arc<crate::TransactionManagerRegistry>,
    ) -> Arc<RuntimeBus> {
        let execution: Arc<dyn RuntimeExecutionPort> = if let Some(factory) = execution_factory {
            factory(controller.clone())
        } else {
            Arc::new(RuntimeExecutionAdapter::new(controller))
        };
        // The store is the single choke point every RouteStatusProjection
        // write flows through (both the UoW persist path and the
        // projection-store upsert path), so seeding it with the SAME shared
        // late-bound handle keeps `camel_route_state` emission on every
        // lifecycle transition. No new collector instances.
        let store = store.with_metrics(Arc::clone(&metrics));
        Arc::new(
            RuntimeBus::new(
                Arc::new(store.clone()),
                Arc::new(store.clone()),
                Arc::new(store.clone()),
                Arc::new(store.clone()),
            )
            .with_uow(Arc::new(store))
            .with_execution(execution)
            .with_health_registry(health_registry)
            .with_metrics(metrics)
            // Share the context's ONE registry (never merge): bus and
            // controller must resolve the SAME managers (sqltrans-exec 1.2).
            .with_transaction_registry(transaction_managers),
        )
    }

    pub async fn build(self) -> Result<CamelContext, CamelError> {
        let registry = self
            .registry
            .unwrap_or_else(|| Arc::new(std::sync::Mutex::new(Registry::new())));
        let languages = self.languages.unwrap_or_else(Self::built_in_languages);
        let simple_with_resolver: Arc<dyn Language> = Arc::new(
            camel_language_simple::SimpleLanguage::with_resolver(Arc::new({
                let languages = Arc::clone(&languages);
                move |name| {
                    languages.lock().ok().and_then(|registry| {
                        registry.get(name).map(|entry| Arc::clone(entry.language()))
                    })
                }
            })),
        );
        languages
            .lock()
            .expect("mutex poisoned: another thread panicked while holding this lock") // allow-unwrap
            .insert(
                "simple".to_string(),
                // The engine's own `simple`, wrapped with the resolver — the
                // installation keeps the engine claim; replacing the entry
                // through direct map access would drop it.
                LanguageEntry::engine(simple_with_resolver, EngineLanguageKind::Simple),
            );
        // The shared late-bound metrics cell (rc-hrm1.3): created ONCE here,
        // seeded NoOp, and the SAME Arc seeds the route controller's
        // `tracer_metrics`, the RuntimeBus collector, and the CamelContext
        // slot. Collectors pre-registered via the builder (`.metrics()` or
        // `with_lifecycle`) compose into it; later registrations flow through
        // `CamelContext::with_lifecycle` without re-snapshotting.
        let metrics_handle = Arc::new(MetricsHandle::new());
        if let Some(collector) = self.metrics {
            metrics_handle.register(collector);
        }
        // Build + uptime info (dashboard-observability T3.2): emitted on the
        // shared handle so every registered collector observes them. There is
        // no vergen build script yet, so git_sha falls back to "unknown"
        // (accepted trade-off; an optional build.rs is a follow-up, not part
        // of this change).
        metrics_handle.record_build_info(
            env!("CARGO_PKG_VERSION"),
            option_env!("VERGEN_GIT_SHA").unwrap_or("unknown"),
        );
        let started_at = std::time::Instant::now();
        let cancel_token = CancellationToken::new();
        // Slot mirror of `cancel_token` (see
        // `CamelContext::shutdown_token_slot`): seeded with a clone of the
        // SAME initial token — clones share cancellation state, so the
        // mirror matches the initial lineage exactly. `start_context`
        // rewrites both together on every boot.
        let shutdown_token_slot = Arc::new(std::sync::Mutex::new(cancel_token.clone()));
        spawn_uptime_refresh(
            Arc::clone(&metrics_handle) as Arc<dyn MetricsCollector>,
            cancel_token.clone(),
            started_at,
        );
        let platform_service = self
            .platform_service
            .unwrap_or_else(|| Arc::new(NoopPlatformService::default()));
        let health_registry = self.health_registry.unwrap_or_else(|| {
            Arc::new(HealthCheckRegistry::new(std::time::Duration::from_secs(5)))
        });

        // Default idempotent repository registry with a built-in memory repo.
        // Built BEFORE the controller so the same Arc can be shared between
        // CamelContext (user-facing register API) and DefaultRouteController
        // (compile-time repository-name resolution for the idempotent_consumer step).
        let idempotent_repositories: crate::registry::SharedIdempotentRegistry = {
            let reg = Arc::new(IdempotentRegistry::new());
            let memory = Arc::new(MemoryIdempotentRepository::new("memory"));
            // If registration fails (e.g. someone already registered "memory"),
            // it's a programming error — unwrap is safe.
            reg.register(
                "memory",
                Arc::new(IdempotentRepositoryEntry::classified(
                    memory,
                    HostRequirements::of([
                        HostCapability::MonotonicClock,
                        HostCapability::SharedState,
                    ]),
                )),
            )
            .expect("built-in memory idempotent repository registration must succeed"); // allow-unwrap
            reg
        };

        // Default claim check repository registry with a built-in memory repo.
        let claim_check_repositories: crate::registry::SharedClaimCheckRegistry = {
            let reg = Arc::new(ClaimCheckRegistry::new());
            let memory = Arc::new(MemoryClaimCheckRepository::new("memory"));
            reg.register("memory", memory)
                .expect("built-in memory claim check repository registration must succeed"); // allow-unwrap
            reg
        };

        // Default cache repository registry with a built-in memory repo.
        let cache_repositories: crate::registry::SharedCacheRegistry = {
            let reg = Arc::new(CacheRegistry::new());
            let memory = Arc::new(MemoryCacheRepository::new("memory", 10_000));
            reg.register("memory", memory)
                .expect("built-in memory cache repository registration must succeed"); // allow-unwrap
            reg
        };

        // Context-global accepted-not-completed gauge (drainclaim):
        // created ONCE here. The SAME Arc seeds the route controller
        // (consumer contexts, producer-creation contexts, the inline
        // dispatcher) and the CamelContext slot exposed through
        // `total_in_flight()` — one counter, one linearizable verdict.
        let in_flight_total = Arc::new(InFlightGauge::new());

        // ONE shared transaction-manager registry (sqltrans-exec 1.2):
        // the SAME Arc is handed to the route controller (compile-time
        // `Transacted` resolution) and the RuntimeBus (the context's
        // user-facing register API), so a manager registered on the
        // context after build() is visible to both. The bus is built
        // after the controller, hence the registry is created here and
        // pushed into each side explicitly.
        let transaction_managers: Arc<crate::TransactionManagerRegistry> =
            Arc::new(crate::TransactionManagerRegistry::new());

        let host_profile = self.host_profile;
        let mode = self.branch_concurrency;

        // ONE shared bean registry (3b.2): the SAME handle backs the route
        // compiler's `bean:` resolution AND the context's named-extension
        // lookup, so a declaration registered on either side is visible to
        // both. An unset builder slot is an empty registry, the same state the
        // controller created for itself before.
        let beans = self
            .beans
            .unwrap_or_else(|| Arc::new(std::sync::Mutex::new(camel_bean::BeanRegistry::new())));

        let (controller, actor_join, supervision_join) =
            if let Some(config) = self.supervision_config {
                let (crash_tx, crash_rx) = tokio::sync::mpsc::channel(64);
                let mut controller_impl = DefaultRouteController::with_languages_and_beans(
                    Arc::clone(&registry),
                    Arc::clone(&languages),
                    Arc::clone(&platform_service),
                    Arc::clone(&beans),
                );
                if let Some(invoker) = self.function_invoker.clone() {
                    controller_impl = controller_impl.with_function_invoker(invoker);
                }
                if let Some(rules) = self.intercept_rules.clone() {
                    controller_impl = controller_impl.with_intercept_rules(rules);
                }
                controller_impl.set_host_profile(host_profile.clone());
                controller_impl.set_branch_concurrency(mode);
                controller_impl.set_idempotent_repositories(Arc::clone(&idempotent_repositories));
                controller_impl.set_claim_check_repositories(Arc::clone(&claim_check_repositories));
                controller_impl.set_cache_repositories(Arc::clone(&cache_repositories));
                controller_impl.set_transaction_managers(Arc::clone(&transaction_managers));
                controller_impl.set_health_registry(Arc::clone(&health_registry));
                controller_impl
                    .set_tracer_metrics(Arc::clone(&metrics_handle) as Arc<dyn MetricsCollector>);
                controller_impl.set_in_flight_total(Arc::clone(&in_flight_total));
                controller_impl.set_crash_notifier(crash_tx);
                let (controller, actor_join) = spawn_controller_actor(controller_impl);
                let supervision_join = spawn_supervision_task(
                    controller.clone(),
                    config,
                    Some(Arc::clone(&metrics_handle) as Arc<dyn MetricsCollector>),
                    crash_rx,
                );
                (controller, actor_join, Some(supervision_join))
            } else {
                let mut controller_impl = DefaultRouteController::with_languages_and_beans(
                    Arc::clone(&registry),
                    Arc::clone(&languages),
                    Arc::clone(&platform_service),
                    Arc::clone(&beans),
                );
                if let Some(invoker) = self.function_invoker.clone() {
                    controller_impl = controller_impl.with_function_invoker(invoker);
                }
                if let Some(rules) = self.intercept_rules.clone() {
                    controller_impl = controller_impl.with_intercept_rules(rules);
                }
                controller_impl.set_host_profile(host_profile.clone());
                controller_impl.set_branch_concurrency(mode);
                controller_impl.set_idempotent_repositories(Arc::clone(&idempotent_repositories));
                controller_impl.set_claim_check_repositories(Arc::clone(&claim_check_repositories));
                controller_impl.set_cache_repositories(Arc::clone(&cache_repositories));
                controller_impl.set_transaction_managers(Arc::clone(&transaction_managers));
                controller_impl.set_health_registry(Arc::clone(&health_registry));
                controller_impl
                    .set_tracer_metrics(Arc::clone(&metrics_handle) as Arc<dyn MetricsCollector>);
                controller_impl.set_in_flight_total(Arc::clone(&in_flight_total));
                let (controller, actor_join) = spawn_controller_actor(controller_impl);
                (controller, actor_join, None)
            };

        let store = self.runtime_store.unwrap_or_default();
        let runtime = Self::build_runtime(
            controller.clone(),
            store,
            self.execution_factory,
            Arc::clone(&health_registry),
            Arc::clone(&metrics_handle) as Arc<dyn MetricsCollector>,
            Arc::clone(&transaction_managers),
        );
        let runtime_handle: Arc<dyn camel_api::RuntimeHandle> = runtime.clone();
        controller
            .try_set_runtime_handle(runtime_handle)
            .expect("controller actor mailbox should accept initial runtime handle"); // allow-unwrap

        let template_registry = self
            .template_registry
            .unwrap_or_else(|| Arc::new(TemplateRegistry::new()));

        Ok(CamelContext::from_parts(FromParts {
            registry,
            route_controller: controller,
            _actor_join: actor_join,
            supervision_join,
            runtime,
            cancel_token,
            shutdown_token_slot,
            metrics: metrics_handle,
            platform_service,
            languages,
            beans,
            shutdown_timeout: self.shutdown_timeout,
            drain_timeout: self.drain_timeout,
            services: self.lifecycle_services,
            health_registry,
            component_configs: HashMap::new(),
            function_invoker: self.function_invoker,
            template_registry,
            idempotent_repositories,
            claim_check_repositories,
            cache_repositories,
            startup_checks: Vec::<Box<dyn ConfigCheck>>::new(),
            build_version: env!("CARGO_PKG_VERSION"),
            build_git_sha: option_env!("VERGEN_GIT_SHA").unwrap_or("unknown"),
            build_started_at: started_at,
            in_flight_total,
            host_profile,
        }))
    }
}

impl Default for CamelContextBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_default_has_sane_timeout() {
        let builder = CamelContextBuilder::new();
        assert_eq!(builder.shutdown_timeout, std::time::Duration::from_secs(5));
    }

    #[tokio::test]
    async fn builder_registers_default_memory_idempotent_repository() {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("build context");
        let repo = ctx.idempotent_repository("memory");
        assert!(
            repo.is_some(),
            "default 'memory' idempotent repository should be registered"
        );
    }

    /// sqltrans-exec 1.2: a manager registered on the context AFTER build()
    /// is visible to the controller's compile path — bus and controller
    /// share ONE registry Arc, so the route-add compile lowers the
    /// transacted block instead of failing the (now removed) dark gate.
    #[tokio::test]
    async fn controller_sees_manager_registered_after_build() {
        use crate::lifecycle::application::route_definition::{BuilderStep, RouteDefinition};
        use camel_api::BoxProcessorExt;
        use camel_api::datasource::{DatasourceCatalog, DatasourceConfig, GetPoolFuture};

        /// Catalog serving one postgres URL for `pg` (mirrors the UrlSeam
        /// fixture in commands_tests): the walk's URL seam needs it once the
        /// manager resolves.
        struct PgCatalog;
        impl DatasourceCatalog for PgCatalog {
            fn get_config(&self, _name: &str) -> Option<DatasourceConfig> {
                Some(DatasourceConfig {
                    db_url: "postgres://localhost:5432/db".to_string(),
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
            fn get_pool<'a>(&'a self, _name: &'a str) -> GetPoolFuture<'a> {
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

        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("build context");
        let manager: Arc<dyn camel_api::TransactionManager> =
            Arc::new(crate::test_support::FakeTransactionManager::new("pg"));
        ctx.register_transaction_manager("pg", manager)
            .expect("register the pg manager after build");
        ctx.install_datasource_catalog(Arc::new(PgCatalog))
            .expect("install the pg catalog");

        let definition = RouteDefinition::new(
            "direct:start",
            vec![BuilderStep::Transacted {
                datasource: "pg".into(),
                steps: vec![BuilderStep::Processor(camel_api::OpaqueProcessor(
                    camel_api::BoxProcessor::from_fn(|ex| Box::pin(async move { Ok(ex) })),
                ))],
            }],
        )
        .with_route_id("tx-late-manager");

        ctx.add_route_definition(definition)
            .await
            .expect("a transacted block whose manager is registered must compile");
    }

    #[tokio::test]
    async fn builder_registers_default_memory_cache_repository() {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("build context");
        let repo = ctx.cache_repository("memory");
        assert!(
            repo.is_some(),
            "default 'memory' cache repository should be registered"
        );
        assert_eq!(repo.unwrap().name(), "memory");
    }

    #[test]
    fn builder_branch_concurrency_defaults_to_tasks() {
        let builder = CamelContextBuilder::new();
        assert_eq!(builder.branch_concurrency, BranchConcurrency::Tasks);
        let builder = builder.branch_concurrency(BranchConcurrency::Cooperative);
        assert_eq!(builder.branch_concurrency, BranchConcurrency::Cooperative);
    }

    #[tokio::test]
    async fn builder_defaults_to_native() {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("build context");
        assert_eq!(
            ctx.host_profile().name(),
            "native",
            "a builder without an explicit profile must install the open-world default"
        );
    }

    #[tokio::test]
    async fn restricted_profile_flows_to_controller_and_compiler() {
        use crate::lifecycle::application::route_definition::{BuilderStep, RouteDefinition};
        use camel_api::ThrottleStrategy;
        use camel_api::ThrottlerConfig;

        let profile: HostProfile = HostProfile::restricted("t")
            .with_consumer_schemes(["direct"])
            .into();
        // The factory captures the handle so this test can drive the compiler
        // leg through the same public compile seam callers use; it builds the
        // normal adapter, exactly like the default path.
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
            .expect("build context");

        assert_eq!(ctx.host_profile().name(), "t");
        // The controller-held profile is the SAME value the compiler reads
        // through `route_compiler_ext`.
        let controller = ctx.route_controller_handle_for_test();
        assert_eq!(controller.host_profile().name(), "t");

        // Compiler leg: the compile-only hook rejects a throttle route the
        // restricted profile does not provide, with the typed variant.
        let handle = captured
            .lock()
            .expect("read the captured controller handle")
            .take()
            .expect("the execution factory runs during build");
        let route = RouteDefinition::new(
            "direct:in",
            vec![BuilderStep::Throttle {
                config: ThrottlerConfig::new(5, std::time::Duration::from_secs(1))
                    .strategy(ThrottleStrategy::Reject),
                steps: vec![],
            }],
        )
        .with_route_id("compile-leg");
        let error = handle
            .compile_route_definition(route)
            .await
            .expect_err("the compiler must apply the installed restricted profile");
        assert!(
            matches!(error, CamelError::HostCapability(_)),
            "the compiler must surface the typed host-capability rejection: {error:?}"
        );
    }
}
