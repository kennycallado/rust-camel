use crate::lifecycle::domain::DomainError;
use crate::lifecycle::domain::RouteRuntimeState;

use super::*;
use crate::health_registry::HealthCheckRegistry;
use crate::lifecycle::application::ports::InFlightCountResult;
use camel_api::{AsyncHealthCheck, CheckResult, HealthStatus};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::lifecycle::domain::RuntimeEvent;
use async_trait::async_trait;

#[derive(Clone, Default)]
struct InMemoryTestRepo {
    routes: Arc<Mutex<HashMap<String, RouteRuntimeAggregate>>>,
    recovered: Arc<Mutex<std::collections::HashSet<String>>>,
}

impl InMemoryTestRepo {
    /// Seed an aggregate as if it had been reconstructed by journal replay at
    /// boot: present in the store and flagged recovered (adoptable once).
    fn seed_recovered(&self, aggregate: RouteRuntimeAggregate) {
        let route_id = aggregate.route_id().to_string();
        self.routes
            .lock()
            .expect("lock test routes")
            .insert(route_id.clone(), aggregate);
        self.recovered
            .lock()
            .expect("lock recovered")
            .insert(route_id);
    }
}

struct AlwaysHealthyCheck {
    check_name: String,
}

#[async_trait]
impl AsyncHealthCheck for AlwaysHealthyCheck {
    fn name(&self) -> &str {
        &self.check_name
    }

    async fn check(&self) -> CheckResult {
        CheckResult::healthy(&self.check_name)
    }
}

fn healthy_check(name: &str) -> Arc<dyn AsyncHealthCheck> {
    Arc::new(AlwaysHealthyCheck {
        check_name: name.to_string(),
    })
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

    async fn take_recovered(&self, route_id: &str) -> Result<bool, DomainError> {
        Ok(self
            .recovered
            .lock()
            .expect("lock recovered")
            .remove(route_id))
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
struct InMemoryTestEventPublisher {
    events: Arc<Mutex<Vec<RuntimeEvent>>>,
}

#[async_trait]
impl EventPublisherPort for InMemoryTestEventPublisher {
    async fn publish(&self, events: &[RuntimeEvent]) -> Result<(), DomainError> {
        self.events
            .lock()
            .expect("lock test events")
            .extend(events.iter().cloned());
        Ok(())
    }
}

#[derive(Clone, Default)]
struct TrackingExecutionPort {
    registered: Arc<Mutex<Vec<String>>>,
    removed: Arc<Mutex<Vec<String>>>,
}

#[derive(Clone, Default)]
struct ConfigurableExecutionPort {
    fail_register: Arc<Mutex<bool>>,
    register_error: Arc<Mutex<Option<DomainError>>>,
    fail_start: Arc<Mutex<bool>>,
    fail_suspend_once: Arc<Mutex<bool>>,
    fail_suspend_retry: Arc<Mutex<bool>>,
    fail_resume: Arc<Mutex<bool>>,
    fail_remove_must_stopped: Arc<Mutex<bool>>,
    fail_remove_retry: Arc<Mutex<bool>>,
    stop_called: Arc<Mutex<u32>>,
}

impl ConfigurableExecutionPort {
    fn with_register_failure() -> Self {
        Self {
            fail_register: Arc::new(Mutex::new(true)),
            ..Self::default()
        }
    }

    /// rc-uqwy2: fail `register_route` with the exact payload that
    /// `RuntimeExecutionAdapter::to_domain` produces for a real
    /// `CamelError::ComponentNotFound("mock")` (Display: "Component not found:
    /// mock", camel-api error.rs) so the surfaced `RouteError` text matches
    /// production byte-for-byte.
    fn with_register_component_not_found() -> Self {
        Self {
            register_error: Arc::new(Mutex::new(Some(DomainError::InvalidState(
                "Component not found: mock".into(),
            )))),
            ..Self::default()
        }
    }

    fn with_suspend_failure_once() -> Self {
        Self {
            fail_suspend_once: Arc::new(Mutex::new(true)),
            ..Self::default()
        }
    }

    fn with_suspend_failure_once_and_retry() -> Self {
        Self {
            fail_suspend_once: Arc::new(Mutex::new(true)),
            fail_suspend_retry: Arc::new(Mutex::new(true)),
            ..Self::default()
        }
    }

    fn with_start_and_resume_failure() -> Self {
        Self {
            fail_start: Arc::new(Mutex::new(true)),
            fail_resume: Arc::new(Mutex::new(true)),
            ..Self::default()
        }
    }

    fn with_remove_requires_stop() -> Self {
        Self {
            fail_remove_must_stopped: Arc::new(Mutex::new(true)),
            ..Self::default()
        }
    }

    fn with_remove_requires_stop_and_retry_failure() -> Self {
        Self {
            fail_remove_must_stopped: Arc::new(Mutex::new(true)),
            fail_remove_retry: Arc::new(Mutex::new(true)),
            ..Self::default()
        }
    }
}

impl TrackingExecutionPort {
    fn new() -> Self {
        Self::default()
    }

    fn remove_called(&self, route_id: &str) -> bool {
        self.removed
            .lock()
            .expect("lock removed routes")
            .iter()
            .any(|id| id == route_id)
    }
}

#[async_trait]
impl RuntimeExecutionPort for TrackingExecutionPort {
    async fn register_route(&self, definition: RouteDefinition) -> Result<(), DomainError> {
        self.registered
            .lock()
            .expect("lock registered routes")
            .push(definition.route_id().to_string());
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

    async fn remove_route(&self, route_id: &str) -> Result<(), DomainError> {
        self.removed
            .lock()
            .expect("lock removed routes")
            .push(route_id.to_string());
        Ok(())
    }

    async fn in_flight_count(&self, route_id: &str) -> Result<InFlightCountResult, DomainError> {
        Ok(InFlightCountResult::RouteNotFound {
            route_id: route_id.to_string(),
        })
    }
}

#[async_trait]
impl RuntimeExecutionPort for ConfigurableExecutionPort {
    async fn register_route(&self, _definition: RouteDefinition) -> Result<(), DomainError> {
        if let Some(err) = self.register_error.lock().expect("register_error").clone() {
            return Err(err);
        }
        if *self.fail_register.lock().expect("fail_register") {
            return Err(DomainError::InvalidState("register failed".into()));
        }
        Ok(())
    }

    async fn start_route(&self, _route_id: &str) -> Result<(), DomainError> {
        if *self.fail_start.lock().expect("fail_start") {
            return Err(DomainError::InvalidState("start failed".into()));
        }
        Ok(())
    }

    async fn stop_route(
        &self,
        _route_id: &str,
        _stop_budget: Option<std::time::Duration>,
    ) -> Result<(), DomainError> {
        let mut calls = self.stop_called.lock().expect("stop_called");
        *calls += 1;
        Ok(())
    }

    async fn suspend_route(&self, _route_id: &str) -> Result<(), DomainError> {
        let mut fail_once = self.fail_suspend_once.lock().expect("fail_suspend_once");
        if *fail_once {
            *fail_once = false;
            return Err(DomainError::InvalidState("suspend failed".into()));
        }
        if *self.fail_suspend_retry.lock().expect("fail_suspend_retry") {
            return Err(DomainError::InvalidState("suspend retry failed".into()));
        }
        Ok(())
    }

    async fn resume_route(&self, _route_id: &str) -> Result<(), DomainError> {
        if *self.fail_resume.lock().expect("fail_resume") {
            return Err(DomainError::InvalidState("resume failed".into()));
        }
        Ok(())
    }

    async fn reload_route(&self, _route_id: &str) -> Result<(), DomainError> {
        Ok(())
    }

    async fn remove_route(&self, _route_id: &str) -> Result<(), DomainError> {
        let mut first = self
            .fail_remove_must_stopped
            .lock()
            .expect("fail_remove_must_stopped");
        if *first {
            *first = false;
            return Err(DomainError::InvalidState("must be stopped first".into()));
        }
        if *self.fail_remove_retry.lock().expect("fail_remove_retry") {
            return Err(DomainError::InvalidState("remove retry failed".into()));
        }
        Ok(())
    }

    async fn in_flight_count(&self, route_id: &str) -> Result<InFlightCountResult, DomainError> {
        Ok(InFlightCountResult::RouteNotFound {
            route_id: route_id.to_string(),
        })
    }
}

#[derive(Clone, Default)]
struct FailingSaveRepository {
    inner: InMemoryTestRepo,
}

#[async_trait]
impl RouteRepositoryPort for FailingSaveRepository {
    async fn load(&self, route_id: &str) -> Result<Option<RouteRuntimeAggregate>, DomainError> {
        self.inner.load(route_id).await
    }

    async fn save(&self, _aggregate: RouteRuntimeAggregate) -> Result<(), DomainError> {
        Err(DomainError::InvalidState(
            "simulated repository save failure".to_string(),
        ))
    }

    async fn save_if_version(
        &self,
        aggregate: RouteRuntimeAggregate,
        expected_version: u64,
    ) -> Result<(), DomainError> {
        self.inner
            .save_if_version(aggregate, expected_version)
            .await
    }

    async fn delete(&self, route_id: &str) -> Result<(), DomainError> {
        self.inner.delete(route_id).await
    }
}

fn build_test_deps_no_execution() -> CommandDeps {
    let repo: Arc<dyn RouteRepositoryPort> = Arc::new(InMemoryTestRepo::default());
    let projections: Arc<dyn ProjectionStorePort> =
        Arc::new(InMemoryTestProjectionStore::default());
    let events: Arc<dyn EventPublisherPort> = Arc::new(InMemoryTestEventPublisher::default());
    CommandDeps {
        repo,
        projections,
        events,
        uow: None,
        execution: None,
        health_registry: None,
        transaction_registry: empty_transaction_registry(),
        datasource_catalog: None,
    }
}

/// Empty transaction-manager registry: production is dark in slice 1, so every
/// canonical `transacted` block must fail closed. Slice 2 supplies a populated
/// registry through the same `CommandDeps` field.
fn empty_transaction_registry() -> Arc<crate::TransactionManagerRegistry> {
    Arc::new(crate::TransactionManagerRegistry::new())
}

/// Direct step-conversion helper for the variant coverage tests.
///
/// The step fixtures never contain a `transacted` block; the dark registry
/// path for blocks is exercised end to end through `handle_register` by
/// `canonical_runtime_registration_rejects_block`.
fn convert_step(step: camel_api::runtime::CanonicalStepSpec) -> Result<BuilderStep, CamelError> {
    canonical_step_to_builder_step_at(step, &crate::TransactionManagerRegistry::new(), None, 0)
}

fn build_test_deps_with_execution(execution: Arc<dyn RuntimeExecutionPort>) -> CommandDeps {
    CommandDeps {
        repo: Arc::new(InMemoryTestRepo::default()),
        projections: Arc::new(InMemoryTestProjectionStore::default()),
        events: Arc::new(InMemoryTestEventPublisher::default()),
        uow: None,
        execution: Some(execution),
        health_registry: None,
        transaction_registry: empty_transaction_registry(),
        datasource_catalog: None,
    }
}

fn build_test_deps_with_failing_repo(execution: Arc<TrackingExecutionPort>) -> CommandDeps {
    let repo: Arc<dyn RouteRepositoryPort> = Arc::new(FailingSaveRepository::default());
    let projections: Arc<dyn ProjectionStorePort> =
        Arc::new(InMemoryTestProjectionStore::default());
    let events: Arc<dyn EventPublisherPort> = Arc::new(InMemoryTestEventPublisher::default());
    let execution: Arc<dyn RuntimeExecutionPort> = execution;
    CommandDeps {
        repo,
        projections,
        events,
        uow: None,
        execution: Some(execution),
        health_registry: None,
        transaction_registry: empty_transaction_registry(),
        datasource_catalog: None,
    }
}

#[tokio::test]
async fn fail_route_forces_unhealthy_health_entry() {
    let deps = build_test_deps_no_execution();
    let health_registry = Arc::new(HealthCheckRegistry::new(Duration::from_secs(5)));
    health_registry.register_for_route("route-f", healthy_check("consumer"));

    let deps = CommandDeps {
        health_registry: Some(health_registry.clone()),
        ..deps
    };

    let def = RouteDefinition::new("timer:test", vec![]).with_route_id("route-f");
    handle_register_internal(&deps, def).await.unwrap();

    handle_lifecycle(
        &deps,
        "route-f".to_string(),
        RouteLifecycleCommand::Fail("boom".to_string()),
        None,
    )
    .await
    .unwrap();

    let report = health_registry.check_all().await;
    assert_eq!(report.status, HealthStatus::Unhealthy);
    assert_eq!(report.services.len(), 1);
    assert_eq!(report.services[0].name, "route:route-f");
    assert_eq!(
        report.services[0].message.as_deref(),
        Some("route failed: boom")
    );

    health_registry.register_for_route("route-f", healthy_check("consumer"));
    // R4-L12: recovery gate requires both a new probe generation AND a
    // post-force Started marker.
    health_registry.mark_route_started("route-f");
    let report = health_registry.check_all().await;
    assert_eq!(report.status, HealthStatus::Healthy);
    assert_eq!(report.services[0].name, "consumer");
}

#[tokio::test]
async fn handle_register_internal_persists_registered_state() {
    let deps = build_test_deps_no_execution();
    let def = RouteDefinition::new("timer:test", vec![]).with_route_id("route-a");
    let result = handle_register_internal(&deps, def).await;
    assert!(result.is_ok());

    let aggregate = deps.repo.load("route-a").await.unwrap().unwrap();
    assert_eq!(aggregate.state(), &RouteRuntimeState::Registered);
}

#[tokio::test]
async fn handle_register_internal_compensates_on_persist_failure() {
    let execution = Arc::new(TrackingExecutionPort::new());
    let deps = build_test_deps_with_failing_repo(execution.clone());
    let def = RouteDefinition::new("timer:test", vec![]).with_route_id("route-b");
    let result = handle_register_internal(&deps, def).await;
    assert!(result.is_err());
    assert!(execution.remove_called("route-b"));
}

#[tokio::test]
async fn duplicate_route_id_is_rejected() {
    let deps = build_test_deps_no_execution();
    let def1 = RouteDefinition::new("timer:test", vec![]).with_route_id("route-c");
    let def2 = RouteDefinition::new("timer:other", vec![]).with_route_id("route-c");
    handle_register_internal(&deps, def1).await.unwrap();

    let result = handle_register_internal(&deps, def2).await;
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("already exists"));
}

#[tokio::test]
async fn recovered_route_is_adopted_on_declarative_reregister() {
    // Simulate a durable-journal restart: the aggregate for "route-r" survived
    // the previous run in a non-transient state (Started) and was reconstructed
    // by journal replay at boot (flagged recovered).
    let repo = Arc::new(InMemoryTestRepo::default());
    repo.seed_recovered(RouteRuntimeAggregate::from_snapshot(
        "route-r",
        RouteRuntimeState::Started,
        3,
    ));
    let deps = CommandDeps {
        repo: repo.clone(),
        projections: Arc::new(InMemoryTestProjectionStore::default()),
        events: Arc::new(InMemoryTestEventPublisher::default()),
        uow: None,
        execution: None,
        health_registry: None,
        transaction_registry: empty_transaction_registry(),
        datasource_catalog: None,
    };

    // Declarative boot re-registers the same route_id from the same config.
    let def = RouteDefinition::new("timer:test", vec![]).with_route_id("route-r");
    let result = handle_register_internal(&deps, def).await;
    assert!(
        result.is_ok(),
        "declarative re-registration must adopt a journal-recovered route, got {result:?}"
    );

    // Adopted → reset to a clean Registered baseline so auto_startup drives it
    // up exactly as on first boot (rather than a stale Started that would make
    // StartRoute a silent no-op with no live consumer).
    let aggregate = deps.repo.load("route-r").await.unwrap().unwrap();
    assert_eq!(aggregate.state(), &RouteRuntimeState::Registered);

    // The recovery marker is consumed: a second registration of the same id in
    // this session is a genuine hot duplicate and is still rejected.
    let def2 = RouteDefinition::new("timer:test", vec![]).with_route_id("route-r");
    let dup = handle_register_internal(&deps, def2).await;
    assert!(dup.is_err());
    assert!(dup.unwrap_err().to_string().contains("already exists"));
}

#[test]
fn canonical_step_conversion_covers_common_variants() {
    use camel_api::LanguageExpressionDef;
    use camel_api::runtime::{
        CanonicalSplitAggregationSpec, CanonicalSplitExpressionSpec, CanonicalStepSpec,
        CanonicalWhenSpec,
    };

    let to = convert_step(CanonicalStepSpec::To {
        uri: "log:out".into(),
    })
    .unwrap();
    assert!(matches!(to, BuilderStep::To(_)));

    let log = convert_step(CanonicalStepSpec::Log {
        message: "hello".into(),
    })
    .unwrap();
    assert!(matches!(log, BuilderStep::Log { .. }));

    let filter = convert_step(CanonicalStepSpec::Filter {
        predicate: LanguageExpressionDef {
            language: "simple".into(),
            source: "${body} != null".into(),
        },
        steps: vec![CanonicalStepSpec::Stop],
    })
    .unwrap();
    assert!(matches!(filter, BuilderStep::DeclarativeFilter { .. }));

    let choice = convert_step(CanonicalStepSpec::Choice {
        whens: vec![CanonicalWhenSpec {
            predicate: LanguageExpressionDef {
                language: "simple".into(),
                source: "${body} == 1".into(),
            },
            steps: vec![CanonicalStepSpec::To {
                uri: "mock:a".into(),
            }],
        }],
        otherwise: Some(vec![CanonicalStepSpec::To {
            uri: "mock:b".into(),
        }]),
    })
    .unwrap();
    assert!(matches!(choice, BuilderStep::DeclarativeChoice { .. }));

    let split_lines = convert_step(CanonicalStepSpec::Split {
        expression: CanonicalSplitExpressionSpec::BodyLines,
        aggregation: CanonicalSplitAggregationSpec::CollectAll,
        parallel: true,
        parallel_limit: Some(4),
        trace_item_threshold: None,
        stop_on_exception: true,
        steps: vec![CanonicalStepSpec::Stop],
    })
    .unwrap();
    assert!(matches!(split_lines, BuilderStep::Split { .. }));

    let split_language = convert_step(CanonicalStepSpec::Split {
        expression: CanonicalSplitExpressionSpec::Language(LanguageExpressionDef {
            language: "simple".into(),
            source: "${body.items}".into(),
        }),
        aggregation: CanonicalSplitAggregationSpec::Original,
        parallel: false,
        parallel_limit: None,
        trace_item_threshold: None,
        stop_on_exception: false,
        steps: vec![CanonicalStepSpec::Stop],
    })
    .unwrap();
    assert!(matches!(
        split_language,
        BuilderStep::DeclarativeSplit { .. }
    ));

    let wire_tap = convert_step(CanonicalStepSpec::WireTap {
        uri: "direct:audit".into(),
    })
    .unwrap();
    assert!(matches!(wire_tap, BuilderStep::WireTap { .. }));

    let script = convert_step(CanonicalStepSpec::Script {
        expression: LanguageExpressionDef {
            language: "simple".into(),
            source: "${body}".into(),
        },
    })
    .unwrap();
    assert!(matches!(script, BuilderStep::DeclarativeScript { .. }));

    let delay = convert_step(CanonicalStepSpec::Delay {
        delay_ms: 500,
        dynamic_header: None,
    })
    .unwrap();
    assert!(matches!(delay, BuilderStep::Delay { .. }));

    let aggregate = convert_step(CanonicalStepSpec::Aggregate(
        camel_api::runtime::CanonicalAggregateSpec {
            header: "corr-id".into(),
            completion_size: Some(5),
            completion_timeout_ms: Some(1000),
            correlation_key: None,
            force_completion_on_stop: Some(true),
            discard_on_timeout: Some(false),
            strategy: camel_api::runtime::CanonicalAggregateStrategySpec::CollectAll,
            max_buckets: Some(100),
            max_bucket_size: None,
            bucket_ttl_ms: Some(60000),
            completion_predicate: None,
        },
    ))
    .unwrap();
    assert!(matches!(aggregate, BuilderStep::Aggregate { .. }));
}

#[test]
fn canonical_step_to_builder_step_maps_cache_with_nested_on_miss() {
    use camel_api::runtime::CanonicalStepSpec;

    let cache = convert_step(CanonicalStepSpec::Cache {
        repository: Some("default".into()),
        key: "${body.id}".into(),
        ttl: Some("60s".into()),
        max_entry_bytes: Some(1024),
        coalesce_misses: None,
        on_miss: vec![CanonicalStepSpec::To {
            uri: "log:miss".into(),
        }],
    })
    .unwrap();

    let BuilderStep::Cache {
        repository,
        key,
        ttl,
        max_entry_bytes,
        coalesce_misses,
        on_miss,
    } = cache
    else {
        panic!("expected BuilderStep::Cache");
    };
    assert_eq!(repository.as_deref(), Some("default"));
    assert_eq!(key.language, "simple");
    assert_eq!(key.source, "${body.id}");
    assert_eq!(ttl.as_deref(), Some("60s"));
    assert_eq!(max_entry_bytes, Some(1024));
    assert!(!coalesce_misses, "None must map to false");
    assert_eq!(on_miss.len(), 1);
    assert!(matches!(on_miss[0], BuilderStep::To(_)));
}

#[test]
fn canonical_step_to_builder_step_maps_cache_invalidate() {
    use camel_api::runtime::CanonicalStepSpec;

    let invalidate = convert_step(CanonicalStepSpec::CacheInvalidate {
        repository: None,
        key: Some("${body.id}".into()),
        key_prefix: None,
    })
    .unwrap();

    let BuilderStep::CacheInvalidate {
        repository,
        key,
        key_prefix,
    } = invalidate
    else {
        panic!("expected BuilderStep::CacheInvalidate");
    };
    assert_eq!(repository, None);
    assert_eq!(key_prefix, None);
    let key = key.expect("key must be present");
    assert_eq!(key.language, "simple");
    assert_eq!(key.source, "${body.id}");
}

#[test]
fn canonical_cache_clear_and_stats_convert() {
    use camel_api::runtime::CanonicalStepSpec;

    let clear = convert_step(CanonicalStepSpec::CacheClear {
        repository: Some("memory".into()),
    })
    .unwrap();
    let BuilderStep::CacheClear { repository } = clear else {
        panic!("expected BuilderStep::CacheClear");
    };
    assert_eq!(repository.as_deref(), Some("memory"));

    let stats = convert_step(CanonicalStepSpec::CacheStats { repository: None }).unwrap();
    let BuilderStep::CacheStats { repository } = stats else {
        panic!("expected BuilderStep::CacheStats");
    };
    assert_eq!(repository, None);
}

#[test]
fn canonical_step_to_builder_step_maps_cache_peek_stale_policies() {
    use camel_api::runtime::CanonicalStepSpec;

    let peek_default = convert_step(CanonicalStepSpec::CachePeekStale {
        repository: Some("persistent".into()),
        key: "last-good".into(),
        on_miss: None,
    })
    .unwrap();
    let BuilderStep::CachePeekStale { on_miss, .. } = peek_default else {
        panic!("expected BuilderStep::CachePeekStale");
    };
    assert_eq!(on_miss, camel_processor::PeekStaleMissPolicy::Stop);

    let peek_continue = convert_step(CanonicalStepSpec::CachePeekStale {
        repository: None,
        key: "last-good".into(),
        on_miss: Some("continue".into()),
    })
    .unwrap();
    let BuilderStep::CachePeekStale { on_miss, .. } = peek_continue else {
        panic!("expected BuilderStep::CachePeekStale");
    };
    assert_eq!(on_miss, camel_processor::PeekStaleMissPolicy::Continue);

    let peek_stop = convert_step(CanonicalStepSpec::CachePeekStale {
        repository: None,
        key: "last-good".into(),
        on_miss: Some("stop".into()),
    })
    .unwrap();
    let BuilderStep::CachePeekStale { on_miss, .. } = peek_stop else {
        panic!("expected BuilderStep::CachePeekStale");
    };
    assert_eq!(on_miss, camel_processor::PeekStaleMissPolicy::Stop);
}

#[test]
fn canonical_step_to_builder_step_rejects_invalid_peek_stale_on_miss() {
    use camel_api::runtime::CanonicalStepSpec;

    let err = convert_step(CanonicalStepSpec::CachePeekStale {
        repository: None,
        key: "last-good".into(),
        on_miss: Some("explode".into()),
    })
    .unwrap_err();

    let msg = format!("{err}");
    assert!(
        msg.contains("cache_peek_stale"),
        "error must name the step: {msg}"
    );
}

#[tokio::test]
async fn register_route_accepts_cache_steps_in_body() {
    use camel_api::runtime::{CanonicalRouteSpec, CanonicalStepSpec};

    // TrackingExecutionPort (register succeeds) forces canonical -> builder
    // conversion; with execution: None the spec never compiles.
    let execution: Arc<dyn RuntimeExecutionPort> = Arc::new(TrackingExecutionPort::new());
    let deps = build_test_deps_with_execution(execution);
    let spec = CanonicalRouteSpec {
        route_id: "route-cache-body".into(),
        from: "timer:test".into(),
        steps: vec![
            CanonicalStepSpec::Cache {
                repository: Some("memory".into()),
                key: "${body.id}".into(),
                ttl: Some("60s".into()),
                max_entry_bytes: None,
                coalesce_misses: None,
                on_miss: vec![CanonicalStepSpec::To {
                    uri: "log:miss".into(),
                }],
            },
            CanonicalStepSpec::CacheInvalidate {
                repository: None,
                key: Some("${body.id}".into()),
                key_prefix: None,
            },
        ],
        circuit_breaker: None,
        auto_startup: None,
        startup_order: None,
        concurrency: None,
        version: camel_api::runtime::CANONICAL_CONTRACT_VERSION,
    };

    let result = execute_command(
        &deps,
        RuntimeCommand::RegisterRoute {
            spec,
            command_id: "test".to_string(),
            causation_id: None,
        },
    )
    .await;

    result.unwrap();
    let aggregate = deps.repo.load("route-cache-body").await.unwrap().unwrap();
    assert_eq!(aggregate.state(), &RouteRuntimeState::Registered);
}

#[tokio::test]
async fn register_route_accepts_cache_peek_stale_in_circuit_breaker_fallback() {
    use camel_api::runtime::{CanonicalCircuitBreakerSpec, CanonicalRouteSpec, CanonicalStepSpec};

    // TrackingExecutionPort (register succeeds) forces canonical -> builder
    // conversion of circuit_breaker.fallback.
    let execution: Arc<dyn RuntimeExecutionPort> = Arc::new(TrackingExecutionPort::new());
    let deps = build_test_deps_with_execution(execution);
    let spec = CanonicalRouteSpec {
        route_id: "route-cache-fallback".into(),
        from: "timer:test".into(),
        steps: vec![CanonicalStepSpec::To {
            uri: "log:out".into(),
        }],
        circuit_breaker: Some(CanonicalCircuitBreakerSpec {
            failure_threshold: 2,
            open_duration_ms: 1000,
            fallback: vec![CanonicalStepSpec::CachePeekStale {
                repository: Some("persistent".into()),
                key: "last-good".into(),
                on_miss: Some("stop".into()),
            }],
        }),
        auto_startup: None,
        startup_order: None,
        concurrency: None,
        version: camel_api::runtime::CANONICAL_CONTRACT_VERSION,
    };

    let result = execute_command(
        &deps,
        RuntimeCommand::RegisterRoute {
            spec,
            command_id: "test".to_string(),
            causation_id: None,
        },
    )
    .await;

    result.unwrap();
    let aggregate = deps
        .repo
        .load("route-cache-fallback")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(aggregate.state(), &RouteRuntimeState::Registered);
}

#[test]
fn canonical_route_conversion_with_circuit_breaker() {
    use camel_api::runtime::{CanonicalCircuitBreakerSpec, CanonicalRouteSpec, CanonicalStepSpec};

    let spec = CanonicalRouteSpec {
        route_id: "route-x".into(),
        from: "timer:tick".into(),
        steps: vec![CanonicalStepSpec::Stop],
        circuit_breaker: Some(CanonicalCircuitBreakerSpec {
            failure_threshold: 3,
            open_duration_ms: 500,
            fallback: Vec::new(),
        }),
        auto_startup: None,
        startup_order: None,
        concurrency: None,
        version: camel_api::runtime::CANONICAL_CONTRACT_VERSION,
    };

    let route =
        canonical_to_route_definition(spec, &crate::TransactionManagerRegistry::new(), None)
            .unwrap();
    assert_eq!(route.route_id(), "route-x");
    assert_eq!(route.from_uri(), "timer:tick");
}

#[test]
fn canonical_route_conversion_threads_circuit_breaker_fallback() {
    use camel_api::runtime::{CanonicalCircuitBreakerSpec, CanonicalRouteSpec, CanonicalStepSpec};

    let spec = CanonicalRouteSpec {
        route_id: "route-fb".into(),
        from: "timer:tick".into(),
        steps: vec![CanonicalStepSpec::Stop],
        circuit_breaker: Some(CanonicalCircuitBreakerSpec {
            failure_threshold: 3,
            open_duration_ms: 500,
            fallback: vec![CanonicalStepSpec::To {
                uri: "log:fallback".into(),
            }],
        }),
        auto_startup: None,
        startup_order: None,
        concurrency: None,
        version: camel_api::runtime::CANONICAL_CONTRACT_VERSION,
    };

    let route =
        canonical_to_route_definition(spec, &crate::TransactionManagerRegistry::new(), None)
            .unwrap();
    assert!(route.circuit_breaker_config().is_some());
    assert_eq!(route.circuit_breaker_fallback.len(), 1);
    assert!(matches!(
        &route.circuit_breaker_fallback[0],
        BuilderStep::To(uri) if uri == "log:fallback"
    ));
}

#[test]
fn canonical_route_conversion_rejects_invalid_fallback_step_config() {
    use camel_api::runtime::{CanonicalCircuitBreakerSpec, CanonicalRouteSpec, CanonicalStepSpec};

    // All canonical step variants are now supported; fail-closed coverage
    // continues through invalid step configuration (on_miss policy), which
    // must error naming the step inside the circuit_breaker fallback path.
    let spec = CanonicalRouteSpec {
        route_id: "route-fb-bad".into(),
        from: "timer:tick".into(),
        steps: vec![CanonicalStepSpec::Stop],
        circuit_breaker: Some(CanonicalCircuitBreakerSpec {
            failure_threshold: 3,
            open_duration_ms: 500,
            fallback: vec![CanonicalStepSpec::CachePeekStale {
                repository: None,
                key: "k".into(),
                on_miss: Some("explode".into()),
            }],
        }),
        auto_startup: None,
        startup_order: None,
        concurrency: None,
        version: camel_api::runtime::CANONICAL_CONTRACT_VERSION,
    };

    let err = match canonical_to_route_definition(
        spec,
        &crate::TransactionManagerRegistry::new(),
        None,
    ) {
        Ok(_) => panic!("invalid fallback step config must fail"),
        Err(e) => e,
    };
    let msg = err.to_string();
    assert!(msg.contains("circuit_breaker fallback"), "got: {msg}");
    assert!(msg.contains("cache_peek_stale"), "got: {msg}");
}

#[test]
fn cb_fallback_preserves_typed_transaction_error() {
    use camel_api::runtime::CanonicalTransactedSpec;
    use camel_api::runtime::{CanonicalCircuitBreakerSpec, CanonicalRouteSpec, CanonicalStepSpec};
    use camel_api::transaction::TransactionError;

    // A transacted block inside a circuit_breaker fallback must surface the
    // typed ManagerMissing error — the fallback lowering site must not erase
    // the variant into `Config`.
    let spec = CanonicalRouteSpec {
        route_id: "route-fb-tx".into(),
        from: "timer:tick".into(),
        steps: vec![CanonicalStepSpec::Stop],
        circuit_breaker: Some(CanonicalCircuitBreakerSpec {
            failure_threshold: 3,
            open_duration_ms: 500,
            fallback: vec![CanonicalStepSpec::Transacted(CanonicalTransactedSpec {
                datasource: "pg".into(),
                steps: vec![CanonicalStepSpec::To {
                    uri: "sql:select 1?datasource=pg".into(),
                }],
            })],
        }),
        auto_startup: None,
        startup_order: None,
        concurrency: None,
        version: camel_api::runtime::CANONICAL_CONTRACT_VERSION,
    };

    let err = match canonical_to_route_definition(
        spec,
        &crate::TransactionManagerRegistry::new(),
        None,
    ) {
        Ok(_) => panic!("fallback transacted block with no manager must fail"),
        Err(e) => e,
    };

    assert!(
        matches!(
            &err,
            CamelError::Transaction(TransactionError::ManagerMissing { datasource })
                if datasource == "pg"
        ),
        "expected typed ManagerMissing('pg'), got {err:?}"
    );
}

/// Test-only manager for the canonical fan-in fixtures (sqltrans-exec step 3).
/// The walk never opens a session; only registry resolution observes it.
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

/// Registry resolving only `pg`, mirroring a future populated
/// `CommandDeps.transaction_registry` (step 4 adds the registration entry
/// point; the walk contract is exercised here through the same lookup).
fn registry_with_pg() -> Arc<crate::TransactionManagerRegistry> {
    let registry = crate::TransactionManagerRegistry::new();
    let manager: Arc<dyn camel_api::transaction::TransactionManager> =
        Arc::new(WalkSeamManager { datasource: "pg" });
    registry.register("pg", manager).expect("fresh registry");
    Arc::new(registry)
}

#[test]
fn canonical_fan_in_rejects_transaction_control_sql() {
    use camel_api::runtime::{CanonicalRouteSpec, CanonicalStepSpec, CanonicalTransactedSpec};
    use camel_api::transaction::TransactionError;

    // The canonical lowering arm runs the ONE load walk with the
    // registry-backed resolver: a joined sql step issuing COMMIT is rejected
    // with TransactionControlSql even though the manager resolves.
    let spec = CanonicalRouteSpec {
        route_id: "route-tx-control".into(),
        from: "timer:tick".into(),
        steps: vec![CanonicalStepSpec::Transacted(CanonicalTransactedSpec {
            datasource: "pg".into(),
            steps: vec![CanonicalStepSpec::To {
                uri: "sql:update t set a=1; COMMIT?datasource=pg&transactionMode=Managed".into(),
            }],
        })],
        circuit_breaker: None,
        auto_startup: None,
        startup_order: None,
        concurrency: None,
        version: camel_api::runtime::CANONICAL_CONTRACT_VERSION,
    };

    let err = match canonical_to_route_definition(spec, &registry_with_pg(), None) {
        Ok(_) => panic!("control SQL in a joined step must fail the walk"),
        Err(e) => e,
    };
    assert!(
        matches!(
            &err,
            CamelError::Transaction(TransactionError::TransactionControlSql { step, statement })
                if step == "sql:update t set a=1; COMMIT?datasource=pg&transactionMode=Managed"
                    && statement == "COMMIT"
        ),
        "expected TransactionControlSql naming step + statement, got {err:?}"
    );
}

#[test]
fn canonical_fan_in_nested_block_reports_nested_not_manager_missing() {
    use camel_api::runtime::{CanonicalRouteSpec, CanonicalStepSpec, CanonicalTransactedSpec};
    use camel_api::transaction::TransactionError;

    // R3-2 precedence proof: with the OUTER datasource's manager registered,
    // a nested canonical block must surface as `NestedBlock` at the outermost
    // walk — never as an inner `ManagerMissing` fired before the structural
    // check.
    let spec = CanonicalRouteSpec {
        route_id: "route-tx-nested".into(),
        from: "timer:tick".into(),
        steps: vec![CanonicalStepSpec::Transacted(CanonicalTransactedSpec {
            datasource: "pg".into(),
            steps: vec![CanonicalStepSpec::Transacted(CanonicalTransactedSpec {
                datasource: "audit".into(),
                steps: vec![CanonicalStepSpec::To {
                    uri: "sql:select 1?datasource=audit".into(),
                }],
            })],
        })],
        circuit_breaker: None,
        auto_startup: None,
        startup_order: None,
        concurrency: None,
        version: camel_api::runtime::CANONICAL_CONTRACT_VERSION,
    };

    let err = match canonical_to_route_definition(spec, &registry_with_pg(), None) {
        Ok(_) => panic!("a nested transacted block must fail the walk"),
        Err(e) => e,
    };
    assert!(
        matches!(
            &err,
            CamelError::Transaction(TransactionError::NestedBlock { inner })
                if inner == "audit"
        ),
        "expected NestedBlock naming the inner datasource, got {err:?}"
    );
}

/// sqltrans-exec 1.5: the block lowers to `BuilderStep::Transacted` AND that
/// lowered definition compiles to a RUNNING segment — the compile-level pin
/// from task 1.2 re-applied to the walk's own output, so the two halves of
/// the contract (walk + step compiler) are asserted on one definition.
///
/// The manager double below DOES open a session (the 1.2 spy pattern): the
/// compiled block installs that session as the `BLOCK_SESSION` binding, the
/// spy `sql:` producer observes it, and the baked scope id is stable across
/// executions of the one compiled block.
#[tokio::test]
async fn registered_manager_and_catalog_url_pass_the_walk() {
    use camel_api::datasource::{DatasourceCatalog, DatasourceConfig, GetPoolFuture};
    use camel_api::runtime::{CanonicalRouteSpec, CanonicalStepSpec, CanonicalTransactedSpec};

    // The URL seam went live at the canonical boundary: a registered manager
    // plus a catalog-supplied postgres URL passes the walk, so the block is
    // lowered to `BuilderStep::Transacted` (and the route-add backstop is the
    // only remaining gate).
    struct UrlSeamCatalog {
        db_url: &'static str,
    }
    impl DatasourceCatalog for UrlSeamCatalog {
        fn get_config(&self, _name: &str) -> Option<DatasourceConfig> {
            Some(DatasourceConfig {
                db_url: self.db_url.to_string(),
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

    let catalog = UrlSeamCatalog {
        db_url: "postgres://camel:camel@127.0.0.1:5432/camel",
    };
    let spec = CanonicalRouteSpec {
        route_id: "route-tx-url".into(),
        from: "timer:tick".into(),
        steps: vec![CanonicalStepSpec::Transacted(CanonicalTransactedSpec {
            datasource: "pg".into(),
            steps: vec![CanonicalStepSpec::To {
                uri: "sql:select 1?datasource=pg".into(),
            }],
        })],
        circuit_breaker: None,
        auto_startup: None,
        startup_order: None,
        concurrency: None,
        version: camel_api::runtime::CANONICAL_CONTRACT_VERSION,
    };

    let definition = canonical_to_route_definition(spec, &registry_with_pg(), Some(&catalog))
        .expect("a registered manager with a postgres URL must pass the walk");
    assert!(
        matches!(
            definition.steps(),
            [BuilderStep::Transacted { datasource, .. }] if datasource == "pg"
        ),
        "the block must lower to BuilderStep::Transacted"
    );

    // ── compile-level pin: the lowered definition RUNS ────────────────────
    //
    // `registry_with_pg()` carries the walk-seam manager (its `open_session`
    // panics by design: the walk never opens one). Compilation resolves the
    // manager from the context registry, so install a session-opening double
    // here — the same shape task 1.2's spy test uses.
    {
        use camel_api::transaction::join::current_block_session;
        use camel_api::{BoxProcessorExt, Exchange, PipelineOutcome, ProducerContext};
        use camel_component_api::{Component, ComponentContext, Endpoint, RuntimeObservability};

        use crate::lifecycle::adapters::route_controller::DefaultRouteController;
        use crate::lifecycle::adapters::step_compilers::CompiledStep;
        use crate::lifecycle::adapters::step_resolution::FunctionStagingMode;
        use crate::shared::components::domain::Registry;

        /// Observations made by the spy producer: `(datasource, scope id)`.
        type Observed = Arc<Mutex<Vec<(String, u64)>>>;

        /// Endpoint whose producer IS the spy: it asserts the block binding
        /// is installed and records which datasource/scope it saw.
        struct SpyEndpoint {
            uri: String,
            seen: Observed,
            session: Arc<dyn camel_api::transaction::TransactionSession>,
        }

        impl Endpoint for SpyEndpoint {
            fn uri(&self) -> &str {
                &self.uri
            }

            fn create_consumer(
                &self,
                _rt: Arc<dyn RuntimeObservability>,
            ) -> Result<Box<dyn camel_component_api::Consumer>, CamelError> {
                Err(CamelError::EndpointCreationFailed("not a consumer".into()))
            }

            fn create_producer(
                &self,
                _rt: Arc<dyn RuntimeObservability>,
                _ctx: &ProducerContext,
            ) -> Result<camel_api::BoxProcessor, CamelError> {
                let seen = Arc::clone(&self.seen);
                let session = Arc::clone(&self.session);
                Ok(camel_api::BoxProcessor::from_fn(move |ex| {
                    let seen = Arc::clone(&seen);
                    let session = Arc::clone(&session);
                    Box::pin(async move {
                        let running = current_block_session()
                            .expect("the block body must see the BLOCK_SESSION binding");
                        assert_eq!(running.datasource(), "pg");
                        assert!(
                            Arc::ptr_eq(&running.session(), &session),
                            "the body must observe the manager's own session"
                        );
                        seen.lock()
                            .expect("spy lock")
                            .push((running.datasource().to_owned(), running.scope().get()));
                        Ok(ex)
                    })
                }))
            }
        }

        /// Component vending the spy endpoint for the `sql:` scheme: the
        /// lowered block body resolves through this stub, so compilation
        /// never touches a real database.
        struct SpyComponent {
            seen: Observed,
            session: Arc<dyn camel_api::transaction::TransactionSession>,
        }

        #[async_trait]
        impl Component for SpyComponent {
            fn scheme(&self) -> &str {
                "sql"
            }

            fn create_endpoint(
                &self,
                uri: &str,
                _ctx: &dyn ComponentContext,
            ) -> Result<Box<dyn Endpoint>, CamelError> {
                Ok(Box::new(SpyEndpoint {
                    uri: uri.to_string(),
                    seen: Arc::clone(&self.seen),
                    session: Arc::clone(&self.session),
                }))
            }
        }

        let session: Arc<dyn camel_api::transaction::TransactionSession> =
            Arc::new(crate::test_support::FakeTransactionSession::new("pg"));
        let seen: Observed = Arc::default();

        let managers = crate::TransactionManagerRegistry::new();
        managers
            .register(
                "pg",
                Arc::new(crate::test_support::FixedSessionManager::new(Arc::clone(
                    &session,
                ))),
            )
            .expect("register pg");

        let registry = Arc::new(Mutex::new(Registry::new()));
        registry
            .lock()
            .expect("registry lock")
            .register(Arc::new(SpyComponent {
                seen: Arc::clone(&seen),
                session,
            }));

        let mut controller = DefaultRouteController::new(
            Arc::clone(&registry),
            Arc::new(camel_api::NoopPlatformService::default()),
        );
        controller.set_transaction_managers(Arc::new(managers));

        let mut compiled = controller
            .resolve_steps(
                definition.steps().to_vec(),
                &ProducerContext::new(),
                &registry,
                Some("route-tx-url"),
                &FunctionStagingMode::DirectAdd,
            )
            .expect("the lowered block must compile through the step-compiler registry");

        let CompiledStep::Segment { mut segment, .. } = compiled.pop().expect("one compiled step")
        else {
            panic!("the lowered block must compile to a segment, got {compiled:?}");
        };

        // Two runs must observe the SAME scope id: the compiler bakes ONE id
        // per block, so repeated executions of the lowered definition agree.
        for run in 1..=2 {
            let outcome = segment.run(Exchange::default()).await;
            assert!(
                matches!(outcome, PipelineOutcome::Completed(_)),
                "run {run} must complete, got {outcome:?}"
            );
        }

        let observed = seen.lock().expect("spy lock").clone();
        assert_eq!(
            observed.len(),
            2,
            "both runs must execute the block body, saw {observed:?}"
        );
        assert_eq!(observed[0].0, "pg");
        assert_eq!(observed[1].0, "pg");
        assert_eq!(
            observed[0].1, observed[1].1,
            "the baked scope id must be stable across runs of the lowered definition"
        );
    }
}

#[test]
fn registered_manager_without_catalog_names_datasource_in_dialect_error() {
    use camel_api::runtime::{CanonicalRouteSpec, CanonicalStepSpec, CanonicalTransactedSpec};
    use camel_api::transaction::TransactionError;

    // Probe R2-3 fallback: a resolved manager whose URL cannot be resolved
    // (no catalog installed) fails closed with `DialectUnprovable` naming the
    // DATASOURCE in the scheme field (no scheme exists to name).
    let spec = CanonicalRouteSpec {
        route_id: "route-tx-no-url".into(),
        from: "timer:tick".into(),
        steps: vec![CanonicalStepSpec::Transacted(CanonicalTransactedSpec {
            datasource: "pg".into(),
            steps: vec![CanonicalStepSpec::To {
                uri: "sql:select 1?datasource=pg".into(),
            }],
        })],
        circuit_breaker: None,
        auto_startup: None,
        startup_order: None,
        concurrency: None,
        version: camel_api::runtime::CANONICAL_CONTRACT_VERSION,
    };

    let err = match canonical_to_route_definition(spec, &registry_with_pg(), None) {
        Ok(_) => panic!("an absent URL source must fail the dialect stage"),
        Err(error) => error,
    };
    assert!(
        matches!(
            &err,
            CamelError::Transaction(TransactionError::DialectUnprovable { scheme })
                if scheme == "pg"
        ),
        "expected DialectUnprovable naming the datasource, got {err:?}"
    );
}

#[tokio::test]
async fn canonical_runtime_registration_rejects_block() {
    use camel_api::runtime::{CanonicalRouteSpec, CanonicalStepSpec, CanonicalTransactedSpec};
    use camel_api::transaction::TransactionError;

    // Journal replay at boot and the public register command share this
    // lowering path (`handle_register` -> `canonical_to_route_definition` ->
    // `canonical_step_to_builder_step`). Production registers no manager in
    // slice 1, so a `transacted` block must fail with the typed transaction
    // error — never the `#[non_exhaustive]` wildcard's `Config` error.
    let execution: Arc<dyn RuntimeExecutionPort> = Arc::new(TrackingExecutionPort::new());
    let deps = build_test_deps_with_execution(execution);
    let spec = CanonicalRouteSpec {
        route_id: "route-tx".into(),
        from: "timer:test".into(),
        steps: vec![
            CanonicalStepSpec::To {
                uri: "log:before".into(),
            },
            CanonicalStepSpec::Transacted(CanonicalTransactedSpec {
                datasource: "pg".into(),
                steps: vec![
                    CanonicalStepSpec::To {
                        uri: "sql:select 1?datasource=pg".into(),
                    },
                    CanonicalStepSpec::To {
                        uri: "sql:insert into t values (1)?datasource=pg".into(),
                    },
                ],
            }),
        ],
        circuit_breaker: None,
        auto_startup: None,
        startup_order: None,
        concurrency: None,
        version: camel_api::runtime::CANONICAL_CONTRACT_VERSION,
    };

    let err = execute_command(
        &deps,
        RuntimeCommand::RegisterRoute {
            spec,
            command_id: "test".to_string(),
            causation_id: None,
        },
    )
    .await
    .unwrap_err();

    assert!(
        matches!(
            &err,
            CamelError::Transaction(TransactionError::ManagerMissing { datasource })
                if datasource == "pg"
        ),
        "expected typed ManagerMissing('pg'), got {err:?}"
    );
}

#[test]
fn canonical_block_rejects_parallel_split() {
    use camel_api::runtime::{
        CanonicalSplitAggregationSpec, CanonicalSplitExpressionSpec, CanonicalStepSpec,
        CanonicalTransactedSpec,
    };
    use camel_api::transaction::TransactionError;

    // The manager for `pg` IS registered (via `registry_with_pg()`), so the
    // asserted variant proves the structural check wins over `ManagerMissing`.
    let registry = registry_with_pg();
    let step = CanonicalStepSpec::Transacted(CanonicalTransactedSpec {
        datasource: "pg".into(),
        steps: vec![CanonicalStepSpec::Split {
            expression: CanonicalSplitExpressionSpec::BodyLines,
            aggregation: CanonicalSplitAggregationSpec::LastWins,
            parallel: true,
            parallel_limit: None,
            trace_item_threshold: None,
            stop_on_exception: false,
            steps: vec![CanonicalStepSpec::To {
                uri: "sql:select 1?datasource=pg&transactionMode=Managed".into(),
            }],
        }],
    });

    let err = match canonical_step_to_builder_step_at(step, &registry, None, 0) {
        Ok(_) => panic!("a parallel split inside a transacted block must fail the walk"),
        Err(e) => e,
    };
    assert!(
        matches!(
            &err,
            CamelError::Transaction(TransactionError::ParallelInBlock { step, datasource })
                if step == "split" && datasource == "pg"
        ),
        "expected ParallelInBlock on 'split'/'pg', got {err:?}"
    );
}

#[test]
fn canonical_block_rejects_wiretap_and_multicast() {
    use camel_api::MulticastConfig;
    use camel_api::runtime::{CanonicalStepSpec, CanonicalTransactedSpec};
    use camel_api::transaction::TransactionError;

    // The manager for `pg` IS registered (via `registry_with_pg()`), so every
    // asserted variant proves the structural check wins over `ManagerMissing`.
    let registry = registry_with_pg();

    // (a) wire tap on a joined sql URI.
    let step = CanonicalStepSpec::Transacted(CanonicalTransactedSpec {
        datasource: "pg".into(),
        steps: vec![
            CanonicalStepSpec::To {
                uri: "sql:select 1?datasource=pg&transactionMode=Managed".into(),
            },
            CanonicalStepSpec::WireTap {
                uri: "sql:select 1?datasource=pg&transactionMode=Managed".into(),
            },
        ],
    });
    let err = match canonical_step_to_builder_step_at(step, &registry, None, 0) {
        Ok(_) => panic!("a wire tap on a joined sql step must fail the walk"),
        Err(e) => e,
    };
    assert!(
        matches!(
            &err,
            CamelError::Transaction(TransactionError::WireTapInBlock { step, datasource })
                if step == "sql:select 1?datasource=pg&transactionMode=Managed"
                    && datasource == "pg"
        ),
        "expected WireTapInBlock naming the tapped URI, got {err:?}"
    );

    // (b) wire tap callee on a foreign datasource.
    let step = CanonicalStepSpec::Transacted(CanonicalTransactedSpec {
        datasource: "pg".into(),
        steps: vec![CanonicalStepSpec::WireTap {
            uri: "sql:select 1?datasource=audit".into(),
        }],
    });
    let err = match canonical_step_to_builder_step_at(step, &registry, None, 0) {
        Ok(_) => panic!("a foreign-datasource wire tap must fail the walk"),
        Err(e) => e,
    };
    assert!(
        matches!(
            &err,
            CamelError::Transaction(TransactionError::ForeignDatasource {
                step,
                block_datasource,
                step_datasource,
            }) if step == "sql:select 1?datasource=audit"
                && block_datasource == "pg"
                && step_datasource == "audit"
        ),
        "expected ForeignDatasource naming both datasources, got {err:?}"
    );

    // (c) multicast reaching a joined sql step inside the block.
    let built = BuilderStep::Transacted {
        datasource: "pg".into(),
        steps: vec![BuilderStep::Multicast {
            steps: vec![BuilderStep::To(
                "sql:select 1?datasource=pg&transactionMode=Managed".into(),
            )],
            config: MulticastConfig::new(),
        }],
    };
    let err = match crate::transacted_walk::walk_transacted_block(
        &built,
        &|ds: &str| registry.get(ds),
        &|_ds: &str| None,
    ) {
        Ok(()) => panic!("a multicast reaching joined sql must fail the walk"),
        Err(e) => e,
    };
    assert!(
        matches!(
            &err,
            CamelError::Transaction(TransactionError::MulticastInBlock { step, datasource })
                if step == "multicast" && datasource == "pg"
        ),
        "expected MulticastInBlock on 'multicast'/'pg', got {err:?}"
    );
}

#[test]
fn canonical_block_rejects_nested_and_unnamed() {
    use camel_api::runtime::{CanonicalStepSpec, CanonicalTransactedSpec};
    use camel_api::transaction::TransactionError;

    // The manager for `pg` IS registered (via `registry_with_pg()`), so both
    // asserted variants prove the structural check wins over `ManagerMissing`.
    let registry = registry_with_pg();

    // Nested block: the inner datasource is named, never resolved.
    let step = CanonicalStepSpec::Transacted(CanonicalTransactedSpec {
        datasource: "pg".into(),
        steps: vec![CanonicalStepSpec::Transacted(CanonicalTransactedSpec {
            datasource: "inner".into(),
            steps: vec![],
        })],
    });
    let err = match canonical_step_to_builder_step_at(step, &registry, None, 0) {
        Ok(_) => panic!("a nested transacted block must fail the walk"),
        Err(e) => e,
    };
    assert!(
        matches!(
            &err,
            CamelError::Transaction(TransactionError::NestedBlock { inner }) if inner == "inner"
        ),
        "expected NestedBlock naming the inner datasource, got {err:?}"
    );

    // Unnamed sql step: no `datasource` parameter.
    let step = CanonicalStepSpec::Transacted(CanonicalTransactedSpec {
        datasource: "pg".into(),
        steps: vec![CanonicalStepSpec::To {
            uri: "sql:select 1".into(),
        }],
    });
    let err = match canonical_step_to_builder_step_at(step, &registry, None, 0) {
        Ok(_) => panic!("an unnamed sql step must fail the walk"),
        Err(e) => e,
    };
    assert!(
        matches!(
            &err,
            CamelError::Transaction(TransactionError::UnnamedDatasource { step })
                if step == "sql:select 1"
        ),
        "expected UnnamedDatasource naming the step, got {err:?}"
    );
}

// ── host-branch-mode Task 2.5: ADR-0101 load surface in both host modes ──

/// Datasource catalog supplying the PostgreSQL URL the load walk's dialect
/// stage needs for successful transacted-block registrations. It serves no
/// pool; the walk never opens a session or connection.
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

/// Build the real registration-seam load surface (`CamelContext`) whose
/// controller carries the chosen branch concurrency. `None` leaves the
/// builder's default (`Tasks`) untouched; `Some(mode)` selects explicitly.
/// A `pg` manager (walk seam, never opens a session) and PostgreSQL URL
/// catalog are installed so structural rejections are proven to win over
/// resolution tails and a clean block loads.
async fn loader_context_with_branch_mode(
    mode: Option<camel_api::branch_concurrency::BranchConcurrency>,
) -> crate::CamelContext {
    let builder = crate::CamelContext::builder();
    let builder = match mode {
        Some(mode) => builder.branch_concurrency(mode),
        None => builder,
    };
    let ctx = builder.build().await.expect("build loader context");
    let manager: Arc<dyn camel_api::transaction::TransactionManager> =
        Arc::new(WalkSeamManager { datasource: "pg" });
    ctx.register_transaction_manager("pg", manager)
        .expect("register pg transaction manager");
    ctx.install_datasource_catalog(Arc::new(PostgresUrlCatalog))
        .expect("install postgres datasource catalog");
    ctx
}

/// Extract the typed transaction error from a failed registration-seam load.
fn expect_loader_transaction_error(error: CamelError) -> camel_api::transaction::TransactionError {
    match error {
        CamelError::Transaction(error) => error,
        other => panic!("expected CamelError::Transaction, got {other:?}"),
    }
}

/// Structural load outcome: `Ok(())` or the extracted typed transaction error.
/// Any non-transaction failure panics so an unexpected error cannot hide.
fn load_transaction_outcome(
    result: Result<(), CamelError>,
) -> Result<(), camel_api::transaction::TransactionError> {
    match result {
        Ok(()) => Ok(()),
        Err(CamelError::Transaction(error)) => Err(error),
        Err(other) => {
            panic!("expected a successful load or typed transaction outcome, got {other:?}")
        }
    }
}

/// Load one ADR-0101 rejection construct on the default host and on the
/// cooperative host, extract the typed `TransactionError` from BOTH runs, and
/// compare the extracted values directly (variant + fields).
async fn assert_loader_rejection_identical(
    default_ctx: &crate::CamelContext,
    cooperative_ctx: &crate::CamelContext,
    name: &str,
    steps: Vec<BuilderStep>,
    expected: camel_api::transaction::TransactionError,
) {
    let route_id = format!("loader-rejection-{name}");
    let make = || {
        RouteDefinition::new(
            "direct:start",
            vec![BuilderStep::Transacted {
                datasource: "pg".to_string(),
                steps: steps.clone(),
            }],
        )
        .with_route_id(route_id.clone())
    };
    let default_error = expect_loader_transaction_error(
        default_ctx
            .add_route_definition(make())
            .await
            .expect_err("the default host must reject the construct"),
    );
    let cooperative_error = expect_loader_transaction_error(
        cooperative_ctx
            .add_route_definition(make())
            .await
            .expect_err("the cooperative host must reject the construct"),
    );
    assert_eq!(
        default_error, expected,
        "{name}: default host must produce the ADR-0101 typed error"
    );
    assert_eq!(
        cooperative_error, expected,
        "{name}: cooperative host must produce the ADR-0101 typed error"
    );
    assert_eq!(
        cooperative_error, default_error,
        "{name}: cooperative and default hosts must agree structurally"
    );
}

/// ADR-0101 load rejections are unchanged under a cooperative host: every
/// construct the ADR rejects today produces the SAME typed `TransactionError`
/// (extracted from the `CamelError` and compared structurally) on a context
/// built with `BranchConcurrency::Cooperative` and on the default host.
#[tokio::test]
async fn loader_rejections_identical_under_cooperative_host() {
    use camel_api::MulticastConfig;
    use camel_api::branch_concurrency::BranchConcurrency;
    use camel_api::splitter::{SplitterConfig, split_body_lines};
    use camel_api::transaction::TransactionError;

    let mut default_ctx = loader_context_with_branch_mode(None).await;
    let mut cooperative_ctx =
        loader_context_with_branch_mode(Some(BranchConcurrency::Cooperative)).await;

    let joined_sql =
        || BuilderStep::To("sql:select 1?datasource=pg&transactionMode=Managed".to_string());

    // 1. Parallel split reaching a joined SQL step.
    assert_loader_rejection_identical(
        &default_ctx,
        &cooperative_ctx,
        "parallel-split",
        vec![BuilderStep::Split {
            config: SplitterConfig::new(split_body_lines()).parallel(true),
            steps: vec![joined_sql()],
        }],
        TransactionError::ParallelInBlock {
            step: "split".to_string(),
            datasource: "pg".to_string(),
        },
    )
    .await;

    // 2. Multicast reaching a joined SQL step.
    assert_loader_rejection_identical(
        &default_ctx,
        &cooperative_ctx,
        "multicast",
        vec![BuilderStep::Multicast {
            steps: vec![joined_sql()],
            config: MulticastConfig::new(),
        }],
        TransactionError::MulticastInBlock {
            step: "multicast".to_string(),
            datasource: "pg".to_string(),
        },
    )
    .await;

    // 3. WireTap reaching a joined SQL step.
    let wiretap_uri = "sql:insert into audit values (1)?datasource=pg&transactionMode=Managed";
    assert_loader_rejection_identical(
        &default_ctx,
        &cooperative_ctx,
        "wiretap",
        vec![BuilderStep::WireTap {
            uri: wiretap_uri.to_string(),
        }],
        TransactionError::WireTapInBlock {
            step: wiretap_uri.to_string(),
            datasource: "pg".to_string(),
        },
    )
    .await;

    // 4. StreamList reaching a joined SQL step.
    let stream_list_uri = "sql:select 1?datasource=pg&outputType=StreamList";
    assert_loader_rejection_identical(
        &default_ctx,
        &cooperative_ctx,
        "stream-list",
        vec![BuilderStep::To(stream_list_uri.to_string())],
        TransactionError::StreamListInBlock {
            step: stream_list_uri.to_string(),
            datasource: "pg".to_string(),
        },
    )
    .await;

    // 5. seda: escape reaching a joined SQL step.
    assert_loader_rejection_identical(
        &default_ctx,
        &cooperative_ctx,
        "seda-escape",
        vec![joined_sql(), BuilderStep::To("seda:orders".to_string())],
        TransactionError::SedaInBlock {
            step: "seda:orders".to_string(),
            datasource: "pg".to_string(),
        },
    )
    .await;

    // 6. Asynchronous broker handoff reaching a joined SQL step (the
    // Kafka-style async producer construct).
    assert_loader_rejection_identical(
        &default_ctx,
        &cooperative_ctx,
        "async-broker-handoff",
        vec![joined_sql(), BuilderStep::To("kafka:orders".to_string())],
        TransactionError::AsyncInBlock {
            step: "kafka:orders".to_string(),
            datasource: "pg".to_string(),
        },
    )
    .await;

    // 7. SQL step on a foreign datasource.
    let foreign_uri = "sql:select 1?datasource=audit";
    assert_loader_rejection_identical(
        &default_ctx,
        &cooperative_ctx,
        "foreign-datasource",
        vec![BuilderStep::To(foreign_uri.to_string())],
        TransactionError::ForeignDatasource {
            step: foreign_uri.to_string(),
            block_datasource: "pg".to_string(),
            step_datasource: "audit".to_string(),
        },
    )
    .await;

    // 8. SQL step on an unnamed datasource.
    let unnamed_uri = "sql:select 1";
    assert_loader_rejection_identical(
        &default_ctx,
        &cooperative_ctx,
        "unnamed-datasource",
        vec![BuilderStep::To(unnamed_uri.to_string())],
        TransactionError::UnnamedDatasource {
            step: unnamed_uri.to_string(),
        },
    )
    .await;

    // 9. Nested transacted block.
    assert_loader_rejection_identical(
        &default_ctx,
        &cooperative_ctx,
        "nested-block",
        vec![BuilderStep::Transacted {
            datasource: "inner".to_string(),
            steps: Vec::new(),
        }],
        TransactionError::NestedBlock {
            inner: "inner".to_string(),
        },
    )
    .await;

    default_ctx
        .stop()
        .await
        .expect("stop default loader context");
    cooperative_ctx
        .stop()
        .await
        .expect("stop cooperative loader context");
}

/// A transacted block whose parallel split reaches NO joined SQL step is
/// legal under BOTH host selections: the load succeeds with the same typed
/// outcome under `Cooperative` and under `Tasks`, with no new rejection.
#[tokio::test]
async fn parallel_eip_in_non_joining_transacted_block_legal_both_modes() {
    use camel_api::branch_concurrency::BranchConcurrency;
    use camel_api::splitter::{SplitterConfig, split_body_lines};

    let mut tasks_ctx = loader_context_with_branch_mode(Some(BranchConcurrency::Tasks)).await;
    let mut cooperative_ctx =
        loader_context_with_branch_mode(Some(BranchConcurrency::Cooperative)).await;
    let make = |route_id: &str| {
        RouteDefinition::new(
            "timer:tick?period=60000",
            vec![BuilderStep::Transacted {
                datasource: "pg".to_string(),
                steps: vec![BuilderStep::Split {
                    config: SplitterConfig::new(split_body_lines()).parallel(true),
                    steps: vec![BuilderStep::Log {
                        level: LogLevel::Info,
                        message: "fragment".to_string(),
                    }],
                }],
            }],
        )
        .with_route_id(route_id)
    };

    let tasks_outcome = load_transaction_outcome(
        tasks_ctx
            .add_route_definition(make("legal-parallel-tasks"))
            .await,
    );
    let cooperative_outcome = load_transaction_outcome(
        cooperative_ctx
            .add_route_definition(make("legal-parallel-cooperative"))
            .await,
    );

    assert_eq!(
        tasks_outcome,
        Ok(()),
        "a non-joining parallel split must load under Tasks"
    );
    assert_eq!(
        cooperative_outcome,
        Ok(()),
        "a non-joining parallel split must load under Cooperative"
    );
    assert_eq!(
        cooperative_outcome, tasks_outcome,
        "both host selections must yield the same typed load outcome"
    );

    tasks_ctx.stop().await.expect("stop tasks loader context");
    cooperative_ctx
        .stop()
        .await
        .expect("stop cooperative loader context");
}

/// sql-managed-join task 3.1: a `transactionMode=Managed` sql endpoint with
/// NO enclosing transacted block fails the registration-seam walk with the
/// named error, the rendered text carrying the REDACTED uri (the db_url
/// credential string absent) and the "requires an enclosing transacted"
/// guidance.
#[test]
fn managed_outside_a_block_fails_at_load_with_a_named_error() {
    use camel_api::transaction::TransactionError;

    let uri = "sql:select 1?db_url=postgres://u:p@h/db&transactionMode=Managed";
    let definition = RouteDefinition::new("direct:start", vec![BuilderStep::To(uri.into())])
        .with_route_id("managed-outside");

    let err = match crate::transacted_walk::walk_route_definition_transacted_blocks(
        &definition,
        &|_datasource: &str| -> Option<Arc<dyn camel_api::transaction::TransactionManager>> {
            None
        },
        &|_datasource: &str| -> Option<String> { None },
    ) {
        Ok(()) => panic!("a Managed sql endpoint outside a block must fail the walk"),
        Err(e) => e,
    };
    let rendered = err.to_string();
    match err {
        CamelError::Transaction(TransactionError::ManagedOutsideBlock { uri: named }) => {
            assert_eq!(
                named,
                camel_api::redact::redact_url(uri),
                "the offender uri must be the redacted form"
            );
            assert!(
                rendered.contains("requires an enclosing transacted"),
                "the rendered error must carry the guidance, got: {rendered}"
            );
            assert!(
                !rendered.contains("postgres://u:p@h/db"),
                "the credential string must be absent from the rendered error"
            );
        }
        other => panic!("expected ManagedOutsideBlock, got {other:?}"),
    }
}

/// Regression guard: an `Auto` sql endpoint outside a block still loads —
/// the outside-block scan is keyed on `transactionMode=Managed` alone.
#[test]
fn auto_step_outside_a_block_still_loads() {
    let definition = RouteDefinition::new(
        "direct:start",
        vec![BuilderStep::To("sql:select 1?datasource=pg".into())],
    )
    .with_route_id("auto-outside");

    assert!(
        crate::transacted_walk::walk_route_definition_transacted_blocks(
            &definition,
            &|_datasource: &str| -> Option<Arc<dyn camel_api::transaction::TransactionManager>> {
                None
            },
            &|_datasource: &str| -> Option<String> { None },
        )
        .is_ok(),
        "an Auto sql endpoint outside a block is not a Managed offence"
    );
}

/// A Managed sql step INSIDE a transacted block on the block datasource
/// loads: the outside-block scan skips block subtrees and the block walk
/// accepts a clean joined step (fake manager + postgres URL).
#[test]
fn managed_inside_a_block_loads() {
    let definition = RouteDefinition::new(
        "direct:start",
        vec![BuilderStep::Transacted {
            datasource: "pg".into(),
            steps: vec![BuilderStep::To(
                "sql:select 1?datasource=pg&transactionMode=Managed".into(),
            )],
        }],
    )
    .with_route_id("managed-inside");
    let registry = registry_with_pg();

    assert!(
        crate::transacted_walk::walk_route_definition_transacted_blocks(
            &definition,
            &|datasource: &str| registry.get(datasource),
            &|_datasource: &str| Some("postgres://localhost/pg".to_string()),
        )
        .is_ok(),
        "a Managed sql step inside a block on the block datasource must load"
    );
}

/// The outside scan SKIPS block subtrees: a block wrapping a Managed step
/// plus a Managed step OUTSIDE the block reports the OUTSIDE step's uri.
/// The two offenders carry DISTINCT statement texts so the redacted offender
/// uri (query dropped) is unambiguous.
#[test]
fn managed_step_inside_block_is_skipped_by_the_outside_scan() {
    use camel_api::transaction::TransactionError;

    let outside_uri =
        "sql:insert into audit values (1)?datasource=pg&transactionMode=Managed".to_string();
    let definition = RouteDefinition::new(
        "direct:start",
        vec![
            BuilderStep::Transacted {
                datasource: "pg".into(),
                steps: vec![BuilderStep::To(
                    "sql:select 1?datasource=pg&transactionMode=Managed".into(),
                )],
            },
            BuilderStep::To(outside_uri.clone()),
        ],
    )
    .with_route_id("managed-partial");
    let registry = registry_with_pg();

    let err = match crate::transacted_walk::walk_route_definition_transacted_blocks(
        &definition,
        &|datasource: &str| registry.get(datasource),
        &|_datasource: &str| Some("postgres://localhost/pg".to_string()),
    ) {
        Ok(()) => panic!("a Managed step outside the block must fail the walk"),
        Err(e) => e,
    };
    match err {
        CamelError::Transaction(TransactionError::ManagedOutsideBlock { uri: named }) => {
            assert_eq!(
                named,
                camel_api::redact::redact_url(&outside_uri),
                "the scan must name the OUTSIDE step, not the block-wrapped one"
            );
        }
        other => panic!("expected ManagedOutsideBlock, got {other:?}"),
    }
}

/// An `Auto` sql step inside a block is NOT a joined step, so the
/// joined-step statement guards do not apply: transaction-control text in
/// an unjoined in-block step still loads.
#[test]
fn auto_step_in_block_control_sql_allowed() {
    let definition = RouteDefinition::new(
        "direct:start",
        vec![BuilderStep::Transacted {
            datasource: "pg".into(),
            steps: vec![BuilderStep::To("sql:select 1; COMMIT?datasource=pg".into())],
        }],
    )
    .with_route_id("auto-in-block");
    let registry = registry_with_pg();

    assert!(
        crate::transacted_walk::walk_route_definition_transacted_blocks(
            &definition,
            &|datasource: &str| registry.get(datasource),
            &|_datasource: &str| Some("postgres://localhost/pg".to_string()),
        )
        .is_ok(),
        "an Auto in-block sql step is exempt from the joined-step statement guards"
    );
}

#[tokio::test]
async fn apply_runtime_lifecycle_start_recovery_error_path() {
    let execution = ConfigurableExecutionPort::with_start_and_resume_failure();
    let err = apply_runtime_lifecycle(&execution, "r1", &RouteLifecycleCommand::Start, None)
        .await
        .expect_err("must fail");
    assert!(
        err.to_string()
            .contains("runtime execution recovery failed for Start")
    );
}

#[tokio::test]
async fn apply_runtime_lifecycle_suspend_recovery_paths() {
    let ok_after_retry = ConfigurableExecutionPort::with_suspend_failure_once();
    apply_runtime_lifecycle(&ok_after_retry, "r1", &RouteLifecycleCommand::Suspend, None)
        .await
        .expect("second suspend attempt should succeed");

    let fail_retry = ConfigurableExecutionPort::with_suspend_failure_once_and_retry();
    let err = apply_runtime_lifecycle(&fail_retry, "r1", &RouteLifecycleCommand::Suspend, None)
        .await
        .expect_err("retry failure expected");
    assert!(err.to_string().contains("retry_error"));
}

#[tokio::test]
async fn apply_runtime_lifecycle_resume_recovery_error_path() {
    let execution = ConfigurableExecutionPort::with_start_and_resume_failure();
    let err = apply_runtime_lifecycle(&execution, "r1", &RouteLifecycleCommand::Resume, None)
        .await
        .expect_err("must fail");
    assert!(
        err.to_string()
            .contains("runtime execution recovery failed for Resume")
    );
}

#[tokio::test]
async fn remove_runtime_route_with_recovery_paths() {
    let execution = ConfigurableExecutionPort::with_remove_requires_stop();
    remove_runtime_route_with_recovery(&execution, "r1")
        .await
        .expect("remove after stop should succeed");
    assert_eq!(*execution.stop_called.lock().unwrap(), 1);

    let fail_retry = ConfigurableExecutionPort::with_remove_requires_stop_and_retry_failure();
    let err = remove_runtime_route_with_recovery(&fail_retry, "r2")
        .await
        .expect_err("retry remove should fail");
    assert!(err.to_string().contains("retry_remove_error"));
}

/// Projection store that ALWAYS fails `upsert_status`. Used to test that
/// `upsert_projection_with_reconciliation` returning `Err` (both primary +
/// retry failed) is propagated, not swallowed.
#[derive(Clone)]
struct FailingProjectionStore;

#[async_trait]
impl ProjectionStorePort for FailingProjectionStore {
    async fn upsert_status(&self, _status: RouteStatusProjection) -> Result<(), DomainError> {
        Err(DomainError::InvalidState("projection failure".into()))
    }

    async fn get_status(
        &self,
        _route_id: &str,
    ) -> Result<Option<RouteStatusProjection>, DomainError> {
        Ok(None)
    }

    async fn list_statuses(&self) -> Result<Vec<RouteStatusProjection>, DomainError> {
        Ok(vec![])
    }

    async fn remove_status(&self, _route_id: &str) -> Result<(), DomainError> {
        Ok(())
    }
}

#[tokio::test]
async fn projection_error_on_start_phase1_is_not_swallowed() {
    // Register route using a working projection store first
    let working_repo: Arc<dyn RouteRepositoryPort> = Arc::new(InMemoryTestRepo::default());
    let working_projections: Arc<dyn ProjectionStorePort> =
        Arc::new(InMemoryTestProjectionStore::default());
    let events: Arc<dyn EventPublisherPort> = Arc::new(InMemoryTestEventPublisher::default());
    let working_deps = CommandDeps {
        repo: working_repo.clone(),
        projections: working_projections,
        events: events.clone(),
        uow: None,
        execution: None,
        health_registry: None,
        transaction_registry: empty_transaction_registry(),
        datasource_catalog: None,
    };
    let def = RouteDefinition::new("timer:test", vec![]).with_route_id("route-proj-fail-p1");
    handle_register_internal(&working_deps, def).await.unwrap();

    // Now recreate deps with a failing projection store for the start command.
    // Use the same repo (shared Arc) so the route aggregate is visible,
    // but swap in the FailingProjectionStore that fails on the first upsert.
    let fail_projections: Arc<dyn ProjectionStorePort> = Arc::new(FailingProjectionStore);
    let fail_deps = CommandDeps {
        repo: working_repo,
        projections: fail_projections,
        events,
        uow: None,
        execution: None,
        health_registry: None,
        transaction_registry: empty_transaction_registry(),
        datasource_catalog: None,
    };

    // Start the route — projection error should propagate, not be swallowed
    let err = execute_command(
        &fail_deps,
        RuntimeCommand::StartRoute {
            route_id: "route-proj-fail-p1".to_string(),
            command_id: "test".to_string(),
            causation_id: None,
        },
    )
    .await
    .unwrap_err();
    assert!(
        err.to_string().contains("projection failure"),
        "expected projection failure, got: {err}"
    );
}

// --- Two-phase Start integration tests ---

#[tokio::test]
async fn two_phase_start_happy_path() {
    let execution = Arc::new(TrackingExecutionPort::new());
    let repo: Arc<dyn RouteRepositoryPort> = Arc::new(InMemoryTestRepo::default());
    let projections: Arc<dyn ProjectionStorePort> =
        Arc::new(InMemoryTestProjectionStore::default());
    let events: Arc<dyn EventPublisherPort> = Arc::new(InMemoryTestEventPublisher::default());
    let deps = CommandDeps {
        repo: repo.clone(),
        projections,
        events,
        uow: None,
        execution: Some(execution),
        health_registry: None,
        transaction_registry: empty_transaction_registry(),
        datasource_catalog: None,
    };

    // Register a route
    let def = RouteDefinition::new("timer:test", vec![]).with_route_id("route-start-happy");
    handle_register_internal(&deps, def).await.unwrap();

    // Start the route
    let result = execute_command(
        &deps,
        RuntimeCommand::StartRoute {
            route_id: "route-start-happy".to_string(),
            command_id: "test".to_string(),
            causation_id: None,
        },
    )
    .await
    .unwrap();
    assert!(
        matches!(result, RuntimeCommandResult::RouteStateChanged { status, .. } if status == "Started")
    );

    // Verify stored aggregate is in Started state
    let aggregate = deps.repo.load("route-start-happy").await.unwrap().unwrap();
    assert_eq!(*aggregate.state(), RouteRuntimeState::Started);
}

#[tokio::test]
async fn two_phase_start_compensation_on_runtime_failure() {
    let execution = Arc::new(ConfigurableExecutionPort::default());
    *execution.fail_resume.lock().unwrap() = true;
    *execution.fail_start.lock().unwrap() = true;
    let repo: Arc<dyn RouteRepositoryPort> = Arc::new(InMemoryTestRepo::default());
    let projections: Arc<dyn ProjectionStorePort> =
        Arc::new(InMemoryTestProjectionStore::default());
    let events: Arc<dyn EventPublisherPort> = Arc::new(InMemoryTestEventPublisher::default());
    let deps = CommandDeps {
        repo: repo.clone(),
        projections,
        events,
        uow: None,
        execution: Some(execution),
        health_registry: None,
        transaction_registry: empty_transaction_registry(),
        datasource_catalog: None,
    };

    // Register a route
    let def = RouteDefinition::new("timer:test", vec![]).with_route_id("route-start-fail");
    handle_register_internal(&deps, def).await.unwrap();

    // Start should fail at runtime
    let err = execute_command(
        &deps,
        RuntimeCommand::StartRoute {
            route_id: "route-start-fail".to_string(),
            command_id: "test".to_string(),
            causation_id: None,
        },
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("start failed"));

    // Verify stored aggregate is in Failed state (compensation)
    let aggregate = deps.repo.load("route-start-fail").await.unwrap().unwrap();
    assert!(matches!(aggregate.state(), RouteRuntimeState::Failed(_)));
}

#[tokio::test]
async fn two_phase_start_idempotent_re_start() {
    let execution = Arc::new(TrackingExecutionPort::new());
    let repo: Arc<dyn RouteRepositoryPort> = Arc::new(InMemoryTestRepo::default());
    let projections: Arc<dyn ProjectionStorePort> =
        Arc::new(InMemoryTestProjectionStore::default());
    let events: Arc<dyn EventPublisherPort> = Arc::new(InMemoryTestEventPublisher::default());
    let deps = CommandDeps {
        repo: repo.clone(),
        projections,
        events,
        uow: None,
        execution: Some(execution),
        health_registry: None,
        transaction_registry: empty_transaction_registry(),
        datasource_catalog: None,
    };

    // Register a route
    let def = RouteDefinition::new("timer:test", vec![]).with_route_id("route-start-re");
    handle_register_internal(&deps, def).await.unwrap();

    // Start the route (first time)
    execute_command(
        &deps,
        RuntimeCommand::StartRoute {
            route_id: "route-start-re".to_string(),
            command_id: "test".to_string(),
            causation_id: None,
        },
    )
    .await
    .unwrap();

    // Re-start should fail with state-specific error
    let err = execute_command(
        &deps,
        RuntimeCommand::StartRoute {
            route_id: "route-start-re".to_string(),
            command_id: "test".to_string(),
            causation_id: None,
        },
    )
    .await
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("is in Started state, cannot start")
    );

    // Verify aggregate stays in Started state
    let aggregate = deps.repo.load("route-start-re").await.unwrap().unwrap();
    assert_eq!(*aggregate.state(), RouteRuntimeState::Started);
}

#[tokio::test]
async fn handle_register_compensates_to_failed_on_runtime_failure() {
    let execution = Arc::new(ConfigurableExecutionPort::with_register_failure());
    let repo: Arc<dyn RouteRepositoryPort> = Arc::new(InMemoryTestRepo::default());
    let projections: Arc<dyn ProjectionStorePort> =
        Arc::new(InMemoryTestProjectionStore::default());
    let events: Arc<dyn EventPublisherPort> = Arc::new(InMemoryTestEventPublisher::default());
    let deps = CommandDeps {
        repo: repo.clone(),
        projections,
        events,
        uow: None,
        execution: Some(execution),
        health_registry: None,
        transaction_registry: empty_transaction_registry(),
        datasource_catalog: None,
    };

    use camel_api::runtime::{CanonicalRouteSpec, CanonicalStepSpec};

    let spec = CanonicalRouteSpec {
        route_id: "route-reg-fail".into(),
        from: "timer:test".into(),
        steps: vec![CanonicalStepSpec::Stop],
        circuit_breaker: None,
        auto_startup: None,
        startup_order: None,
        concurrency: None,
        version: camel_api::runtime::CANONICAL_CONTRACT_VERSION,
    };

    let result = execute_command(
        &deps,
        RuntimeCommand::RegisterRoute {
            spec,
            command_id: "test".to_string(),
            causation_id: None,
        },
    )
    .await;

    assert!(result.is_err());

    // Verify stored aggregate is in Failed state (compensation), NOT Registered
    let aggregate = deps.repo.load("route-reg-fail").await.unwrap().unwrap();
    assert!(matches!(aggregate.state(), RouteRuntimeState::Failed(_)));
}

/// rc-uqwy2: a registration failure must surface exactly one contextual
/// prefix — `runtime registration failed for route '<id>': <original cause>`
/// — with no `invalid state:` duplication.
#[tokio::test]
async fn registration_failure_has_no_duplicated_prefix() {
    let execution = Arc::new(ConfigurableExecutionPort::with_register_component_not_found());
    let repo: Arc<dyn RouteRepositoryPort> = Arc::new(InMemoryTestRepo::default());
    let projections: Arc<dyn ProjectionStorePort> =
        Arc::new(InMemoryTestProjectionStore::default());
    let events: Arc<dyn EventPublisherPort> = Arc::new(InMemoryTestEventPublisher::default());
    let deps = CommandDeps {
        repo: repo.clone(),
        projections,
        events,
        uow: None,
        execution: Some(execution),
        health_registry: None,
        transaction_registry: empty_transaction_registry(),
        datasource_catalog: None,
    };

    use camel_api::runtime::{CanonicalRouteSpec, CanonicalStepSpec};

    let spec = CanonicalRouteSpec {
        route_id: "route-reg-prefix".into(),
        from: "timer:test".into(),
        steps: vec![CanonicalStepSpec::Stop],
        circuit_breaker: None,
        auto_startup: None,
        startup_order: None,
        concurrency: None,
        version: camel_api::runtime::CANONICAL_CONTRACT_VERSION,
    };

    let result = execute_command(
        &deps,
        RuntimeCommand::RegisterRoute {
            spec,
            command_id: "test-prefix".to_string(),
            causation_id: None,
        },
    )
    .await;

    let err = result.expect_err("a failing runtime registration must surface an error");
    let CamelError::RouteError(message) = err else {
        panic!("expected CamelError::RouteError");
    };
    assert_eq!(
        message
            .matches("runtime registration failed for route")
            .count(),
        1,
        "exactly one contextual prefix, got: {message}"
    );
    assert!(
        !message.contains("invalid state:"),
        "no spurious 'invalid state:' prefix may leak into the surfaced error, got: {message}"
    );
}

/// rc-uqwy2: the original cause text must survive the command-layer wrap.
#[tokio::test]
async fn registration_error_keeps_the_original_cause() {
    let execution = Arc::new(ConfigurableExecutionPort::with_register_component_not_found());
    let repo: Arc<dyn RouteRepositoryPort> = Arc::new(InMemoryTestRepo::default());
    let projections: Arc<dyn ProjectionStorePort> =
        Arc::new(InMemoryTestProjectionStore::default());
    let events: Arc<dyn EventPublisherPort> = Arc::new(InMemoryTestEventPublisher::default());
    let deps = CommandDeps {
        repo: repo.clone(),
        projections,
        events,
        uow: None,
        execution: Some(execution),
        health_registry: None,
        transaction_registry: empty_transaction_registry(),
        datasource_catalog: None,
    };

    use camel_api::runtime::{CanonicalRouteSpec, CanonicalStepSpec};

    let spec = CanonicalRouteSpec {
        route_id: "route-reg-cause".into(),
        from: "timer:test".into(),
        steps: vec![CanonicalStepSpec::Stop],
        circuit_breaker: None,
        auto_startup: None,
        startup_order: None,
        concurrency: None,
        version: camel_api::runtime::CANONICAL_CONTRACT_VERSION,
    };

    let result = execute_command(
        &deps,
        RuntimeCommand::RegisterRoute {
            spec,
            command_id: "test-cause".to_string(),
            causation_id: None,
        },
    )
    .await;

    let err = result.expect_err("a failing runtime registration must surface an error");
    let CamelError::RouteError(message) = err else {
        panic!("expected CamelError::RouteError");
    };
    assert!(
        message.contains("Component not found: mock"),
        "the original cause must remain in the surfaced message, got: {message}"
    );
}

// --- H8 boot reconciler tests ---

/// Helper: persist an aggregate in any state (with projection) to simulate
/// a crash-leftover persisted state.
async fn seed_route(deps: &CommandDeps, route_id: &str, state: RouteRuntimeState, version: u64) {
    let aggregate = RouteRuntimeAggregate::from_snapshot(route_id, state, version);
    deps.repo.save(aggregate.clone()).await.unwrap();
    deps.projections
        .upsert_status(project_from_aggregate(&aggregate))
        .await
        .unwrap();
}

#[tokio::test]
async fn boot_reconciler_fails_stale_starting_route() {
    let deps = build_test_deps_no_execution();
    seed_route(
        &deps,
        "route-stale-starting",
        RouteRuntimeState::Starting,
        1,
    )
    .await;

    reconcile_transient_states(&deps).await.unwrap();

    let reloaded = deps
        .repo
        .load("route-stale-starting")
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(reloaded.state(), RouteRuntimeState::Failed(_)));
    let proj = deps
        .projections
        .get_status("route-stale-starting")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(proj.status, "Failed");
}

#[tokio::test]
async fn boot_reconciler_fails_stale_stopping_route() {
    let deps = build_test_deps_no_execution();
    seed_route(
        &deps,
        "route-stale-stopping",
        RouteRuntimeState::Stopping,
        1,
    )
    .await;

    reconcile_transient_states(&deps).await.unwrap();

    let reloaded = deps
        .repo
        .load("route-stale-stopping")
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(reloaded.state(), RouteRuntimeState::Failed(_)));
    let proj = deps
        .projections
        .get_status("route-stale-stopping")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(proj.status, "Failed");
}

#[tokio::test]
async fn boot_reconciler_leaves_stable_states_untouched() {
    let deps = build_test_deps_no_execution();

    // Seed one route in each stable (non-transient) state.
    let stable_routes: Vec<(&str, RouteRuntimeState, u64)> = vec![
        ("route-stable-registered", RouteRuntimeState::Registered, 0),
        ("route-stable-started", RouteRuntimeState::Started, 2),
        ("route-stable-stopped", RouteRuntimeState::Stopped, 2),
        ("route-stable-suspended", RouteRuntimeState::Suspended, 2),
        (
            "route-stable-failed",
            RouteRuntimeState::Failed("preexisting".to_string()),
            1,
        ),
    ];
    for (id, state, version) in &stable_routes {
        seed_route(&deps, id, state.clone(), *version).await;
    }

    reconcile_transient_states(&deps).await.unwrap();

    for (id, expected_state, expected_version) in &stable_routes {
        let reloaded = deps.repo.load(id).await.unwrap().unwrap();
        assert_eq!(reloaded.state(), expected_state, "state changed for {id}");
        assert_eq!(
            reloaded.version(),
            *expected_version,
            "version changed for {id}"
        );
    }
}

// --- rc-slvd: Phase 2a supersede tolerance (watcher's FailRoute racing the
// confirm-start persist) ---

/// UoW fake backed by the SAME shared in-memory repo as `deps.repo`, so the
/// Phase 2a confirm persist genuinely version-conflicts when the execution
/// fake has meanwhile mutated the shared backing store.
#[derive(Clone)]
struct SharedRepoUow {
    repo: InMemoryTestRepo,
}

#[async_trait]
impl RuntimeUnitOfWorkPort for SharedRepoUow {
    async fn persist_upsert(
        &self,
        aggregate: RouteRuntimeAggregate,
        expected_version: Option<u64>,
        _projection: RouteStatusProjection,
        _events: &[RuntimeEvent],
    ) -> Result<(), DomainError> {
        match expected_version {
            Some(expected) => self.repo.save_if_version(aggregate, expected).await,
            None => self.repo.save(aggregate).await,
        }
    }

    async fn persist_delete(
        &self,
        _route_id: &str,
        _events: &[RuntimeEvent],
    ) -> Result<(), DomainError> {
        Ok(())
    }

    async fn recover_from_journal(&self) -> Result<(), DomainError> {
        Ok(())
    }
}

/// Execution-port fake whose `start_route()` mutates the SHARED backing
/// repo DURING Phase 2 — after Phase 1's Starting@V+1 persist, before
/// returning Ok — playing the detached failure watcher racing the
/// confirm-start persist.
///
/// - supersede mode: applies `fail("watcher")` → Failed@V+2.
/// - non-Failed mode: chains `fail("watcher")` then Stop
///   (Failed@V+2 → Stopped@V+3; Stop is invalid straight from Starting,
///   hence the fail-first chain).
struct Phase2aMutationExecution {
    repo: InMemoryTestRepo,
    fail_then_stop: bool,
}

#[async_trait]
impl RuntimeExecutionPort for Phase2aMutationExecution {
    async fn register_route(&self, _definition: RouteDefinition) -> Result<(), DomainError> {
        Ok(())
    }

    async fn start_route(&self, route_id: &str) -> Result<(), DomainError> {
        let mut aggregate = self
            .repo
            .load(route_id)
            .await?
            .expect("route must be at Starting after Phase 1");
        aggregate.fail("watcher".to_string());
        self.repo.save(aggregate.clone()).await?;
        if self.fail_then_stop {
            aggregate.apply_command(RouteLifecycleCommand::Stop)?;
            self.repo.save(aggregate).await?;
        }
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

    async fn resume_route(&self, route_id: &str) -> Result<(), DomainError> {
        // rc-slvd: same shared-repo mutation as start_route, applied during
        // Resume's side-effect window — the watcher's FailRoute commits
        // Failed before the resume's own confirm persist.
        let mut aggregate = self
            .repo
            .load(route_id)
            .await?
            .expect("route must be suspended for the resume");
        aggregate.fail("watcher".to_string());
        self.repo.save(aggregate.clone()).await?;
        if self.fail_then_stop {
            aggregate.apply_command(RouteLifecycleCommand::Stop)?;
            self.repo.save(aggregate).await?;
        }
        Ok(())
    }

    async fn reload_route(&self, _route_id: &str) -> Result<(), DomainError> {
        Ok(())
    }

    async fn remove_route(&self, _route_id: &str) -> Result<(), DomainError> {
        Ok(())
    }

    async fn in_flight_count(&self, route_id: &str) -> Result<InFlightCountResult, DomainError> {
        Ok(InFlightCountResult::RouteNotFound {
            route_id: route_id.to_string(),
        })
    }
}

/// Shared setup for the four phase2a tests: deps with the mutation fake as
/// execution port, an optional uow backed by the same shared repo, and the
/// route registered (Registered@0).
async fn build_phase2a_deps(
    with_uow: bool,
    fail_then_stop: bool,
    route_id: &str,
) -> (CommandDeps, InMemoryTestRepo) {
    let repo = InMemoryTestRepo::default();
    let execution: Arc<dyn RuntimeExecutionPort> = Arc::new(Phase2aMutationExecution {
        repo: repo.clone(),
        fail_then_stop,
    });
    let deps = CommandDeps {
        repo: Arc::new(repo.clone()),
        projections: Arc::new(InMemoryTestProjectionStore::default()),
        events: Arc::new(InMemoryTestEventPublisher::default()),
        uow: with_uow.then(|| Arc::new(SharedRepoUow { repo: repo.clone() }) as _),
        execution: Some(execution),
        health_registry: None,
        transaction_registry: empty_transaction_registry(),
        datasource_catalog: None,
    };
    let def = RouteDefinition::new("timer:test", vec![]).with_route_id(route_id);
    handle_register_internal(&deps, def).await.unwrap();
    (deps, repo)
}

#[tokio::test]
async fn phase2a_uow_supersede_failed_returns_ok() {
    let (deps, repo) = build_phase2a_deps(true, false, "p2a-uow-super").await;

    let result = execute_command(
        &deps,
        RuntimeCommand::StartRoute {
            route_id: "p2a-uow-super".to_string(),
            command_id: "p2a-cmd".to_string(),
            causation_id: None,
        },
    )
    .await;

    match result {
        Ok(RuntimeCommandResult::RouteStateChanged { status, .. }) => {
            assert_eq!(status, "Failed");
        }
        other => panic!("watcher's terminal Failed must supersede the start: {other:?}"),
    }

    let reloaded = repo.load("p2a-uow-super").await.unwrap().unwrap();
    assert!(
        matches!(reloaded.state(), RouteRuntimeState::Failed(_)),
        "repo must be durably Failed, got {:?}",
        reloaded.state()
    );
}

#[tokio::test]
async fn phase2a_repo_supersede_failed_returns_ok() {
    let (deps, repo) = build_phase2a_deps(false, false, "p2a-repo-super").await;

    let result = execute_command(
        &deps,
        RuntimeCommand::StartRoute {
            route_id: "p2a-repo-super".to_string(),
            command_id: "p2a-cmd".to_string(),
            causation_id: None,
        },
    )
    .await;

    match result {
        Ok(RuntimeCommandResult::RouteStateChanged { status, .. }) => {
            assert_eq!(status, "Failed");
        }
        other => panic!("watcher's terminal Failed must supersede the start: {other:?}"),
    }

    let reloaded = repo.load("p2a-repo-super").await.unwrap().unwrap();
    assert!(
        matches!(reloaded.state(), RouteRuntimeState::Failed(_)),
        "repo must be durably Failed, got {:?}",
        reloaded.state()
    );
}

#[tokio::test]
async fn phase2a_uow_non_failed_conflict_returns_err() {
    let (deps, repo) = build_phase2a_deps(true, true, "p2a-uow-conflict").await;

    let err = execute_command(
        &deps,
        RuntimeCommand::StartRoute {
            route_id: "p2a-uow-conflict".to_string(),
            command_id: "p2a-cmd".to_string(),
            causation_id: None,
        },
    )
    .await
    .expect_err("non-Failed conflicts must propagate unchanged");

    assert!(
        err.to_string().contains("optimistic lock conflict"),
        "expected the version-conflict error, got: {err}"
    );

    // The discriminator is terminal-Failed ONLY: re-loaded Stopped is not
    // superseded.
    let reloaded = repo.load("p2a-uow-conflict").await.unwrap().unwrap();
    assert_eq!(*reloaded.state(), RouteRuntimeState::Stopped);
}

#[tokio::test]
async fn phase2a_repo_non_failed_conflict_returns_err() {
    let (deps, repo) = build_phase2a_deps(false, true, "p2a-repo-conflict").await;

    let err = execute_command(
        &deps,
        RuntimeCommand::StartRoute {
            route_id: "p2a-repo-conflict".to_string(),
            command_id: "p2a-cmd".to_string(),
            causation_id: None,
        },
    )
    .await
    .expect_err("non-Failed conflicts must propagate unchanged");

    assert!(
        err.to_string().contains("optimistic lock conflict"),
        "expected the version-conflict error, got: {err}"
    );

    let reloaded = repo.load("p2a-repo-conflict").await.unwrap().unwrap();
    assert_eq!(*reloaded.state(), RouteRuntimeState::Stopped);
}

/// Shared setup for the resume-supersede tests: deps with NO execution
/// port (pure state machine) drive the route registered → started →
/// suspended; the mutation fake is swapped in for the resume only, so its
/// resume_route commits Failed DURING Resume's side-effect window.
async fn build_phase2_resume_deps(
    with_uow: bool,
    fail_then_stop: bool,
    route_id: &str,
) -> (CommandDeps, InMemoryTestRepo) {
    let repo = InMemoryTestRepo::default();
    let mut deps = CommandDeps {
        repo: Arc::new(repo.clone()),
        projections: Arc::new(InMemoryTestProjectionStore::default()),
        events: Arc::new(InMemoryTestEventPublisher::default()),
        uow: with_uow.then(|| Arc::new(SharedRepoUow { repo: repo.clone() }) as _),
        execution: None,
        health_registry: None,
        transaction_registry: empty_transaction_registry(),
        datasource_catalog: None,
    };
    let def = RouteDefinition::new("timer:test", vec![]).with_route_id(route_id);
    handle_register_internal(&deps, def).await.unwrap();

    for cmd in [
        RuntimeCommand::StartRoute {
            route_id: route_id.to_string(),
            command_id: format!("{route_id}-start"),
            causation_id: None,
        },
        RuntimeCommand::SuspendRoute {
            route_id: route_id.to_string(),
            command_id: format!("{route_id}-suspend"),
            causation_id: None,
        },
    ] {
        execute_command(&deps, cmd).await.unwrap();
    }

    deps.execution = Some(Arc::new(Phase2aMutationExecution {
        repo: repo.clone(),
        fail_then_stop,
    }));
    (deps, repo)
}

#[tokio::test]
async fn phase2_resume_supersede_failed_returns_ok() {
    // rc-slvd task 2.1: the watcher's FailRoute commits DURING Resume's
    // side-effect window (Failed@V+2 conflicting the confirm persist) —
    // the resume must recognize the terminal-Failed supersede and return
    // Ok, not the conflict.
    let (deps, repo) = build_phase2_resume_deps(true, false, "p2-resume-super").await;

    let result = execute_command(
        &deps,
        RuntimeCommand::ResumeRoute {
            route_id: "p2-resume-super".to_string(),
            command_id: "p2-cmd".to_string(),
            causation_id: None,
        },
    )
    .await;

    match result {
        Ok(RuntimeCommandResult::RouteStateChanged { status, .. }) => {
            assert_eq!(status, "Failed");
        }
        other => panic!("watcher's terminal Failed must supersede the resume: {other:?}"),
    }

    let reloaded = repo.load("p2-resume-super").await.unwrap().unwrap();
    assert!(
        matches!(reloaded.state(), RouteRuntimeState::Failed(_)),
        "repo must be durably Failed, got {:?}",
        reloaded.state()
    );
}

#[tokio::test]
async fn phase2_resume_non_failed_conflict_returns_err() {
    // Cheap non-Failed twin: the fake chains fail→Stop during the resume
    // side-effect window, so the reload shows Stopped — the conflict
    // propagates unchanged (the discriminator is terminal-Failed ONLY).
    let (deps, repo) = build_phase2_resume_deps(false, true, "p2-resume-conflict").await;

    let err = execute_command(
        &deps,
        RuntimeCommand::ResumeRoute {
            route_id: "p2-resume-conflict".to_string(),
            command_id: "p2-cmd".to_string(),
            causation_id: None,
        },
    )
    .await
    .expect_err("non-Failed conflicts must propagate unchanged");

    assert!(
        err.to_string().contains("optimistic lock conflict"),
        "expected the version-conflict error, got: {err}"
    );

    let reloaded = repo.load("p2-resume-conflict").await.unwrap().unwrap();
    assert_eq!(*reloaded.state(), RouteRuntimeState::Stopped);
}
