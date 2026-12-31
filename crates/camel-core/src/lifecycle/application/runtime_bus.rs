use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::OnceCell;

use camel_api::{
    CamelError, MetricsCollector, RuntimeCommand, RuntimeCommandBus, RuntimeCommandResult,
    RuntimeQuery, RuntimeQueryBus, RuntimeQueryResult,
};

use crate::lifecycle::application::commands::{
    CommandDeps, execute_command, handle_register_internal,
};
use crate::lifecycle::application::ports::RouteRegistrationPort;
use crate::lifecycle::application::ports::{
    CommandDedupPort, EventPublisherPort, InFlightCountResult, ProjectionStorePort,
    RouteRepositoryPort, RuntimeExecutionPort, RuntimeUnitOfWorkPort,
};
use crate::lifecycle::application::queries::{QueryDeps, execute_query};
use crate::lifecycle::application::route_definition::RouteDefinition;
use crate::lifecycle::domain::DomainError;
use camel_component_api::HealthCheckRegistry as HealthCheckRegistryTrait;

impl From<InFlightCountResult> for RuntimeQueryResult {
    fn from(r: InFlightCountResult) -> Self {
        match r {
            InFlightCountResult::InFlightCount { route_id, count } => {
                RuntimeQueryResult::InFlightCount { route_id, count }
            }
            InFlightCountResult::RouteNotFound { route_id } => {
                RuntimeQueryResult::RouteNotFound { route_id }
            }
        }
    }
}

pub struct RuntimeBus {
    repo: Arc<dyn RouteRepositoryPort>,
    projections: Arc<dyn ProjectionStorePort>,
    events: Arc<dyn EventPublisherPort>,
    dedup: Arc<dyn CommandDedupPort>,
    uow: Option<Arc<dyn RuntimeUnitOfWorkPort>>,
    execution: Option<Arc<dyn RuntimeExecutionPort>>,
    health_registry: Option<Arc<dyn HealthCheckRegistryTrait>>,
    metrics: Option<Arc<dyn MetricsCollector>>,
    /// Transaction-manager registry handed to canonical route lowering.
    ///
    /// Bundle boot registers one manager per catalog datasource (sqltrans-exec
    /// step 9). Tests and embedded callers that register nothing keep the
    /// canonical `transacted` block failing closed at load with
    /// `ManagerMissing`.
    transaction_registry: Arc<crate::TransactionManagerRegistry>,
    /// Boot's single datasource catalog, installed by the bundle cascade.
    ///
    /// Canonical lowering resolves a block datasource's URL through this
    /// catalog so the dialect stage can run. Before boot installs it, the
    /// lowering seam keeps the always-absent URL resolver and fails closed
    /// with `DialectUnprovable` naming the datasource.
    datasource_catalog: OnceCell<Arc<dyn camel_api::datasource::DatasourceCatalog>>,
    journal_recovered_once: OnceCell<u64>,
}

impl RuntimeBus {
    pub fn new(
        repo: Arc<dyn RouteRepositoryPort>,
        projections: Arc<dyn ProjectionStorePort>,
        events: Arc<dyn EventPublisherPort>,
        dedup: Arc<dyn CommandDedupPort>,
    ) -> Self {
        Self {
            repo,
            projections,
            events,
            dedup,
            uow: None,
            execution: None,
            health_registry: None,
            metrics: None,
            transaction_registry: Arc::new(crate::TransactionManagerRegistry::new()),
            datasource_catalog: OnceCell::new(),
            journal_recovered_once: OnceCell::new(),
        }
    }

    pub fn with_uow(mut self, uow: Arc<dyn RuntimeUnitOfWorkPort>) -> Self {
        self.uow = Some(uow);
        self
    }

    pub fn with_execution(mut self, execution: Arc<dyn RuntimeExecutionPort>) -> Self {
        self.execution = Some(execution);
        self
    }

    pub fn with_health_registry(
        mut self,
        health_registry: Arc<crate::health_registry::HealthCheckRegistry>,
    ) -> Self {
        self.health_registry = Some(health_registry);
        self
    }

    /// Thread a metrics handle so infrastructure commands (ReloadTlsCerts,
    /// ReloadTemplates) can record counters (rc-d3pj). When None (default),
    /// no counters are recorded.
    pub fn with_metrics(mut self, metrics: Arc<dyn MetricsCollector>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    /// Replace the internally-created transaction registry with the
    /// context's ONE shared registry (sqltrans-exec 1.2): the bus and the
    /// route controller must resolve the SAME managers, so a manager
    /// registered through the context after build() is visible to route
    /// compilation. Replaces, never merges.
    pub fn with_transaction_registry(
        mut self,
        registry: Arc<crate::TransactionManagerRegistry>,
    ) -> Self {
        self.transaction_registry = registry;
        self
    }

    /// Register the [`camel_api::TransactionManager`] for `datasource`.
    ///
    /// Duplicate-rejecting: the existing manager is preserved and
    /// [`crate::RegistryError::AlreadyRegistered`] is returned. Bundle boot
    /// calls this once per catalog datasource; a datasource without a manager
    /// still fails load validation closed with `ManagerMissing`.
    pub fn register_transaction_manager(
        &self,
        datasource: impl Into<String>,
        manager: Arc<dyn camel_api::TransactionManager>,
    ) -> Result<(), crate::RegistryError> {
        self.transaction_registry.register(datasource, manager)
    }

    /// Read-only handle to the transaction-manager registry the canonical
    /// route lowering resolves against.
    pub(crate) fn transaction_registry(&self) -> Arc<crate::TransactionManagerRegistry> {
        Arc::clone(&self.transaction_registry)
    }

    /// Install the boot's datasource catalog for URL resolution.
    ///
    /// The bundle cascade installs its single catalog after creating it, so a
    /// canonical `transacted` block can resolve its datasource URL by load
    /// time. Installing twice is rejected: one boot owns one catalog.
    pub(crate) fn install_datasource_catalog(
        &self,
        catalog: Arc<dyn camel_api::datasource::DatasourceCatalog>,
    ) -> Result<(), CamelError> {
        self.datasource_catalog.set(catalog).map_err(|_| {
            CamelError::Config("datasource catalog already installed on this runtime".into())
        })
    }

    pub fn repo(&self) -> &Arc<dyn RouteRepositoryPort> {
        &self.repo
    }

    /// H8 boot reconciliation: fail any route still in a transient state
    /// (`Starting` / `Stopping`) from a previous run. Called from
    /// `CamelContext::start()` before `auto_startup_route_ids()`.
    pub async fn reconcile_transient_states(&self) -> Result<(), CamelError> {
        self.ensure_journal_recovered().await?;
        let deps = self.deps();
        crate::lifecycle::application::commands::reconcile_transient_states(&deps).await
    }

    pub(crate) async fn register_aggregate_only(&self, route_id: String) -> Result<(), CamelError> {
        self.ensure_journal_recovered().await?;
        let deps = self.deps();
        if deps.repo.load(&route_id).await?.is_some() {
            return Err(CamelError::RouteError(format!(
                "route '{route_id}' already registered"
            )));
        }
        let (aggregate, events) =
            crate::lifecycle::domain::RouteRuntimeAggregate::register(route_id.clone());
        if let Some(uow) = &deps.uow {
            uow.persist_upsert(
                aggregate.clone(),
                None,
                crate::lifecycle::application::commands::project_from_aggregate(&aggregate),
                &events,
            )
            .await?;
        } else {
            deps.repo.save(aggregate.clone()).await?;
            if let Some(primary_error) =
                crate::lifecycle::application::commands::upsert_projection_with_reconciliation(
                    &*deps.projections,
                    crate::lifecycle::application::commands::project_from_aggregate(&aggregate),
                )
                .await?
            {
                deps.events.publish(&events).await?;
                return Err(CamelError::RouteError(format!(
                    "post-effect reconciliation recovered after runtime persistence error: {primary_error}"
                )));
            }
            deps.events.publish(&events).await?;
        }
        Ok(())
    }

    fn deps(&self) -> CommandDeps {
        CommandDeps {
            repo: Arc::clone(&self.repo),
            projections: Arc::clone(&self.projections),
            events: Arc::clone(&self.events),
            uow: self.uow.clone(),
            execution: self.execution.clone(),
            health_registry: self.health_registry.clone(),
            transaction_registry: Arc::clone(&self.transaction_registry),
            datasource_catalog: self.datasource_catalog.get().cloned(),
        }
    }

    fn query_deps(&self) -> QueryDeps {
        QueryDeps {
            projections: Arc::clone(&self.projections),
        }
    }

    async fn ensure_journal_recovered(&self) -> Result<(), CamelError> {
        let Some(uow) = &self.uow else {
            return Ok(());
        };

        self.journal_recovered_once
            .get_or_try_init(|| async {
                uow.recover_from_journal().await?;
                let nonce = uow.recovered_boot_nonce().await?;
                Ok::<u64, CamelError>(nonce)
            })
            .await?;
        Ok(())
    }

    /// Journal-derived boot nonce from the recovered durable dedup store.
    /// Yields `0` before journal recovery ran or when no unit-of-work is
    /// installed (no durable journal support).
    pub(crate) fn boot_nonce(&self) -> u64 {
        self.journal_recovered_once.get().copied().unwrap_or(0)
    }
}

#[async_trait]
impl RuntimeCommandBus for RuntimeBus {
    async fn execute(&self, cmd: RuntimeCommand) -> Result<RuntimeCommandResult, CamelError> {
        // ── TLS cert reload intercept ──────────────────────────────────────
        // Infrastructure command — bypasses journal recovery + dedup.
        // Reloads are idempotent and NOT journaled.
        if let RuntimeCommand::ReloadTlsCerts {
            scheme, host, port, ..
        } = &cmd
        {
            let registry = camel_component_api::tls_source::TlsReloadRegistry::global();
            match registry.find(scheme, host, *port) {
                Some(handler) => {
                    handler.reload().await?;
                    // rc-d3pj: record reload counter once per successful reload.
                    if let Some(metrics) = &self.metrics {
                        // allow-open-label rc-ycts (scheme/host: TLS listener config values)
                        metrics.record_counter(
                            "tls_reloads_total",
                            1.0,
                            &[("scheme", scheme), ("host", host)],
                        );
                    }
                    return Ok(RuntimeCommandResult::TlsCertsReloaded {
                        scheme: scheme.clone(),
                        host: host.clone(),
                        port: *port,
                    });
                }
                None => {
                    return Err(CamelError::Config(format!(
                        "no TLS server found for {scheme}://{host}:{port}"
                    )));
                }
            }
        }
        // ── End TLS reload intercept ────────────────────────────────────────

        // ── Template reload intercept ──────────────────────────────────────
        // Infrastructure command — bypasses journal recovery + dedup (mirrors
        // ReloadTlsCerts above). Reloads are idempotent and NOT journaled;
        // RouteStatus is not mutated and ADR-0018 is not invoked. Dispatches to
        // the registry in camel-component-api (NOT camel-template — that would
        // invert the dependency).
        if let RuntimeCommand::ReloadTemplates { route_id, .. } = &cmd {
            let route_id = route_id.clone();
            camel_component_api::template_reload::TemplateReloadRegistry::global()
                .reload_route(&route_id)
                .await?;
            // rc-d3pj: record reload counter once per successful reload.
            if let Some(metrics) = &self.metrics {
                // allow-open-label rc-xl5k (route label: user-defined route id)
                metrics.record_counter(
                    "template_reloads_total",
                    1.0,
                    &[("route_id", route_id.as_str())],
                );
            }
            return Ok(RuntimeCommandResult::TemplatesReloaded { route_id });
        }
        // ── End template reload intercept ──────────────────────────────────

        self.ensure_journal_recovered().await?;
        let command_id = cmd.command_id().to_string();
        if !self.dedup.first_seen(&command_id).await? {
            return Ok(RuntimeCommandResult::Duplicate { command_id });
        }
        let deps = self.deps();
        match execute_command(&deps, cmd).await {
            Ok(result) => Ok(result),
            Err(err) => {
                let _ = self.dedup.forget_seen(&command_id).await;
                Err(err)
            }
        }
    }
}

#[async_trait]
impl RuntimeQueryBus for RuntimeBus {
    async fn ask(&self, query: RuntimeQuery) -> Result<RuntimeQueryResult, CamelError> {
        self.ensure_journal_recovered().await?;

        match query {
            RuntimeQuery::InFlightCount { route_id } => {
                if let Some(execution) = &self.execution {
                    execution
                        .in_flight_count(&route_id)
                        .await
                        .map(|r| r.into())
                        .map_err(Into::into)
                } else {
                    Ok(RuntimeQueryResult::RouteNotFound { route_id })
                }
            }
            other => {
                let deps = self.query_deps();
                execute_query(&deps, other).await
            }
        }
    }
}

#[async_trait]
impl RouteRegistrationPort for RuntimeBus {
    async fn register_route(&self, def: RouteDefinition) -> Result<(), CamelError> {
        self.ensure_journal_recovered()
            .await
            .map_err(|e| DomainError::InvalidState(e.to_string()))?;
        let deps = self.deps();
        match handle_register_internal(&deps, def).await {
            Ok(_) => Ok(()),
            Err(CamelError::Transaction(err)) => Err(CamelError::Transaction(err)),
            Err(CamelError::HostCapability(err)) => Err(CamelError::HostCapability(err)),
            Err(CamelError::TraceAttribute(err)) => Err(CamelError::TraceAttribute(err)),
            Err(CamelError::RouteError(msg)) => {
                Err(CamelError::RouteError(format!("invalid state: {msg}")))
            }
            Err(other) => Err(CamelError::RouteError(format!("invalid state: {other}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::lifecycle::domain::DomainError;

    use super::*;
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;

    use crate::lifecycle::application::ports::RouteRegistrationPort as InternalRuntimeCommandBus;
    use crate::lifecycle::application::ports::RouteStatusProjection;
    use crate::lifecycle::application::route_definition::RouteDefinition;
    use crate::lifecycle::domain::{RouteRuntimeAggregate, RuntimeEvent};

    #[derive(Clone, Default)]
    struct InMemoryTestRepo {
        routes: Arc<Mutex<HashMap<String, RouteRuntimeAggregate>>>,
    }

    #[async_trait]
    impl RouteRepositoryPort for InMemoryTestRepo {
        async fn load(&self, route_id: &str) -> Result<Option<RouteRuntimeAggregate>, DomainError> {
            Ok(self
                .routes
                .lock()
                .expect("lock test routes")
                .get(route_id)
                .cloned())
        }

        async fn save(&self, aggregate: RouteRuntimeAggregate) -> Result<(), DomainError> {
            self.routes
                .lock()
                .expect("lock test routes")
                .insert(aggregate.route_id().to_string(), aggregate);
            Ok(())
        }

        async fn save_if_version(
            &self,
            aggregate: RouteRuntimeAggregate,
            expected_version: u64,
        ) -> Result<(), DomainError> {
            let route_id = aggregate.route_id().to_string();
            let mut routes = self.routes.lock().expect("lock test routes");
            let current = routes.get(&route_id).ok_or_else(|| {
                DomainError::InvalidState(format!(
                    "optimistic lock conflict for route '{route_id}': route not found"
                ))
            })?;

            if current.version() != expected_version {
                return Err(DomainError::InvalidState(format!(
                    "optimistic lock conflict for route '{route_id}': expected version {expected_version}, actual {}",
                    current.version()
                )));
            }

            routes.insert(route_id, aggregate);
            Ok(())
        }

        async fn delete(&self, route_id: &str) -> Result<(), DomainError> {
            self.routes
                .lock()
                .expect("lock test routes")
                .remove(route_id);
            Ok(())
        }
    }

    #[derive(Clone, Default)]
    struct InMemoryTestProjectionStore {
        statuses: Arc<Mutex<HashMap<String, RouteStatusProjection>>>,
    }

    #[async_trait]
    impl ProjectionStorePort for InMemoryTestProjectionStore {
        async fn upsert_status(&self, status: RouteStatusProjection) -> Result<(), DomainError> {
            self.statuses
                .lock()
                .expect("lock test statuses")
                .insert(status.route_id.clone(), status);
            Ok(())
        }

        async fn get_status(
            &self,
            route_id: &str,
        ) -> Result<Option<RouteStatusProjection>, DomainError> {
            Ok(self
                .statuses
                .lock()
                .expect("lock test statuses")
                .get(route_id)
                .cloned())
        }

        async fn list_statuses(&self) -> Result<Vec<RouteStatusProjection>, DomainError> {
            Ok(self
                .statuses
                .lock()
                .expect("lock test statuses")
                .values()
                .cloned()
                .collect())
        }

        async fn remove_status(&self, route_id: &str) -> Result<(), DomainError> {
            self.statuses
                .lock()
                .expect("lock test statuses")
                .remove(route_id);
            Ok(())
        }
    }

    #[derive(Clone, Default)]
    struct InMemoryTestEventPublisher;

    #[async_trait]
    impl EventPublisherPort for InMemoryTestEventPublisher {
        async fn publish(&self, _events: &[RuntimeEvent]) -> Result<(), DomainError> {
            Ok(())
        }
    }

    #[derive(Clone, Default)]
    struct InMemoryTestDedup {
        seen: Arc<Mutex<HashSet<String>>>,
    }

    #[derive(Clone, Default)]
    struct InspectableDedup {
        seen: Arc<Mutex<HashSet<String>>>,
        forget_calls: Arc<Mutex<u32>>,
    }

    #[async_trait]
    impl CommandDedupPort for InMemoryTestDedup {
        async fn first_seen(&self, command_id: &str) -> Result<bool, DomainError> {
            let mut seen = self.seen.lock().expect("lock dedup set");
            Ok(seen.insert(command_id.to_string()))
        }

        async fn forget_seen(&self, command_id: &str) -> Result<(), DomainError> {
            self.seen.lock().expect("lock dedup set").remove(command_id);
            Ok(())
        }
    }

    #[async_trait]
    impl CommandDedupPort for InspectableDedup {
        async fn first_seen(&self, command_id: &str) -> Result<bool, DomainError> {
            let mut seen = self.seen.lock().expect("lock dedup set");
            Ok(seen.insert(command_id.to_string()))
        }

        async fn forget_seen(&self, command_id: &str) -> Result<(), DomainError> {
            self.seen.lock().expect("lock dedup set").remove(command_id);
            let mut calls = self.forget_calls.lock().expect("forget calls");
            *calls += 1;
            Ok(())
        }
    }

    fn build_test_runtime_bus() -> RuntimeBus {
        let repo: Arc<dyn RouteRepositoryPort> = Arc::new(InMemoryTestRepo::default());
        let projections: Arc<dyn ProjectionStorePort> =
            Arc::new(InMemoryTestProjectionStore::default());
        let events: Arc<dyn EventPublisherPort> = Arc::new(InMemoryTestEventPublisher);
        let dedup: Arc<dyn CommandDedupPort> = Arc::new(InMemoryTestDedup::default());
        RuntimeBus::new(repo, projections, events, dedup)
    }

    #[derive(Default)]
    struct CountingUow {
        recover_calls: Arc<Mutex<u32>>,
    }

    #[derive(Default)]
    struct FailingRecoverUow;

    #[async_trait]
    impl RuntimeUnitOfWorkPort for CountingUow {
        async fn persist_upsert(
            &self,
            _aggregate: RouteRuntimeAggregate,
            _expected_version: Option<u64>,
            _projection: RouteStatusProjection,
            _events: &[RuntimeEvent],
        ) -> Result<(), DomainError> {
            Ok(())
        }

        async fn persist_delete(
            &self,
            _route_id: &str,
            _events: &[RuntimeEvent],
        ) -> Result<(), DomainError> {
            Ok(())
        }

        async fn recover_from_journal(&self) -> Result<(), DomainError> {
            let mut calls = self.recover_calls.lock().expect("recover_calls");
            *calls += 1;
            Ok(())
        }
    }

    #[async_trait]
    impl RuntimeUnitOfWorkPort for FailingRecoverUow {
        async fn persist_upsert(
            &self,
            _aggregate: RouteRuntimeAggregate,
            _expected_version: Option<u64>,
            _projection: RouteStatusProjection,
            _events: &[RuntimeEvent],
        ) -> Result<(), DomainError> {
            Ok(())
        }

        async fn persist_delete(
            &self,
            _route_id: &str,
            _events: &[RuntimeEvent],
        ) -> Result<(), DomainError> {
            Ok(())
        }

        async fn recover_from_journal(&self) -> Result<(), DomainError> {
            Err(DomainError::InvalidState("recover failed".into()))
        }
    }

    #[derive(Default)]
    struct InFlightExecutionPort;

    #[async_trait]
    impl RuntimeExecutionPort for InFlightExecutionPort {
        async fn register_route(&self, _definition: RouteDefinition) -> Result<(), DomainError> {
            Ok(())
        }
        async fn start_route(&self, _route_id: &str) -> Result<(), DomainError> {
            Ok(())
        }
        async fn stop_route(
            &self,
            _route_id: &str,
            _stop_budget: Option<std::time::Duration>,
        ) -> Result<(), DomainError> {
            Ok(())
        }
        async fn suspend_route(&self, _route_id: &str) -> Result<(), DomainError> {
            Ok(())
        }
        async fn resume_route(&self, _route_id: &str) -> Result<(), DomainError> {
            Ok(())
        }
        async fn reload_route(&self, _route_id: &str) -> Result<(), DomainError> {
            Ok(())
        }
        async fn remove_route(&self, _route_id: &str) -> Result<(), DomainError> {
            Ok(())
        }
        async fn in_flight_count(
            &self,
            route_id: &str,
        ) -> Result<InFlightCountResult, DomainError> {
            if route_id == "known" {
                Ok(InFlightCountResult::InFlightCount {
                    route_id: route_id.to_string(),
                    count: 3,
                })
            } else {
                Ok(InFlightCountResult::RouteNotFound {
                    route_id: route_id.to_string(),
                })
            }
        }
    }

    #[tokio::test]
    async fn runtime_bus_implements_internal_command_bus() {
        let bus = build_test_runtime_bus();
        let def = RouteDefinition::new("timer:test", vec![]).with_route_id("internal-route");
        let result = InternalRuntimeCommandBus::register_route(&bus, def).await;
        assert!(
            result.is_ok(),
            "internal bus registration failed: {:?}",
            result
        );

        let status = bus
            .ask(RuntimeQuery::GetRouteStatus {
                route_id: "internal-route".to_string(),
            })
            .await
            .unwrap();
        match status {
            RuntimeQueryResult::RouteStatus { status, .. } => {
                assert_eq!(status, "Registered");
            }
            _ => panic!("unexpected query result"),
        }
    }

    #[tokio::test]
    async fn execute_returns_duplicate_for_replayed_command_id() {
        use camel_api::runtime::{CanonicalRouteSpec, CanonicalStepSpec, RuntimeCommand};

        let bus = build_test_runtime_bus();

        let mut spec = CanonicalRouteSpec::new("dup-route", "timer:tick");
        spec.steps = vec![CanonicalStepSpec::Stop];

        let cmd = RuntimeCommand::RegisterRoute {
            spec: spec.clone(),
            command_id: "dup-cmd".into(),
            causation_id: None,
        };
        let first = bus.execute(cmd).await.unwrap();
        assert!(matches!(
            first,
            RuntimeCommandResult::RouteRegistered { route_id } if route_id == "dup-route"
        ));

        let second = bus
            .execute(RuntimeCommand::RegisterRoute {
                spec,
                command_id: "dup-cmd".into(),
                causation_id: None,
            })
            .await
            .unwrap();
        assert!(matches!(
            second,
            RuntimeCommandResult::Duplicate { command_id } if command_id == "dup-cmd"
        ));
    }

    #[tokio::test]
    async fn ask_in_flight_count_without_execution_returns_route_not_found() {
        let bus = build_test_runtime_bus();
        let res = bus
            .ask(RuntimeQuery::InFlightCount {
                route_id: "missing".into(),
            })
            .await
            .unwrap();
        assert!(matches!(
            res,
            RuntimeQueryResult::RouteNotFound { route_id } if route_id == "missing"
        ));
    }

    #[tokio::test]
    async fn ask_in_flight_count_with_execution_delegates_to_adapter() {
        let repo: Arc<dyn RouteRepositoryPort> = Arc::new(InMemoryTestRepo::default());
        let projections: Arc<dyn ProjectionStorePort> =
            Arc::new(InMemoryTestProjectionStore::default());
        let events: Arc<dyn EventPublisherPort> = Arc::new(InMemoryTestEventPublisher);
        let dedup: Arc<dyn CommandDedupPort> = Arc::new(InMemoryTestDedup::default());
        let execution: Arc<dyn RuntimeExecutionPort> = Arc::new(InFlightExecutionPort);
        let bus = RuntimeBus::new(repo, projections, events, dedup).with_execution(execution);

        let known = bus
            .ask(RuntimeQuery::InFlightCount {
                route_id: "known".into(),
            })
            .await
            .unwrap();
        assert!(matches!(
            known,
            RuntimeQueryResult::InFlightCount { route_id, count }
            if route_id == "known" && count == 3
        ));
    }

    #[tokio::test]
    async fn journal_recovery_runs_once_even_with_multiple_commands() {
        use camel_api::runtime::{CanonicalRouteSpec, CanonicalStepSpec, RuntimeCommand};

        let repo: Arc<dyn RouteRepositoryPort> = Arc::new(InMemoryTestRepo::default());
        let projections: Arc<dyn ProjectionStorePort> =
            Arc::new(InMemoryTestProjectionStore::default());
        let events: Arc<dyn EventPublisherPort> = Arc::new(InMemoryTestEventPublisher);
        let dedup: Arc<dyn CommandDedupPort> = Arc::new(InMemoryTestDedup::default());
        let uow = Arc::new(CountingUow::default());
        let bus = RuntimeBus::new(repo, projections, events, dedup).with_uow(uow.clone());

        let mut spec_a = CanonicalRouteSpec::new("a", "timer:a");
        spec_a.steps = vec![CanonicalStepSpec::Stop];
        let mut spec_b = CanonicalRouteSpec::new("b", "timer:b");
        spec_b.steps = vec![CanonicalStepSpec::Stop];

        bus.execute(RuntimeCommand::RegisterRoute {
            spec: spec_a,
            command_id: "c-a".into(),
            causation_id: None,
        })
        .await
        .unwrap();

        bus.execute(RuntimeCommand::RegisterRoute {
            spec: spec_b,
            command_id: "c-b".into(),
            causation_id: None,
        })
        .await
        .unwrap();

        let calls = *uow.recover_calls.lock().expect("recover calls");
        assert_eq!(calls, 1, "journal recovery should run once");
    }

    #[tokio::test]
    async fn execute_on_command_error_forgets_dedup_marker() {
        use camel_api::runtime::{CanonicalRouteSpec, RuntimeCommand};

        let repo: Arc<dyn RouteRepositoryPort> = Arc::new(InMemoryTestRepo::default());
        let projections: Arc<dyn ProjectionStorePort> =
            Arc::new(InMemoryTestProjectionStore::default());
        let events: Arc<dyn EventPublisherPort> = Arc::new(InMemoryTestEventPublisher);
        let dedup = Arc::new(InspectableDedup::default());
        let dedup_port: Arc<dyn CommandDedupPort> = dedup.clone();

        let bus = RuntimeBus::new(repo, projections, events, dedup_port);

        // Invalid canonical contract: empty route_id -> execute_command should fail.
        let cmd = RuntimeCommand::RegisterRoute {
            spec: CanonicalRouteSpec::new("", "timer:tick"),
            command_id: "err-cmd".into(),
            causation_id: None,
        };

        let err = bus.execute(cmd).await.expect_err("must fail");
        assert!(err.to_string().contains("route_id cannot be empty"));

        assert_eq!(*dedup.forget_calls.lock().expect("forget calls"), 1);
        assert!(!dedup.seen.lock().expect("seen").contains("err-cmd"));
    }

    #[tokio::test]
    async fn execute_propagates_recover_error_from_uow() {
        use camel_api::runtime::{CanonicalRouteSpec, CanonicalStepSpec, RuntimeCommand};

        let repo: Arc<dyn RouteRepositoryPort> = Arc::new(InMemoryTestRepo::default());
        let projections: Arc<dyn ProjectionStorePort> =
            Arc::new(InMemoryTestProjectionStore::default());
        let events: Arc<dyn EventPublisherPort> = Arc::new(InMemoryTestEventPublisher);
        let dedup: Arc<dyn CommandDedupPort> = Arc::new(InMemoryTestDedup::default());
        let uow: Arc<dyn RuntimeUnitOfWorkPort> = Arc::new(FailingRecoverUow);

        let bus = RuntimeBus::new(repo, projections, events, dedup).with_uow(uow);

        let mut spec = CanonicalRouteSpec::new("x", "timer:x");
        spec.steps = vec![CanonicalStepSpec::Stop];
        let err = bus
            .execute(RuntimeCommand::RegisterRoute {
                spec,
                command_id: "recover-err".into(),
                causation_id: None,
            })
            .await
            .expect_err("recover should fail");

        assert!(err.to_string().contains("recover failed"));
    }

    #[tokio::test]
    async fn ask_in_flight_count_with_execution_handles_unknown_route() {
        let repo: Arc<dyn RouteRepositoryPort> = Arc::new(InMemoryTestRepo::default());
        let projections: Arc<dyn ProjectionStorePort> =
            Arc::new(InMemoryTestProjectionStore::default());
        let events: Arc<dyn EventPublisherPort> = Arc::new(InMemoryTestEventPublisher);
        let dedup: Arc<dyn CommandDedupPort> = Arc::new(InMemoryTestDedup::default());
        let execution: Arc<dyn RuntimeExecutionPort> = Arc::new(InFlightExecutionPort);
        let bus = RuntimeBus::new(repo, projections, events, dedup).with_execution(execution);

        let unknown = bus
            .ask(RuntimeQuery::InFlightCount {
                route_id: "unknown".into(),
            })
            .await
            .unwrap();
        assert!(matches!(
            unknown,
            RuntimeQueryResult::RouteNotFound { route_id } if route_id == "unknown"
        ));
    }

    #[tokio::test]
    async fn watcher_duplicate_failroute_is_noop() {
        // rc-slvd: bus-level dedup pin — the failure watcher retries with
        // the SAME command_id; the second execute must return the dedup
        // outcome and cause exactly ONE lifecycle transition to Failed.
        // REAL bus (a fake would make dedup vacuously green).
        use crate::lifecycle::domain::RouteRuntimeState;
        use camel_api::RuntimeCommand;

        let bus = build_test_runtime_bus();
        let def = RouteDefinition::new("timer:test", vec![]).with_route_id("dup-fail-route");
        InternalRuntimeCommandBus::register_route(&bus, def)
            .await
            .expect("register route");

        let cmd = RuntimeCommand::FailRoute {
            route_id: "dup-fail-route".into(),
            error: "watcher".into(),
            command_id: "fail-once".into(),
            causation_id: None,
        };
        let first = bus.execute(cmd.clone()).await.unwrap();
        assert!(
            matches!(
                &first,
                RuntimeCommandResult::RouteStateChanged { status, .. } if status == "Failed"
            ),
            "first FailRoute must transition to Failed, got {first:?}"
        );

        let second = bus.execute(cmd).await.unwrap();
        assert!(
            matches!(
                &second,
                RuntimeCommandResult::Duplicate { command_id } if command_id == "fail-once"
            ),
            "duplicate command_id must return the dedup no-op, got {second:?}"
        );

        // Exactly ONE transition: aggregate Failed at version 1 (0 was the
        // register), and the status query agrees.
        let aggregate = bus
            .repo()
            .load("dup-fail-route")
            .await
            .unwrap()
            .expect("route exists");
        assert!(matches!(aggregate.state(), RouteRuntimeState::Failed(_)));
        assert_eq!(
            aggregate.version(),
            1,
            "the duplicate must not apply a second transition"
        );

        let status = bus
            .ask(RuntimeQuery::GetRouteStatus {
                route_id: "dup-fail-route".into(),
            })
            .await
            .unwrap();
        match status {
            RuntimeQueryResult::RouteStatus { status, .. } => assert_eq!(status, "Failed"),
            other => panic!("unexpected query result: {other:?}"),
        }
    }

    #[test]
    fn runtime_bus_registers_and_resolves_manager() {
        use crate::resolve_transaction_manager;
        use crate::test_support::FakeTransactionManager;

        let bus = build_test_runtime_bus();
        let manager: Arc<dyn camel_api::TransactionManager> =
            Arc::new(FakeTransactionManager::new("pg"));

        bus.register_transaction_manager("pg", Arc::clone(&manager))
            .expect("a fresh bus must accept the first registration");

        let registry = bus.transaction_registry();
        let resolved =
            resolve_transaction_manager(&registry, "pg").expect("registered manager must resolve");
        assert!(
            Arc::ptr_eq(&manager, &resolved),
            "resolution must hand back the SAME Arc that was registered"
        );

        // Duplicate registration is rejected and preserves the original.
        let duplicate: Arc<dyn camel_api::TransactionManager> =
            Arc::new(FakeTransactionManager::new("pg"));
        let err = bus
            .register_transaction_manager("pg", duplicate)
            .expect_err("duplicate registration must be rejected");
        assert!(
            matches!(&err, crate::RegistryError::AlreadyRegistered(name) if name == "pg"),
            "expected AlreadyRegistered('pg'), got {err:?}"
        );
        let still = resolve_transaction_manager(&registry, "pg").expect("original must survive");
        assert!(
            Arc::ptr_eq(&manager, &still),
            "a rejected duplicate must not replace the registered manager"
        );
    }

    #[test]
    fn unregistered_datasource_still_fails_closed() {
        use crate::resolve_transaction_manager;

        let bus = build_test_runtime_bus();
        let registry = bus.transaction_registry();
        assert!(
            registry.is_empty(),
            "a fresh bus must start with no transaction managers"
        );

        let err = resolve_transaction_manager(&registry, "audit")
            .err()
            .expect("an empty registry must not resolve a manager");
        assert!(
            matches!(
                &err,
                camel_api::TransactionError::ManagerMissing { datasource } if datasource == "audit"
            ),
            "expected ManagerMissing('audit'), got {err:?}"
        );
    }
}
