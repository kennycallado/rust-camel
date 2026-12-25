use crate::config::{
    CacheRepoConfig, CamelConfig, IdempotentRepoConfig, KubernetesPlatformCamelConfig, PayloadMode,
    PlatformCamelConfig, parse_byte_size,
};
#[cfg(feature = "otel")]
use crate::config::{OtelProtocol, OtelSampler};
use crate::discovery::discover_routes_with_threshold;
use async_trait::async_trait;
use camel_api::cache::CacheRepository;
use camel_api::{
    CamelError, ComponentMetrics, HealthReport, HealthSource, HealthStatus, HostCapability,
    HostRequirements, PlatformService as PlatformServiceTrait, ServiceHealth, ServiceStatus,
};
use camel_core::CamelContext;
use camel_core::OutputFormat;
use camel_core::TracerConfig;
use camel_core::health_registry::HealthCheckRegistry;
use camel_core::route::RouteDefinition;
#[cfg(feature = "otel")]
use camel_otel::{
    OtelConfig, OtelProtocol as OtelProtocolOtel, OtelSampler as OtelSamplerOtel, OtelService,
};
use camel_redis_repo::{
    RedisCacheRepository, RedisEndpointConfig, RedisIdempotentRepository, RedisPayloadStore,
    TopologyKind,
};
use std::sync::Arc;
use std::sync::atomic::AtomicU8;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use tracing::warn;
use tracing_subscriber::Layer;
use tracing_subscriber::filter::filter_fn;
use tracing_subscriber::fmt::format::FmtSpan;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

type HealthState = Arc<Mutex<Vec<(String, Arc<AtomicU8>)>>>;

const LIFECYCLE_FAILED_MESSAGE: &str = "service lifecycle state: Failed";

fn lifecycle_service_status(raw: u8) -> ServiceStatus {
    match raw {
        1 => ServiceStatus::Started,
        0 => ServiceStatus::Stopped,
        _ => ServiceStatus::Failed,
    }
}

fn lifecycle_service_health(name: &str, status: ServiceStatus) -> ServiceHealth {
    ServiceHealth {
        name: name.to_string(),
        status,
        message: if matches!(status, ServiceStatus::Failed) {
            Some(LIFECYCLE_FAILED_MESSAGE.to_string())
        } else {
            None
        },
    }
}

struct ContextHealthSource {
    health_registry: Arc<HealthCheckRegistry>,
    services: HealthState,
}

impl ContextHealthSource {
    async fn evaluate_readiness(&self) -> HealthReport {
        let lifecycle: Vec<(String, u8)> = {
            let guard = self.services.lock().await;
            guard
                .iter()
                .map(|(name, state)| (name.clone(), state.load(Ordering::SeqCst)))
                .collect()
        };
        // Derive the short-circuit from the same snapshot that is reported, so a
        // concurrent Failed→Started transition cannot yield an Unhealthy report
        // that names no offender.
        let has_failed = lifecycle.iter().any(|(_, raw)| *raw == 2);

        // Precedence preserved from `readiness()`: a failed lifecycle entry
        // short-circuits before the registry is consulted.
        let mut report = if has_failed {
            HealthReport {
                status: HealthStatus::Unhealthy,
                ..Default::default()
            }
        } else {
            self.health_registry.check_all().await
        };

        for (name, raw) in lifecycle {
            let svc_health = lifecycle_service_health(&name, lifecycle_service_status(raw));
            report.services.push(svc_health);
        }
        report
    }
}

#[async_trait]
impl HealthSource for ContextHealthSource {
    async fn liveness(&self) -> HealthStatus {
        let guard = self.services.lock().await;
        let has_failed = guard.iter().any(|(_, s)| s.load(Ordering::SeqCst) == 2);
        if has_failed {
            HealthStatus::Unhealthy
        } else {
            HealthStatus::Healthy
        }
    }

    async fn readiness(&self) -> HealthStatus {
        self.evaluate_readiness().await.status
    }

    async fn readiness_report(&self) -> HealthReport {
        self.evaluate_readiness().await
    }

    async fn liveness_report(&self) -> HealthReport {
        let guard = self.services.lock().await;
        let mut status = HealthStatus::Healthy;
        let services: Vec<ServiceHealth> = guard
            .iter()
            .map(|(name, state)| {
                let svc_health = lifecycle_service_health(
                    name,
                    lifecycle_service_status(state.load(Ordering::SeqCst)),
                );
                if matches!(svc_health.status, ServiceStatus::Failed) {
                    status = HealthStatus::Unhealthy;
                }
                svc_health
            })
            .collect();
        HealthReport {
            status,
            services,
            ..Default::default()
        }
    }

    async fn health_report(&self) -> HealthReport {
        let mut report = self.health_registry.check_all().await;
        let mut worst = report.status;
        let guard = self.services.lock().await;
        for (name, state) in guard.iter() {
            let svc_status = match state.load(Ordering::SeqCst) {
                1 => ServiceStatus::Started,
                0 => ServiceStatus::Stopped,
                _ => ServiceStatus::Failed,
            };
            let health = match svc_status {
                ServiceStatus::Started => HealthStatus::Healthy,
                ServiceStatus::Stopped => HealthStatus::Degraded,
                ServiceStatus::Failed => HealthStatus::Unhealthy,
                // Forward-safe fail-closed: an unknown future ServiceStatus keeps
                // the pod NotReady (no traffic) rather than guessing Degraded.
                _ => HealthStatus::Unhealthy,
            };
            if matches!(worst, HealthStatus::Healthy)
                && matches!(health, HealthStatus::Degraded | HealthStatus::Unhealthy)
            {
                worst = health;
            }
            if matches!(worst, HealthStatus::Degraded) && matches!(health, HealthStatus::Unhealthy)
            {
                worst = health;
            }
            report.services.push(ServiceHealth {
                name: name.clone(),
                status: svc_status,
                message: None,
            });
        }
        drop(guard);
        report.status = worst;
        report
    }

    async fn startup(&self) -> HealthStatus {
        HealthStatus::Healthy
    }
}

// (rc-vl1l) Registration-name resolution lives above the builders so the
// builder doc comments stay attached to their builders.
/// Resolve the effective cache registration name (rc-vl1l): the `name`
/// override when set, else the backend convention (`"persistent"` for redb,
/// `"redis"` for redis, `"memory"` for memory). The same value feeds BOTH the
/// repository constructor (it is a keyspace segment for the redis backend)
/// and the registry key, so the two can never disagree.
fn cache_repo_name(ccfg: &CacheRepoConfig) -> String {
    match ccfg.name.as_deref() {
        Some(name) => name.to_string(),
        None => match ccfg.backend.as_str() {
            "redb" => "persistent".to_string(),
            _ => ccfg.backend.clone(),
        },
    }
}

/// Resolve the effective idempotent registration name (rc-vl1l): the `name`
/// override when set, else the backend convention (`"redb"`/`"redis"`).
/// Same ctor-and-registry-key contract as [`cache_repo_name`].
fn idempotent_repo_name(icfg: &IdempotentRepoConfig) -> String {
    icfg.registry_name().to_string()
}

/// Build the redb-backed persistent cache repository from a validated
/// `CacheRepoConfig`. Re-parses the byte-size and duration fields with strict
/// error propagation — defense in depth for the (post-`validate()`) unreachable
/// failure paths, so a malformed value is never silently coerced.
async fn build_persistent_cache_repo(
    ccfg: &CacheRepoConfig,
    shutdown_token: CancellationToken,
) -> Result<camel_core::cache::RedbCacheRepository, CamelError> {
    let path: std::path::PathBuf = ccfg
        .path
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            CamelError::Config("cache_repo.path must be set when backend is \"redb\"".to_string())
        })?
        .into();

    let cache_size = ccfg
        .cache_size
        .as_deref()
        .ok_or_else(|| {
            CamelError::Config(
                "cache_repo.cache_size must be set when backend is \"redb\"".to_string(),
            )
        })
        .and_then(|s| parse_byte_size(s).map_err(CamelError::Config))?;

    let stale_retention = parse_stale_retention(ccfg)?;

    let sweep_interval = match ccfg.sweep_interval.as_deref() {
        None => std::time::Duration::from_secs(3600),
        Some(s) => {
            let parsed = humantime::parse_duration(s).map_err(|_| {
                CamelError::Config(format!("cache_repo.sweep_interval: invalid duration '{s}'"))
            })?;
            if parsed.is_zero() {
                return Err(CamelError::Config(
                    "cache_repo.sweep_interval must be positive (greater than zero)".to_string(),
                ));
            }
            parsed
        }
    };

    let max_entries = ccfg.max_entries.unwrap_or(1_000_000);

    camel_core::cache::RedbCacheRepository::new(
        &cache_repo_name(ccfg),
        path,
        stale_retention,
        Some(max_entries),
        cache_size,
        sweep_interval,
        shutdown_token,
    )
    .await
}

/// Build a component `RedisEndpointConfig` from the redis `cache_repo` fields.
///
/// `url` maps to a standalone endpoint through the component's own URI
/// parser; `sentinel_nodes` + `master_name` map to a sentinel topology whose
/// node entries carry the `redis://` prefix exactly as `redis-sentinel://`
/// URIs parse them. Sentinel credentials ride on the topology — the URI
/// dialect has no slot for them. Rejections mirror `CamelConfig::validate()`
/// (which deep-parses `url` with the same parser).
pub fn redis_endpoint_from_cache_repo(
    cfg: &CacheRepoConfig,
) -> Result<RedisEndpointConfig, CamelError> {
    redis_endpoint_from_fields(
        "cache_repo",
        cfg.url.as_deref(),
        cfg.sentinel_nodes.as_deref(),
        cfg.master_name.as_deref(),
        cfg.sentinel_username.as_deref(),
        cfg.sentinel_password.as_deref(),
        cfg.password.as_deref(),
        cfg.username.as_deref(),
        cfg.db,
    )
}

/// Same mapping as [`redis_endpoint_from_cache_repo`], for the redis
/// `idempotent_repo` fields (task 3.4). Shares the inner field-mapping so
/// cache and idempotent endpoints cannot drift.
pub fn redis_endpoint_from_idempotent_repo(
    cfg: &IdempotentRepoConfig,
) -> Result<RedisEndpointConfig, CamelError> {
    redis_endpoint_from_fields(
        "idempotent_repo",
        cfg.url.as_deref(),
        cfg.sentinel_nodes.as_deref(),
        cfg.master_name.as_deref(),
        cfg.sentinel_username.as_deref(),
        cfg.sentinel_password.as_deref(),
        cfg.password.as_deref(),
        cfg.username.as_deref(),
        cfg.db,
    )
}

/// Shared field-mapping core for redis endpoints. `field` is the config
/// path prefix ("cache_repo" / "idempotent_repo") so rejections name the
/// offending repository; both repo variants map through this core so their
/// endpoints cannot drift.
#[allow(clippy::too_many_arguments)] // flat field list mirrors the config surface
fn redis_endpoint_from_fields(
    field: &str,
    url: Option<&str>,
    sentinel_nodes: Option<&[String]>,
    master_name: Option<&str>,
    sentinel_username: Option<&str>,
    sentinel_password: Option<&str>,
    password: Option<&str>,
    username: Option<&str>,
    db: Option<u16>,
) -> Result<RedisEndpointConfig, CamelError> {
    if let Some(url) = url {
        if sentinel_nodes.is_some() {
            return Err(CamelError::Config(format!(
                "{field}.url: url and sentinel_nodes are mutually exclusive"
            )));
        }
        return RedisEndpointConfig::from_uri(url)
            .map_err(|e| CamelError::Config(format!("{field}.url: {e}")));
    }
    let nodes = sentinel_nodes.unwrap_or(&[]);
    if nodes.is_empty() || nodes.iter().any(|n| n.trim().is_empty()) {
        return Err(CamelError::Config(format!(
            "{field}.sentinel_nodes: sentinel node entries must be non-empty"
        )));
    }
    let master = master_name.unwrap_or("").trim();
    if master.is_empty() {
        return Err(CamelError::Config(format!(
            "{field}.master_name must be set when sentinel_nodes is set"
        )));
    }
    let joined = nodes.iter().map(|n| n.trim()).collect::<Vec<_>>().join(",");
    let uri = format!("redis-sentinel://{joined}/{master}");
    let mut endpoint = RedisEndpointConfig::from_uri(&uri)
        .map_err(|e| CamelError::Config(format!("{field}.sentinel_nodes: {e}")))?;
    if let TopologyKind::Sentinel(ref mut sentinel) = endpoint.topology_kind {
        sentinel.username = sentinel_username.map(str::to_string);
        sentinel.password = sentinel_password.map(str::to_string);
        // Data-node credentials ride the endpoint (not the sentinel
        // monitor config); validation already rejected them in url mode,
        // whose branch returns above.
        endpoint.password = password.map(str::to_string);
        endpoint.username = username.map(str::to_string);
        endpoint.db = db.unwrap_or(0);
    }
    Ok(endpoint)
}

/// Snapshot the `[observability.metrics].components` lever from the same
/// config the context itself snapshots, wrapping the shared late-bound
/// metrics handle in the facade the redis repositories emit through.
fn redis_repo_component_metrics(
    metrics: std::sync::Arc<dyn camel_api::MetricsCollector>,
    config: &CamelConfig,
) -> ComponentMetrics {
    ComponentMetrics::new(
        metrics,
        "redis",
        config.observability.metrics.component_enabled("redis"),
    )
}

/// Resolve the connection parameters shared by every redis cache-repo
/// construction path (plain connect and payload-store-paired connect):
/// registration name, endpoint, key prefix, and stale retention. One
/// resolver so the two paths cannot drift.
fn redis_cache_repo_params(
    ccfg: &CacheRepoConfig,
) -> Result<(String, RedisEndpointConfig, String, Duration), CamelError> {
    let endpoint = redis_endpoint_from_cache_repo(ccfg)?;
    let stale_retention = parse_stale_retention(ccfg)?;
    let key_prefix = ccfg
        .key_prefix
        .as_deref()
        .unwrap_or("camel:cache")
        .to_string();
    Ok((cache_repo_name(ccfg), endpoint, key_prefix, stale_retention))
}

/// Build the redis-backed cache repository from a validated `CacheRepoConfig`.
///
/// Mirrors the redb path: stale retention defaults to 7 days when unset and a
/// malformed duration is never silently coerced.
async fn build_redis_cache_repo(
    ccfg: &CacheRepoConfig,
    metrics: ComponentMetrics,
) -> Result<RedisCacheRepository, CamelError> {
    let (name, endpoint, key_prefix, stale_retention) = redis_cache_repo_params(ccfg)?;
    RedisCacheRepository::connect(&name, &endpoint, &key_prefix, stale_retention, metrics)
        .await
        .map_err(|e| CamelError::Config(format!("cache_repo: {e}")))
}

/// Parse `cache_repo.stale_retention` with the 7-day default. Shared by
/// the redb builder, the redis builder, and the payload-offload wrapper
/// so the decorator and its inner backend can never disagree on the
/// retention window.
fn parse_stale_retention(ccfg: &CacheRepoConfig) -> Result<Duration, CamelError> {
    match ccfg.stale_retention.as_deref() {
        None => Ok(Duration::from_secs(7 * 24 * 3600)),
        Some(s) => humantime::parse_duration(s).map_err(|_| {
            CamelError::Config(format!(
                "cache_repo.stale_retention: invalid duration '{s}'"
            ))
        }),
    }
}

/// Wrap a built cache backend with an
/// [`OffloadRepository`](camel_core::cache::OffloadRepository) when the
/// validated config selects an offload tier — `payload = "disk"` over a
/// [`DiskPayloadStore`](camel_core::cache::DiskPayloadStore), `payload =
/// "redis"` over the caller-supplied [`RedisPayloadStore`] — otherwise
/// return the bare backend unchanged.
///
/// The decorator is registered under the same name the bare backend used
/// ("persistent"/"redis"), so route references are payload-mode agnostic.
/// Per-tier startup WARN policy: the disk tier warns once, naming the
/// resolved payload directory (consumers that do not share it cannot read
/// offloaded entries); the redis tier shares the index's keyspace and
/// connection by construction, so there is no resource a consumer could
/// fail to share and no WARN is emitted. `redis_store` is required when
/// the config selects the redis tier; its absence is a config error.
fn wrap_payload_offload(
    ccfg: &CacheRepoConfig,
    backend: Arc<dyn CacheRepository>,
    shutdown_token: CancellationToken,
    mut redis_store: Option<RedisPayloadStore>,
) -> Result<Arc<dyn CacheRepository>, CamelError> {
    // Exhaustive by contract: PayloadMode is a closed 3-variant set.
    match ccfg.payload {
        None | Some(PayloadMode::Inline) => Ok(backend),
        Some(PayloadMode::Disk) => {
            // validate() guarantees a non-empty dir for this mode.
            let dir: std::path::PathBuf = ccfg
                .payload_dir
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    CamelError::Config(
                        "cache_repo.payload_dir must be set when payload = \"disk\"".to_string(),
                    )
                })?
                .into();
            let stale_retention = parse_stale_retention(ccfg)?;
            let (sweep_interval, payload_max_ttl) = ccfg.payload_durations();
            warn!(
                "cache_repo.payload = \"disk\": offloaded entries under '{}' are unreadable by consumers that do not share this directory",
                dir.display()
            );
            let store = Arc::new(camel_core::cache::DiskPayloadStore::new(
                dir,
                sweep_interval,
                shutdown_token,
            ));
            Ok(Arc::new(camel_core::cache::OffloadRepository::new(
                backend,
                store,
                stale_retention,
                sweep_interval,
                payload_max_ttl,
            )))
        }
        Some(PayloadMode::Redis) => {
            let store = Arc::new(redis_store.take().ok_or_else(|| {
                CamelError::Config(
                    "cache_repo.payload = \"redis\" requires the redis payload store".into(),
                )
            })?);
            let stale_retention = parse_stale_retention(ccfg)?;
            let (sweep_interval, payload_max_ttl) = ccfg.payload_durations();
            Ok(Arc::new(camel_core::cache::OffloadRepository::new(
                backend,
                store,
                stale_retention,
                sweep_interval,
                payload_max_ttl,
            )))
        }
    }
}

/// Host requirements declared by the Redis idempotent repository.
///
/// Claim expiry is server-side (`PX`), so the repository reads no host clock
/// (ADR-0105 decision 2); it needs shared state only.
fn redis_idempotent_requirements() -> HostRequirements {
    HostRequirements::of([HostCapability::SharedState])
}

/// Build the redis-backed idempotent repository from a validated
/// `IdempotentRepoConfig`. The key prefix defaults to `"camel:idem"`
/// (distinct from the cache repository's `"camel:cache"` default).
async fn build_redis_idempotent_repo(
    icfg: &IdempotentRepoConfig,
    metrics: ComponentMetrics,
) -> Result<RedisIdempotentRepository, CamelError> {
    let endpoint = redis_endpoint_from_idempotent_repo(icfg)?;
    let key_prefix = icfg.key_prefix.as_deref().unwrap_or("camel:idem");
    RedisIdempotentRepository::connect(&idempotent_repo_name(icfg), &endpoint, key_prefix, metrics)
        .await
        .map_err(|e| CamelError::Config(format!("idempotent_repo: {e}")))
}

impl CamelConfig {
    /// Load routes from config file and return them (without adding to context yet)
    /// This allows components to be registered before routes are resolved
    pub fn load_routes(path: &str) -> Result<Vec<RouteDefinition>, CamelError> {
        let config = Self::from_file_with_profile_and_env(path, None)
            .map_err(|e| CamelError::Config(e.to_string()))?;

        if config.routes.is_empty() {
            return Ok(Vec::new());
        }

        discover_routes_with_threshold(&config.routes, config.stream_caching.threshold)
            .map_err(|e| CamelError::Config(e.to_string()))
    }

    /// Load routes from config file with a security compile context, returning them
    /// without adding to context yet. This allows permission evaluator registries
    /// to be wired before route resolution.
    pub fn load_routes_with_security(
        path: &str,
        security_ctx: camel_dsl::SecurityCompileContext,
    ) -> Result<Vec<RouteDefinition>, CamelError> {
        let config = Self::from_file_with_profile_and_env(path, None)
            .map_err(|e| CamelError::Config(e.to_string()))?;
        if config.routes.is_empty() {
            return Ok(Vec::new());
        }
        crate::discovery::discover_routes_with_threshold_and_security(
            &config.routes,
            config.stream_caching.threshold,
            security_ctx,
        )
        .map_err(|e| CamelError::Config(e.to_string()))
    }

    /// Create a CamelContext configured from this CamelConfig.
    ///
    /// Always installs a unified tracing subscriber (Layers 1–4).
    /// When OTel is enabled, the OtelService is created *before* the subscriber
    /// so the LoggerProvider can be wired into the tracing bridge for log export.
    pub async fn configure_context(config: &CamelConfig) -> Result<CamelContext, CamelError> {
        Self::configure_context_with_beans(config, None).await
    }

    pub async fn configure_context_with_beans(
        config: &CamelConfig,
        beans: Option<Arc<std::sync::Mutex<camel_bean::BeanRegistry>>>,
    ) -> Result<CamelContext, CamelError> {
        // Resolve the context-declared instruments FIRST: a malformed
        // declaration must fail before any service (and any global OTel
        // provider) is built. The resolved list is declared pre-route below.
        let declarations = config.metrics_instruments()?;

        let otel_enabled = config
            .observability
            .otel
            .as_ref()
            .is_some_and(|o| o.enabled);

        // Build context with optional supervision + durable runtime journal
        let mut builder = CamelContext::builder();

        if let Some(ref sup) = config.supervision {
            builder = builder.supervision(sup.clone().into_supervision_config());
        }

        if let Some(ref jcfg) = config.runtime_journal {
            let options: camel_core::RedbJournalOptions = jcfg.into();
            let journal =
                camel_core::RedbRuntimeEventJournal::new(jcfg.path.clone(), options).await?;
            let store = camel_core::InMemoryRuntimeStore::default().with_journal(Arc::new(journal));
            builder = builder.runtime_store(store);
        }

        let health_registry = Arc::new({
            let mut reg = HealthCheckRegistry::new(Duration::from_secs(5));
            if let Some(ttl_ms) = config
                .observability
                .health
                .as_ref()
                .and_then(|h| h.forced_ttl_ms)
            {
                reg = reg.with_forced_ttl(Duration::from_millis(ttl_ms));
            }
            reg
        });
        builder = builder.health_registry(Arc::clone(&health_registry));

        let health_state: HealthState = Arc::new(Mutex::new(Vec::new()));
        let health_source: Arc<dyn HealthSource> = Arc::new(ContextHealthSource {
            health_registry: Arc::clone(&health_registry),
            services: Arc::clone(&health_state),
        });

        let k8s_health_source = if matches!(config.platform, PlatformCamelConfig::Kubernetes(_))
            && config
                .observability
                .health
                .as_ref()
                .is_some_and(|h| h.enabled)
        {
            Some(Arc::clone(&health_source))
        } else {
            None
        };

        // Platform service wiring
        let platform_service: Arc<dyn PlatformServiceTrait> =
            Self::build_platform_service(&config.platform, k8s_health_source).await?;
        builder = builder.platform_service(platform_service);

        // Thread language limits from Camel.toml [languages.*.limits] into the registry,
        // so Rhai/JS language engines respect user-configured resource caps.
        let languages = camel_core::languages_from_config(&config.languages);
        builder = builder.languages(languages);

        if let Some(beans) = beans {
            builder = builder.beans(beans);
        }

        let mut ctx = builder.build().await?;

        // Opt-in idempotent repository: when `idempotent_repo` is set with
        // `backend = "redb"` (the default), register a redb-backed repo
        // under the name "redb"; with `backend = "redis"`, register a
        // RedisIdempotentRepository under the name "redis". The default
        // "memory" repo registered in CamelContextBuilder::build() remains
        // in place either way.
        if let Some(ref icfg) = config.idempotent_repo {
            match icfg.backend.as_str() {
                "redb" => {
                    // validate() guarantees a non-empty path for this arm.
                    let path = std::path::PathBuf::from(icfg.path.as_deref().unwrap_or(""));
                    // `None` means "immediate"; validate() restricts the
                    // string to the two known values.
                    let durability = match icfg.durability.as_deref() {
                        Some("eventual") => camel_core::JournalDurability::Eventual,
                        _ => camel_core::JournalDurability::Immediate,
                    };
                    let name = idempotent_repo_name(icfg);
                    let repo =
                        camel_core::RedbIdempotentRepository::new(name.clone(), path, durability)
                            .await?;
                    ctx.register_idempotent_repository_classified(
                        &name,
                        Arc::new(repo),
                        HostRequirements::of([
                            HostCapability::WallClock,
                            HostCapability::SharedState,
                        ]),
                    )
                    .map_err(|e| {
                        CamelError::Config(format!("register idempotent '{name}': {e:?}"))
                    })?;
                }
                "redis" => {
                    let name = idempotent_repo_name(icfg);
                    let repo = build_redis_idempotent_repo(
                        icfg,
                        redis_repo_component_metrics(ctx.metrics(), config),
                    )
                    .await?;
                    ctx.register_idempotent_repository_classified(
                        &name,
                        Arc::new(repo),
                        redis_idempotent_requirements(),
                    )
                    .map_err(|e| {
                        CamelError::Config(format!(
                            "idempotent_repo: register '{name}' idempotent repository: {e:?}"
                        ))
                    })?;
                }
                _ => {} // unreachable: validated in CamelConfig::validate()
            }
        }

        // Opt-in cache repository: when `cache_repo` is set with
        // `backend = "redb"`, register a RedbCacheRepository alongside the
        // default "memory" repo. When set with `backend = "redis"`, register
        // a RedisCacheRepository under the name "redis". When set with
        // `backend = "memory"` and a custom `max_capacity`, replace the
        // default memory repo. With `payload = "disk"`, the redb/redis repo
        // is wrapped in an OffloadRepository over a disk payload store
        // under the same name; the memory arm never wraps (validation
        // rejects disk on memory).
        if let Some(ref ccfg) = config.cache_repo {
            match ccfg.backend.as_str() {
                "redb" => {
                    let name = cache_repo_name(ccfg);
                    let bare = build_persistent_cache_repo(ccfg, ctx.shutdown_token()).await?;
                    // `None` is safe: validate() rejects payload = "redis"
                    // on the redb backend, so the redis tier is unreachable.
                    let repo =
                        wrap_payload_offload(ccfg, Arc::new(bare), ctx.shutdown_token(), None)?;
                    ctx.register_cache_repository(&name, repo).map_err(|e| {
                        CamelError::Config(format!("register cache repository '{name}': {e:?}"))
                    })?;
                }
                "redis" => {
                    let name = cache_repo_name(ccfg);
                    let metrics = redis_repo_component_metrics(ctx.metrics(), config);
                    let (bare, redis_store) = if ccfg.payload == Some(PayloadMode::Redis) {
                        // One multiplexed connection builds both the
                        // index and its payload store (ADR-0063), from
                        // the same endpoint/prefix/name/retention the
                        // plain-connect path resolves.
                        let (repo_name, endpoint, key_prefix, stale_retention) =
                            redis_cache_repo_params(ccfg)?;
                        let (repo, store) = RedisCacheRepository::connect_with_payload_store(
                            &repo_name,
                            &endpoint,
                            &key_prefix,
                            stale_retention,
                            metrics,
                        )
                        .await
                        .map_err(|e| CamelError::Config(format!("cache_repo: {e}")))?;
                        (repo, Some(store))
                    } else {
                        (build_redis_cache_repo(ccfg, metrics).await?, None)
                    };
                    let repo = wrap_payload_offload(
                        ccfg,
                        Arc::new(bare),
                        ctx.shutdown_token(),
                        redis_store,
                    )?;
                    ctx.register_cache_repository(&name, repo).map_err(|e| {
                        CamelError::Config(format!(
                            "cache_repo: register '{name}' cache repository: {e:?}"
                        ))
                    })?;
                }
                "memory" => {
                    if let Some(cap) = ccfg.max_capacity {
                        let name = cache_repo_name(ccfg);
                        let repo =
                            Arc::new(camel_core::cache::MemoryCacheRepository::new(&name, cap));
                        ctx.replace_cache_repository(&name, repo);
                    }
                }
                _ => {} // unreachable: validated in CamelConfig::validate()
            }
        }

        ctx.set_shutdown_timeout(std::time::Duration::from_millis(config.timeout_ms));
        ctx.set_drain_timeout(std::time::Duration::from_millis(config.drain_timeout_ms));

        let tracer_config = config.observability.tracer.clone();

        // Create OtelService *before* subscriber so the logger provider is
        // available for the log bridge and the tracer provider is installed
        // before any route span is created.
        #[cfg(feature = "otel")]
        let otel_service_opt = if otel_enabled {
            let otel_cfg = config.observability.otel.as_ref().unwrap(); // allow-unwrap

            let protocol = match otel_cfg.protocol {
                OtelProtocol::Grpc => OtelProtocolOtel::Grpc,
                OtelProtocol::Http => OtelProtocolOtel::HttpProtobuf,
            };

            let sampler = match &otel_cfg.sampler {
                OtelSampler::AlwaysOn => OtelSamplerOtel::AlwaysOn,
                OtelSampler::AlwaysOff => OtelSamplerOtel::AlwaysOff,
                OtelSampler::Ratio => {
                    let ratio = otel_cfg.sampler_ratio.unwrap_or(1.0).clamp(0.0, 1.0);
                    OtelSamplerOtel::TraceIdRatioBased(ratio)
                }
            };

            let mut otel_config = OtelConfig::new(&otel_cfg.endpoint, &otel_cfg.service_name)
                .with_protocol(protocol)
                .with_sampler(sampler)
                .with_logs_enabled(otel_cfg.logs_enabled)
                .with_metrics_interval_ms(otel_cfg.metrics_interval_ms)
                .with_exclude_routes(otel_cfg.exclude_routes.clone());

            for (key, value) in &otel_cfg.resource_attrs {
                otel_config = otel_config.with_resource_attr(key, value);
            }

            let mut otel_service = OtelService::new(otel_config);

            // Initialize LoggerProvider early so the log bridge can attach to the subscriber
            let logger_provider = otel_service.init_logger_provider()?;

            // Initialize TracerProvider early so the global tracer provider exists
            // before route spans are created (the engine mints them through the
            // global tracer). The tracing-opentelemetry layer does not read it:
            // `layer()` is built with a no-op tracer.
            otel_service.init_tracer_provider()?;

            Some((otel_service, logger_provider))
        } else {
            None
        };
        #[cfg(not(feature = "otel"))]
        let _otel_service_opt: Option<()> = None;

        // Install subscriber with all layers including OTel log bridge + tracing
        Self::init_tracing_subscriber(
            &tracer_config,
            &config.log_level,
            otel_enabled,
            #[cfg(feature = "otel")]
            otel_service_opt.as_ref().map(|(_, lp)| lp.clone()),
        )?;

        // Register OtelService as lifecycle (start()/stop() manage providers)
        #[cfg(feature = "otel")]
        if let Some((otel_service, _)) = otel_service_opt {
            ctx = ctx.with_lifecycle(otel_service);
        }

        // Effective tracer assembly: the pipeline is implied by OTel or
        // Prometheus (spans + metrics per route) even when tracing is
        // explicitly off — explicit `tracer.enabled` gates SPAN creation
        // only. The [observability.metrics] levers ride along on the same
        // config; they gate individual non-error families at the adapter,
        // never the pipeline itself.
        let tracing_explicitly_set = tracer_config.tracing_enabled_explicit;
        let final_tracer_config = {
            let mut effective = effective_tracer_config(
                tracer_config,
                otel_enabled,
                config
                    .observability
                    .prometheus
                    .as_ref()
                    .is_some_and(|p| p.enabled),
                tracing_explicitly_set,
            );
            effective.metrics_levers = config.observability.metrics.clone();
            effective
        };
        ctx = ctx.with_tracer_config(final_tracer_config).await;

        if let Some(ref prom) = config.observability.prometheus
            && prom.enabled
        {
            let addr: std::net::SocketAddr = format!("{}:{}", prom.host, prom.port)
                .parse()
                .map_err(|_| {
                    CamelError::Config(format!(
                        "Invalid prometheus bind address: {}:{}",
                        prom.host, prom.port
                    ))
                })?;
            let mut prom_service = camel_prometheus::PrometheusService::new(addr);
            prom_service.set_health_source(Arc::clone(&health_source));
            health_state
                .lock()
                .await
                .push(("prometheus".to_string(), prom_service.status_arc()));
            ctx = ctx.with_lifecycle(prom_service);
        }

        if let Some(ref health_cfg) = config.observability.health
            && health_cfg.enabled
        {
            if health_cfg.handler_timeout_ms == 0 {
                return Err(CamelError::Config(
                    "health.handler_timeout_ms must be > 0".to_string(),
                ));
            }
            let addr: std::net::SocketAddr = format!("{}:{}", health_cfg.host, health_cfg.port)
                .parse()
                .map_err(|_| {
                    CamelError::Config(format!(
                        "Invalid health bind address: {}:{}",
                        health_cfg.host, health_cfg.port
                    ))
                })?;
            let mut health_server = camel_health::HealthServer::new(addr);
            health_server.set_health_source(Arc::clone(&health_source));
            health_server.set_handler_timeout(std::time::Duration::from_millis(
                health_cfg.handler_timeout_ms,
            ));
            health_state
                .lock()
                .await
                .push(("health".to_string(), health_server.status_arc()));
            ctx = ctx.with_lifecycle(health_server);
        }

        // Context-declared user instruments: already resolved above, declared
        // before any route is added, so a `metric` step referencing them
        // resolves at load and a backend can build its family eagerly.
        for declaration in declarations {
            ctx.metrics().declare_instrument(&declaration);
        }

        Ok(ctx)
    }

    async fn build_platform_service(
        config: &PlatformCamelConfig,
        health_source: Option<Arc<dyn HealthSource>>,
    ) -> Result<Arc<dyn PlatformServiceTrait>, CamelError> {
        match config {
            PlatformCamelConfig::Noop => Ok(Arc::new(camel_api::NoopPlatformService::default())),
            PlatformCamelConfig::Kubernetes(k8s) => {
                Self::build_kubernetes_platform(k8s, health_source).await
            }
        }
    }

    #[cfg(feature = "kubernetes")]
    async fn build_kubernetes_platform(
        k8s: &KubernetesPlatformCamelConfig,
        health_source: Option<Arc<dyn HealthSource>>,
    ) -> Result<Arc<dyn PlatformServiceTrait>, CamelError> {
        let namespace = k8s
            .namespace
            .clone()
            .or_else(|| std::env::var("POD_NAMESPACE").ok())
            .unwrap_or_else(|| "default".to_string());

        let config = camel_platform_kubernetes::KubernetesPlatformConfig {
            namespace,
            lease_name_prefix: k8s.lease_name_prefix.clone(),
            lease_duration: Duration::from_secs(k8s.lease_duration_secs),
            renew_deadline: Duration::from_secs(k8s.renew_deadline_secs),
            retry_period: Duration::from_secs(k8s.retry_period_secs),
            jitter_factor: k8s.jitter_factor,
        };

        let mut service = camel_platform_kubernetes::KubernetesPlatformService::try_default(config)
            .await
            .map_err(|e| CamelError::Config(e.to_string()))?;

        if let Some(source) = health_source {
            service = service.with_health_source(source);
        }

        Ok(Arc::new(service))
    }

    #[cfg(not(feature = "kubernetes"))]
    async fn build_kubernetes_platform(
        _k8s: &KubernetesPlatformCamelConfig,
        _health_source: Option<Arc<dyn HealthSource>>,
    ) -> Result<Arc<dyn PlatformServiceTrait>, CamelError> {
        Err(CamelError::Config(
            "platform.type = \"kubernetes\" requires camel-config feature `kubernetes`".into(),
        ))
    }

    #[cfg(feature = "otel")]
    fn init_tracing_subscriber(
        config: &TracerConfig,
        log_level: &str,
        otel_active: bool,
        logger_provider: Option<camel_otel::SdkLoggerProvider>,
    ) -> Result<(), CamelError> {
        let rust_log = std::env::var("RUST_LOG").ok();
        let env_filter = crate::filter::build_env_filter(log_level, rust_log.as_deref())?;

        // Layer 1+2: general fmt layer — all log events, stdout, plaintext
        let general_layer = tracing_subscriber::fmt::layer()
            .with_writer(std::io::stdout)
            .with_filter(env_filter.clone())
            .boxed();

        // Layer 3a: camel_tracer stdout output (JSON or Plain)
        let stdout_layer: Option<Box<dyn tracing_subscriber::Layer<_> + Send + Sync>> =
            if config.enabled && config.outputs.stdout.enabled {
                match config.outputs.stdout.format {
                    OutputFormat::Json => Some(
                        tracing_subscriber::fmt::layer()
                            .json()
                            .with_span_events(FmtSpan::CLOSE)
                            .with_target(true)
                            .with_filter(filter_fn(|meta| meta.target() == "camel_tracer"))
                            .boxed(),
                    ),
                    OutputFormat::Plain => Some(
                        tracing_subscriber::fmt::layer()
                            .with_span_events(FmtSpan::CLOSE)
                            .with_target(true)
                            .with_filter(filter_fn(|meta| meta.target() == "camel_tracer"))
                            .boxed(),
                    ),
                }
            } else {
                None
            };

        // Layer 3b: camel_tracer file output (JSON or Plain)
        let file_layer: Option<Box<dyn tracing_subscriber::Layer<_> + Send + Sync>> = if config
            .enabled
            && let Some(ref file_config) = config.outputs.file
            && file_config.enabled
        {
            let file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&file_config.path)
                .map_err(|e| {
                    CamelError::Config(format!(
                        "Failed to open trace file '{}': {}",
                        file_config.path, e
                    ))
                })?;

            match file_config.format {
                OutputFormat::Json => Some(
                    tracing_subscriber::fmt::layer()
                        .json()
                        .with_span_events(FmtSpan::CLOSE)
                        .with_writer(std::sync::Mutex::new(file))
                        .with_target(true)
                        .with_filter(filter_fn(|meta| meta.target() == "camel_tracer"))
                        .boxed(),
                ),
                OutputFormat::Plain => Some(
                    tracing_subscriber::fmt::layer()
                        .with_span_events(FmtSpan::CLOSE)
                        .with_writer(std::sync::Mutex::new(file))
                        .with_target(true)
                        .with_filter(filter_fn(|meta| meta.target() == "camel_tracer"))
                        .boxed(),
                ),
            }
        } else {
            None
        };

        // Layer 4a: tracing-opentelemetry span bridge — all targets when OTel active
        let otel_span_layer: Option<Box<dyn tracing_subscriber::Layer<_> + Send + Sync>> =
            if otel_active {
                Some(tracing_opentelemetry::layer().boxed())
            } else {
                None
            };

        // Layer 4b: OTel log bridge — exports tracing logs via OTLP (respects log_level)
        let otel_log_layer: Option<Box<dyn tracing_subscriber::Layer<_> + Send + Sync>> =
            if let Some(lp) = logger_provider {
                Some(
                    opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge::new(&lp)
                        .with_filter(env_filter.clone())
                        .boxed(),
                )
            } else {
                None
            };

        let mut layers: Vec<Box<dyn tracing_subscriber::Layer<_> + Send + Sync>> = Vec::new();
        layers.push(general_layer);
        if let Some(l) = stdout_layer {
            layers.push(l);
        }
        if let Some(l) = file_layer {
            layers.push(l);
        }
        if let Some(l) = otel_span_layer {
            layers.push(l);
        }
        if let Some(l) = otel_log_layer {
            layers.push(l);
        }

        let result = tracing_subscriber::registry().with(layers).try_init();
        if result.is_err() {
            tracing::warn!(
                "WARNING: OTel tracing subscriber not installed — a global subscriber \
                 was already set. OTel span/log bridge is inactive. \
                 Ensure no other crate calls tracing_subscriber::init() before camel."
            );
        }

        Ok(())
    }

    #[cfg(not(feature = "otel"))]
    fn init_tracing_subscriber(
        config: &TracerConfig,
        log_level: &str,
        _otel_active: bool,
    ) -> Result<(), CamelError> {
        let rust_log = std::env::var("RUST_LOG").ok();
        let env_filter = crate::filter::build_env_filter(log_level, rust_log.as_deref())?;

        let general_layer = tracing_subscriber::fmt::layer()
            .with_writer(std::io::stdout)
            .with_filter(env_filter)
            .boxed();

        let stdout_layer: Option<Box<dyn tracing_subscriber::Layer<_> + Send + Sync>> =
            if config.enabled && config.outputs.stdout.enabled {
                match config.outputs.stdout.format {
                    OutputFormat::Json => Some(
                        tracing_subscriber::fmt::layer()
                            .json()
                            .with_span_events(FmtSpan::CLOSE)
                            .with_target(true)
                            .with_filter(filter_fn(|meta| meta.target() == "camel_tracer"))
                            .boxed(),
                    ),
                    OutputFormat::Plain => Some(
                        tracing_subscriber::fmt::layer()
                            .with_span_events(FmtSpan::CLOSE)
                            .with_target(true)
                            .with_filter(filter_fn(|meta| meta.target() == "camel_tracer"))
                            .boxed(),
                    ),
                }
            } else {
                None
            };

        let file_layer: Option<Box<dyn tracing_subscriber::Layer<_> + Send + Sync>> = if config
            .enabled
            && let Some(ref file_config) = config.outputs.file
            && file_config.enabled
        {
            let file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&file_config.path)
                .map_err(|e| {
                    CamelError::Config(format!(
                        "Failed to open trace file '{}': {}",
                        file_config.path, e
                    ))
                })?;

            match file_config.format {
                OutputFormat::Json => Some(
                    tracing_subscriber::fmt::layer()
                        .json()
                        .with_span_events(FmtSpan::CLOSE)
                        .with_writer(std::sync::Mutex::new(file))
                        .with_target(true)
                        .with_filter(filter_fn(|meta| meta.target() == "camel_tracer"))
                        .boxed(),
                ),
                OutputFormat::Plain => Some(
                    tracing_subscriber::fmt::layer()
                        .with_span_events(FmtSpan::CLOSE)
                        .with_writer(std::sync::Mutex::new(file))
                        .with_target(true)
                        .with_filter(filter_fn(|meta| meta.target() == "camel_tracer"))
                        .boxed(),
                ),
            }
        } else {
            None
        };

        let mut layers: Vec<Box<dyn tracing_subscriber::Layer<_> + Send + Sync>> = Vec::new();
        layers.push(general_layer);
        if let Some(l) = stdout_layer {
            layers.push(l);
        }
        if let Some(l) = file_layer {
            layers.push(l);
        }

        let result = tracing_subscriber::registry().with(layers).try_init();
        if result.is_err() {
            tracing::warn!(
                "WARNING: Tracing subscriber not installed — a global subscriber \
                 was already set. Trace output may be incomplete."
            );
        }

        Ok(())
    }
}

fn effective_tracer_config(
    mut tracer_config: TracerConfig,
    otel_enabled: bool,
    prometheus_enabled: bool,
    tracing_explicitly_set: bool,
) -> TracerConfig {
    // Pipeline wrapping — and with it metric export incl. the
    // non-disableable error family — is implied by any active exporter or
    // by tracing itself; the [observability.metrics] levers may suppress
    // individual non-error families but never the pipeline
    // (metrics-collection-wiring MODIFIED requirement).
    tracer_config.pipeline_enabled = otel_enabled || prometheus_enabled || tracer_config.enabled;
    // `enabled` gates SPAN creation only (metrics-configuration Req 1):
    // explicit values win in both directions, never overridden, never
    // forced on; exporters imply spans when not set explicitly.
    if !tracing_explicitly_set && (otel_enabled || prometheus_enabled) {
        tracer_config.enabled = true;
    }
    tracer_config
}

#[cfg(test)]
mod configure_context_smoke_tests {
    use super::*;
    use config::FileFormat;

    #[tokio::test]
    async fn test_configure_context_empty_config() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str("", FileFormat::Toml))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();
        // configure_context compiles and runs without error on empty config
        let result = CamelConfig::configure_context(&cfg).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn journal_config_deserializes_with_defaults() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                r#"
                [runtime_journal]
                path = "/tmp/test.db"
                "#,
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let jcfg = cfg.runtime_journal.unwrap();
        assert_eq!(jcfg.path, std::path::PathBuf::from("/tmp/test.db"));
        assert_eq!(jcfg.durability, crate::config::JournalDurability::Immediate);
        assert_eq!(jcfg.compaction_threshold_events, 10_000);
    }

    #[tokio::test]
    async fn journal_config_deserializes_durability_eventual() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                r#"
                [runtime_journal]
                path = "/tmp/test.db"
                durability = "eventual"
                "#,
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let jcfg = cfg.runtime_journal.unwrap();
        assert_eq!(jcfg.durability, crate::config::JournalDurability::Eventual);
    }

    #[tokio::test]
    async fn configure_context_without_journal_creates_ephemeral_context() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str("", FileFormat::Toml))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        assert!(cfg.runtime_journal.is_none());
        let result = CamelConfig::configure_context(&cfg).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn configure_context_with_supervision_and_journal_creates_context() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("sup-journal.db");
        let path_str = db_path.to_str().unwrap();

        let toml_str = format!(
            r#"
            [supervision]
            max_attempts = 5
            initial_delay_ms = 1000
            backoff_multiplier = 2.0
            max_delay_ms = 60000

            [runtime_journal]
            path = "{}"
            "#,
            path_str
        );

        let cfg = config::Config::builder()
            .add_source(config::File::from_str(&toml_str, FileFormat::Toml))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        assert!(cfg.supervision.is_some());
        assert!(cfg.runtime_journal.is_some());

        let result = CamelConfig::configure_context(&cfg).await;
        assert!(
            result.is_ok(),
            "supervision+journal context creation must succeed: {:?}",
            result.err()
        );
        assert!(
            db_path.exists(),
            "redb journal file must be created on disk"
        );
    }

    #[tokio::test]
    async fn journal_config_without_path_fails_deserialization() {
        let result = config::Config::builder()
            .add_source(config::File::from_str(
                r#"
                [runtime_journal]
                durability = "eventual"
                "#,
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>();

        assert!(
            result.is_err(),
            "JournalConfig without 'path' field must fail deserialization"
        );
    }

    #[test]
    fn load_routes_returns_empty_when_routes_not_declared() {
        use std::io::Write;

        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(
            br#"
log_level = "info"
"#,
        )
        .unwrap();

        let routes = CamelConfig::load_routes(file.path().to_str().unwrap()).unwrap();
        assert!(routes.is_empty());
    }

    #[test]
    fn load_routes_propagates_discovery_error_for_invalid_glob() {
        use std::io::Write;

        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(
            br#"
routes = ["["]
"#,
        )
        .unwrap();

        let err = CamelConfig::load_routes(file.path().to_str().unwrap())
            .err()
            .expect("invalid glob should error");
        assert!(matches!(err, CamelError::Config(_)));
    }

    #[test]
    fn load_routes_propagates_config_error_for_missing_file() {
        let err = CamelConfig::load_routes("/definitely/missing/camel-config.toml")
            .err()
            .expect("missing file should error");
        assert!(matches!(err, CamelError::Config(_)));
    }

    #[test]
    fn load_routes_with_explicit_json_pattern() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let json_file = dir.path().join("route.json");
        std::fs::write(
            &json_file,
            r#"{"routes":[{"id":"config-json-route","from":"timer:tick","steps":[{"to":"log:info"}]}]}"#,
        )
        .unwrap();

        let pattern = dir.path().join("*.json").to_string_lossy().to_string();
        let mut cfg_file = tempfile::NamedTempFile::new().unwrap();
        write!(
            cfg_file,
            r#"
routes = ["{}"]
"#,
            pattern.replace('\\', "\\\\")
        )
        .unwrap();

        let routes = CamelConfig::load_routes(cfg_file.path().to_str().unwrap()).unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].route_id(), "config-json-route");
    }

    #[tokio::test]
    async fn configure_context_with_noop_platform_succeeds() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str("", FileFormat::Toml))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let result = CamelConfig::configure_context(&cfg).await;
        assert!(result.is_ok());
    }

    #[cfg(not(feature = "kubernetes"))]
    #[tokio::test]
    async fn configure_context_rejects_kubernetes_without_feature() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                r#"
[platform]
type = "kubernetes"
"#,
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let err = CamelConfig::configure_context(&cfg).await.err();
        assert!(
            err.is_some(),
            "kubernetes platform without feature should fail"
        );
        let msg = err.unwrap().to_string();
        assert!(
            msg.contains("kubernetes"),
            "error should mention kubernetes feature: {msg}"
        );
    }

    #[test]
    fn effective_tracer_config_truth_table() {
        // (otel, prometheus, tracing_explicitly_set, input_enabled)
        //   -> (spans_enabled, pipeline_enabled)
        let table: &[(bool, bool, bool, bool, bool, bool)] = &[
            // otel implies the tracer pipeline
            (true, false, false, false, true, true),
            (true, true, false, false, true, true),
            // prometheus implies the tracer pipeline
            (false, true, false, false, true, true),
            (false, true, false, true, true, true),
            // nothing implies: config passes through unchanged
            (false, false, false, false, false, false),
            (false, false, false, true, true, true),
            // Explicit value wins in both directions — even against otel/prometheus.
            // The (true, *, true, false) -> spans=false rows are an intentional change:
            // old behavior forced enabled=true whenever otel was on.
            //
            // Pipeline column (dashboard-observability D3, metrics-collection-wiring
            // MODIFIED requirement): pipeline wrapping — and with it metric export
            // incl. the non-disableable error family — stays on whenever an exporter
            // is active, even with tracing explicitly off. Rows 7-9 moved from
            // "fully off" to "pipeline on, spans off"; `tracer.enabled` gates spans
            // ONLY (metrics-configuration Req 1).
            (true, false, true, false, false, true),
            (true, true, true, false, false, true),
            (false, true, true, false, false, true),
            (false, false, true, true, true, true),
            (true, false, true, true, true, true),
        ];

        for (i, &(otel, prom, explicit, input, spans, pipeline)) in table.iter().enumerate() {
            let cfg = TracerConfig {
                enabled: input,
                ..Default::default()
            };
            let out = effective_tracer_config(cfg, otel, prom, explicit);
            assert_eq!(
                out.enabled, spans,
                "row {i} spans: (otel={otel}, prom={prom}, explicit={explicit}, input={input})"
            );
            assert_eq!(
                out.pipeline_enabled, pipeline,
                "row {i} pipeline: (otel={otel}, prom={prom}, explicit={explicit}, input={input})"
            );
        }
    }

    #[test]
    fn serde_boundary_sets_explicit_flag() {
        // `enabled` key present: explicit flag set, value preserved
        let cfg: CamelConfig = config::Config::builder()
            .add_source(config::File::from_str(
                "[observability.tracer]\nenabled = false\n",
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize()
            .unwrap();
        let tracer = cfg.observability.tracer;
        assert!(tracer.tracing_enabled_explicit, "explicit flag must be set");
        assert!(!tracer.enabled, "explicit false must be preserved");

        // `enabled` key absent: flag unset, default false
        let cfg: CamelConfig = config::Config::builder()
            .add_source(config::File::from_str(
                "[observability.tracer]\n",
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize()
            .unwrap();
        let tracer = cfg.observability.tracer;
        assert!(
            !tracer.tracing_enabled_explicit,
            "absent key must leave flag unset"
        );
        assert!(!tracer.enabled);
    }

    #[test]
    fn levers_parse_and_default() {
        let cfg: CamelConfig = config::Config::builder()
            .add_source(config::File::from_str(
                "[observability.metrics]\nduration = false\n",
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize()
            .unwrap();
        let metrics = cfg.observability.metrics;
        assert!(metrics.enabled, "`enabled` defaults to true");
        assert!(metrics.exchange, "`exchange` defaults to true");
        assert!(
            !metrics.duration,
            "explicit `duration = false` parses false"
        );
        assert!(!metrics.components, "`components` defaults to false");
    }

    #[test]
    fn absent_table_means_defaults() {
        let cfg: CamelConfig = config::Config::builder()
            .add_source(config::File::from_str("", FileFormat::Toml))
            .build()
            .unwrap()
            .try_deserialize()
            .unwrap();
        let metrics = cfg.observability.metrics;
        assert!(metrics.enabled);
        assert!(metrics.exchange);
        assert!(metrics.duration);
        assert!(!metrics.components);
    }

    #[test]
    fn unknown_key_rejected() {
        let built = config::Config::builder()
            .add_source(config::File::from_str(
                "[observability.metrics]\nbogus = true\n",
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>();
        assert!(
            built.is_err(),
            "unknown keys under [observability.metrics] must be rejected (deny-unknown-keys, \
             consistent with sibling tables); got {built:?}"
        );
    }

    #[tokio::test]
    async fn build_platform_service_noop_returns_ok() {
        let result = CamelConfig::build_platform_service(&PlatformCamelConfig::Noop, None).await;
        assert!(result.is_ok());
    }

    #[cfg(not(feature = "kubernetes"))]
    #[tokio::test]
    async fn build_kubernetes_platform_without_feature_returns_error() {
        let k8s = KubernetesPlatformCamelConfig::default();
        let err = CamelConfig::build_kubernetes_platform(&k8s, None)
            .await
            .err()
            .unwrap();
        assert!(
            err.to_string()
                .contains("requires camel-config feature `kubernetes`")
        );
    }

    #[tokio::test]
    async fn configure_context_rejects_invalid_prometheus_bind_address() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                r#"
[observability.prometheus]
enabled = true
host = "bad host"
port = 9000
"#,
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let err = CamelConfig::configure_context(&cfg).await.err().unwrap();
        let msg = err.to_string();
        assert!(msg.contains("Invalid prometheus bind address"));
    }

    #[tokio::test]
    async fn configure_context_rejects_invalid_health_bind_address() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                r#"
[observability.health]
enabled = true
host = "bad host"
port = 8080
"#,
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let err = CamelConfig::configure_context(&cfg).await.err().unwrap();
        let msg = err.to_string();
        assert!(msg.contains("Invalid health bind address"));
    }

    #[tokio::test]
    async fn configure_context_with_valid_prometheus_succeeds() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                r#"
[observability.prometheus]
enabled = true
host = "127.0.0.1"
port = 29090
"#,
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let result = CamelConfig::configure_context(&cfg).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn configure_context_with_valid_health_succeeds() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                r#"
[observability.health]
enabled = true
host = "127.0.0.1"
port = 28081
"#,
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let result = CamelConfig::configure_context(&cfg).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn configure_context_with_prometheus_and_health_succeeds() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                r#"
[observability.prometheus]
enabled = true
host = "127.0.0.1"
port = 29091

[observability.health]
enabled = true
host = "127.0.0.1"
port = 28082
"#,
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let result = CamelConfig::configure_context(&cfg).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn configure_context_with_beans_succeeds() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str("", FileFormat::Toml))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let beans = Arc::new(std::sync::Mutex::new(camel_bean::BeanRegistry::default()));
        let result = CamelConfig::configure_context_with_beans(&cfg, Some(beans)).await;
        assert!(result.is_ok());
    }

    #[test]
    fn load_routes_with_yaml_route_file() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let yaml_file = dir.path().join("route.yaml");
        std::fs::write(
            &yaml_file,
            r#"
routes:
  - id: yaml-route
    from: timer:tick
    steps:
      - to: log:info
"#,
        )
        .unwrap();

        let pattern = dir.path().join("*.yaml").to_string_lossy().to_string();
        let mut cfg_file = tempfile::NamedTempFile::new().unwrap();
        write!(
            cfg_file,
            r#"
routes = ["{}"]
"#,
            pattern.replace('\\', "\\\\")
        )
        .unwrap();

        let routes = CamelConfig::load_routes(cfg_file.path().to_str().unwrap()).unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].route_id(), "yaml-route");
    }

    #[test]
    fn load_routes_with_yml_extension() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let yml_file = dir.path().join("route.yml");
        std::fs::write(
            &yml_file,
            r#"
routes:
  - id: yml-route
    from: timer:tick
    steps:
      - to: log:info
"#,
        )
        .unwrap();

        let pattern = dir.path().join("*.yml").to_string_lossy().to_string();
        let mut cfg_file = tempfile::NamedTempFile::new().unwrap();
        write!(
            cfg_file,
            r#"
routes = ["{}"]
"#,
            pattern.replace('\\', "\\\\")
        )
        .unwrap();

        let routes = CamelConfig::load_routes(cfg_file.path().to_str().unwrap()).unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].route_id(), "yml-route");
    }

    #[test]
    fn load_routes_with_multiple_route_files() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();

        let json_file = dir.path().join("route1.json");
        std::fs::write(
            &json_file,
            r#"{"routes":[{"id":"multi-json","from":"timer:tick","steps":[{"to":"log:info"}]}]}"#,
        )
        .unwrap();

        let yaml_file = dir.path().join("route2.yaml");
        std::fs::write(
            &yaml_file,
            r#"
routes:
  - id: multi-yaml
    from: timer:tick
    steps:
      - to: log:info
"#,
        )
        .unwrap();

        let json_pattern = dir.path().join("*.json").to_string_lossy().to_string();
        let yaml_pattern = dir.path().join("*.yaml").to_string_lossy().to_string();
        let mut cfg_file = tempfile::NamedTempFile::new().unwrap();
        write!(
            cfg_file,
            r#"
routes = ["{}", "{}"]
"#,
            json_pattern.replace('\\', "\\\\"),
            yaml_pattern.replace('\\', "\\\\")
        )
        .unwrap();

        let routes = CamelConfig::load_routes(cfg_file.path().to_str().unwrap()).unwrap();
        assert_eq!(routes.len(), 2);
    }

    #[test]
    fn load_routes_with_glob_matching_no_files_returns_empty() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let pattern = dir.path().join("*.yaml").to_string_lossy().to_string();
        let mut cfg_file = tempfile::NamedTempFile::new().unwrap();
        write!(
            cfg_file,
            r#"
routes = ["{}"]
"#,
            pattern.replace('\\', "\\\\")
        )
        .unwrap();

        let routes = CamelConfig::load_routes(cfg_file.path().to_str().unwrap()).unwrap();
        assert!(routes.is_empty());
    }

    #[tokio::test]
    async fn configure_context_with_tracer_file_output_json_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let trace_path = dir.path().join("trace.json");

        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                &format!(
                    r#"
[observability.tracer]
enabled = true

[observability.tracer.outputs.file]
enabled = true
path = "{}"
format = "json"
"#,
                    trace_path.to_str().unwrap()
                ),
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let result = CamelConfig::configure_context(&cfg).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn configure_context_with_tracer_file_output_plain_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let trace_path = dir.path().join("trace.log");

        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                &format!(
                    r#"
[observability.tracer]
enabled = true

[observability.tracer.outputs.file]
enabled = true
path = "{}"
format = "plain"
"#,
                    trace_path.to_str().unwrap()
                ),
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let result = CamelConfig::configure_context(&cfg).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn configure_context_with_tracer_stdout_plain_succeeds() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                r#"
[observability.tracer]
enabled = true

[observability.tracer.outputs.stdout]
enabled = true
format = "plain"
"#,
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let result = CamelConfig::configure_context(&cfg).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn configure_context_with_tracer_file_and_stdout_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let trace_path = dir.path().join("trace-both.json");

        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                &format!(
                    r#"
[observability.tracer]
enabled = true

[observability.tracer.outputs.stdout]
enabled = true
format = "json"

[observability.tracer.outputs.file]
enabled = true
path = "{}"
format = "plain"
"#,
                    trace_path.to_str().unwrap()
                ),
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let result = CamelConfig::configure_context(&cfg).await;
        assert!(result.is_ok());
    }

    #[cfg(feature = "otel")]
    #[tokio::test]
    async fn configure_context_with_otel_grpc_protocol_succeeds() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                r#"
[observability.otel]
enabled = true
endpoint = "http://localhost:4317"
service_name = "test-service"
protocol = "grpc"
sampler = "always_on"
"#,
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let result = CamelConfig::configure_context(&cfg).await;
        assert!(result.is_ok());
    }

    #[cfg(feature = "otel")]
    #[tokio::test]
    async fn configure_context_with_otel_http_protocol_succeeds() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                r#"
[observability.otel]
enabled = true
endpoint = "http://localhost:4318"
service_name = "test-service"
protocol = "http"
sampler = "always_off"
"#,
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let result = CamelConfig::configure_context(&cfg).await;
        assert!(result.is_ok());
    }

    #[cfg(feature = "otel")]
    #[tokio::test]
    async fn configure_context_with_otel_sampler_ratio_succeeds() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                r#"
[observability.otel]
enabled = true
endpoint = "http://localhost:4317"
service_name = "test-service"
sampler = "ratio"
sampler_ratio = 0.5
"#,
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let result = CamelConfig::configure_context(&cfg).await;
        assert!(result.is_ok());
    }

    #[cfg(feature = "otel")]
    #[tokio::test]
    async fn configure_context_with_otel_resource_attrs_succeeds() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                r#"
[observability.otel]
enabled = true
endpoint = "http://localhost:4317"
service_name = "test-service"
sampler = "always_on"

[observability.otel.resource_attrs]
"service.version" = "1.0.0"
"deployment.environment" = "test"
"#,
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let result = CamelConfig::configure_context(&cfg).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn configure_context_with_tracer_file_open_error_fails() {
        let cfg = config::Config::builder()
            .add_source(config::File::from_str(
                r#"
[observability.tracer]
enabled = true

[observability.tracer.outputs.file]
enabled = true
path = "/nonexistent-dir/trace.log"
format = "json"
"#,
                FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CamelConfig>()
            .unwrap();

        let err = CamelConfig::configure_context(&cfg).await.err().unwrap();
        let msg = err.to_string();
        assert!(msg.contains("Failed to open trace file"));
    }
}

#[cfg(test)]
mod context_health_source_tests {
    use super::*;
    use camel_api::{AsyncHealthCheck, CheckResult};
    use std::sync::atomic::AtomicBool;

    struct FixedCheck {
        check_name: String,
        result: CheckResult,
    }

    #[async_trait::async_trait]
    impl AsyncHealthCheck for FixedCheck {
        fn name(&self) -> &str {
            &self.check_name
        }
        async fn check(&self) -> CheckResult {
            self.result.clone()
        }
    }

    struct RecordingCheck {
        check_name: String,
        result: CheckResult,
        consulted: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl AsyncHealthCheck for RecordingCheck {
        fn name(&self) -> &str {
            &self.check_name
        }
        async fn check(&self) -> CheckResult {
            self.consulted.store(true, Ordering::SeqCst);
            self.result.clone()
        }
    }

    fn make_source(
        registry: Arc<HealthCheckRegistry>,
        services: HealthState,
    ) -> ContextHealthSource {
        ContextHealthSource {
            health_registry: registry,
            services,
        }
    }

    #[tokio::test]
    async fn health_report_populates_services_from_registry() {
        let registry = Arc::new(HealthCheckRegistry::new(Duration::from_secs(5)));
        registry.register_for_route(
            "datasource:cartodb",
            Arc::new(FixedCheck {
                check_name: "datasource:cartodb".to_string(),
                result: CheckResult::unhealthy("datasource:cartodb", "timed out"),
            }),
        );
        registry.mark_route_started("datasource:cartodb");

        let source = make_source(Arc::clone(&registry), Arc::new(Mutex::new(Vec::new())));
        let report = source.health_report().await;

        assert_eq!(report.status, HealthStatus::Unhealthy);
        let ds = report
            .services
            .iter()
            .find(|s| s.name == "datasource:cartodb")
            .expect("datasource check should appear in report");
        assert_eq!(ds.status, ServiceStatus::Failed);
        assert_eq!(ds.message.as_deref(), Some("timed out"));
    }

    #[tokio::test]
    async fn health_report_reflects_failed_platform_service() {
        let registry = Arc::new(HealthCheckRegistry::new(Duration::from_secs(5)));
        let state: HealthState = Arc::new(Mutex::new(vec![(
            "health".to_string(),
            Arc::new(AtomicU8::new(2)),
        )]));

        let source = make_source(registry, state);
        let report = source.health_report().await;

        assert_eq!(report.status, HealthStatus::Unhealthy);
        assert!(
            report
                .services
                .iter()
                .any(|s| s.name == "health" && s.status == ServiceStatus::Failed),
            "failed platform service should appear: {:?}",
            report.services
        );
    }

    #[tokio::test]
    async fn health_report_empty_is_healthy() {
        let registry = Arc::new(HealthCheckRegistry::new(Duration::from_secs(5)));
        let source = make_source(registry, Arc::new(Mutex::new(Vec::new())));
        let report = source.health_report().await;

        assert_eq!(report.status, HealthStatus::Healthy);
        assert!(report.services.is_empty());
    }

    #[tokio::test]
    async fn readiness_report_names_failed_lifecycle_entry_without_registry_consult() {
        let consulted = Arc::new(AtomicBool::new(false));
        let registry = Arc::new(HealthCheckRegistry::new(Duration::from_secs(5)));
        registry.register_for_route(
            "route",
            Arc::new(RecordingCheck {
                check_name: "route-check".to_string(),
                result: CheckResult::healthy("route-check"),
                consulted: Arc::clone(&consulted),
            }),
        );
        registry.mark_route_started("route");

        let state: HealthState = Arc::new(Mutex::new(vec![(
            "db".to_string(),
            Arc::new(AtomicU8::new(2)),
        )]));
        let source = make_source(registry, state);
        let report = source.readiness_report().await;

        assert_eq!(report.status, HealthStatus::Unhealthy);
        assert_eq!(report.services.len(), 1, "{:?}", report.services);
        let entry = &report.services[0];
        assert_eq!(entry.name, "db");
        assert_eq!(entry.message.as_deref(), Some(LIFECYCLE_FAILED_MESSAGE));
        assert!(
            !consulted.load(Ordering::SeqCst),
            "registry must not be consulted"
        );
    }

    #[tokio::test]
    async fn readiness_report_aggregate_matches_readiness_status() {
        let registry = Arc::new(HealthCheckRegistry::new(Duration::from_secs(5)));
        registry.register_for_route(
            "route",
            Arc::new(FixedCheck {
                check_name: "datasource:sql".to_string(),
                result: CheckResult::degraded("datasource:sql", "replica lag"),
            }),
        );
        registry.mark_route_started("route");

        let state: HealthState = Arc::new(Mutex::new(vec![(
            "health".to_string(),
            Arc::new(AtomicU8::new(1)),
        )]));
        let source = make_source(registry, state);

        let status = source.readiness().await;
        let report = source.readiness_report().await;

        assert_eq!(status, report.status);
        let entry = report
            .services
            .iter()
            .find(|s| s.name == "datasource:sql")
            .expect("degraded check should appear in readiness report");
        assert_eq!(entry.message.as_deref(), Some("replica lag"));
    }

    #[tokio::test]
    async fn readiness_report_status_and_entries_come_from_same_snapshot() {
        let registry = Arc::new(HealthCheckRegistry::new(Duration::from_secs(5)));
        let state: HealthState = Arc::new(Mutex::new(vec![(
            "db".to_string(),
            Arc::new(AtomicU8::new(2)),
        )]));
        let source = make_source(registry, state);

        let report = source.readiness_report().await;

        assert_eq!(report.status, HealthStatus::Unhealthy);
        assert!(
            report
                .services
                .iter()
                .any(|s| s.name == "db" && s.status == ServiceStatus::Failed),
            "Unhealthy status must be explained by an offender in the same report: {:?}",
            report.services
        );
    }

    #[tokio::test]
    async fn readiness_report_stopped_entry_does_not_change_status() {
        let registry = Arc::new(HealthCheckRegistry::new(Duration::from_secs(5)));
        let state: HealthState = Arc::new(Mutex::new(vec![(
            "health".to_string(),
            Arc::new(AtomicU8::new(0)),
        )]));
        let source = make_source(registry, state);

        let report = source.readiness_report().await;

        assert_eq!(report.status, HealthStatus::Healthy);
    }

    #[tokio::test]
    async fn liveness_report_lists_lifecycle_entries_ignores_readiness_failures() {
        let registry = Arc::new(HealthCheckRegistry::new(Duration::from_secs(5)));
        registry.register_for_route(
            "route",
            Arc::new(FixedCheck {
                check_name: "datasource:queue".to_string(),
                result: CheckResult::unhealthy("datasource:queue", "unreachable"),
            }),
        );
        registry.mark_route_started("route");

        let state: HealthState = Arc::new(Mutex::new(vec![
            ("alpha".to_string(), Arc::new(AtomicU8::new(1))),
            ("beta".to_string(), Arc::new(AtomicU8::new(0))),
        ]));
        let source = make_source(registry, state);

        let report = source.liveness_report().await;

        assert_eq!(report.status, HealthStatus::Healthy);
        let names: Vec<&str> = report.services.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["alpha", "beta"]);
    }

    #[tokio::test]
    async fn liveness_report_failed_entry_carries_fallback_message() {
        let registry = Arc::new(HealthCheckRegistry::new(Duration::from_secs(5)));
        let state: HealthState = Arc::new(Mutex::new(vec![(
            "db".to_string(),
            Arc::new(AtomicU8::new(2)),
        )]));
        let source = make_source(registry, state);

        let report = source.liveness_report().await;

        assert_eq!(report.status, HealthStatus::Unhealthy);
        assert_eq!(report.services.len(), 1);
        assert_eq!(report.services[0].name, "db");
        assert_eq!(
            report.services[0].message.as_deref(),
            Some(LIFECYCLE_FAILED_MESSAGE)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camel_api::{HostCapability, HostRequirements};
    use camel_core::{ExtensionKind, NamedExtensions, ResolvedExtension};

    fn repo_config(
        path: String,
        cache_size: Option<&str>,
        sweep_interval: Option<&str>,
        stale_retention: Option<&str>,
    ) -> CacheRepoConfig {
        CacheRepoConfig {
            backend: "redb".to_string(),
            name: None,
            max_capacity: None,
            path: Some(path),
            cache_size: cache_size.map(str::to_string),
            stale_retention: stale_retention.map(str::to_string),
            sweep_interval: sweep_interval.map(str::to_string),
            payload: None,
            payload_dir: None,
            payload_sweep_interval: None,
            payload_max_ttl: None,
            max_entries: None,
            url: None,
            sentinel_nodes: None,
            master_name: None,
            sentinel_username: None,
            sentinel_password: None,
            password: None,
            username: None,
            db: None,
            key_prefix: None,
        }
    }

    // rc-vl1l: default names are byte-for-byte the pinned conventions
    // (spec scenarios depend on them), and an override wins.
    #[test]
    fn cache_repo_name_defaults_and_override() {
        let mut ccfg = repo_config("x.redb".into(), Some("512MiB"), None, None);
        assert_eq!(cache_repo_name(&ccfg), "persistent", "redb cache default");
        ccfg.backend = "redis".into();
        assert_eq!(cache_repo_name(&ccfg), "redis", "redis cache default");
        ccfg.backend = "memory".into();
        assert_eq!(cache_repo_name(&ccfg), "memory", "memory cache default");
        ccfg.name = Some("orders-cache".into());
        assert_eq!(cache_repo_name(&ccfg), "orders-cache", "override wins");
    }

    #[test]
    fn idempotent_repo_name_defaults_and_override() {
        let mut icfg = IdempotentRepoConfig {
            backend: "redb".to_string(),
            name: None,
            path: None,
            durability: None,
            url: None,
            sentinel_nodes: None,
            master_name: None,
            sentinel_username: None,
            sentinel_password: None,
            password: None,
            username: None,
            db: None,
            key_prefix: None,
        };
        assert_eq!(idempotent_repo_name(&icfg), "redb", "redb idem default");
        icfg.backend = "redis".into();
        assert_eq!(idempotent_repo_name(&icfg), "redis", "redis idem default");
        icfg.name = Some("orders-idem".into());
        assert_eq!(idempotent_repo_name(&icfg), "orders-idem", "override wins");
    }

    #[tokio::test]
    async fn idempotent_repo_redb_config_build_registers_by_name() {
        let dir = tempfile::tempdir().expect("tempdir");
        let redb_path = dir.path().join("idempotent.redb");
        let config_path = dir.path().join("Camel.toml");
        let toml = format!(
            r#"
[default.idempotent_repo]
backend = "redb"
path = "{}"
"#,
            redb_path.display()
        );
        std::fs::write(&config_path, toml).expect("write Camel.toml");
        let config = CamelConfig::from_file_sealed(
            config_path.to_str().expect("utf-8 config path"),
            "default",
            &|_| None,
        )
        .expect("redb idempotent config must load");
        let name = idempotent_repo_name(
            config
                .idempotent_repo
                .as_ref()
                .expect("idempotent_repo must parse"),
        );

        let ctx = CamelConfig::configure_context(&config)
            .await
            .expect("configure_context with redb idempotent must succeed");

        assert!(
            ctx.idempotent_repository(&name).is_some(),
            "configured redb repository '{name}' must be registered"
        );
        assert_eq!(
            NamedExtensions::resolve(&ctx, ExtensionKind::IdempotentRepository, &name),
            ResolvedExtension::Registered(HostRequirements::of([
                HostCapability::WallClock,
                HostCapability::SharedState,
            ]))
        );
    }

    #[test]
    fn redis_idempotent_requirements_declares_shared_state_only() {
        assert_eq!(
            redis_idempotent_requirements(),
            HostRequirements::of([HostCapability::SharedState]),
            "redis claim expiry is server-side (PX) and reads no host clock"
        );
    }

    #[tokio::test]
    async fn factory_passes_cache_size_and_sweep_interval() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.redb").to_string_lossy().to_string();
        let cfg = repo_config(path, Some("512MiB"), Some("30m"), None);

        let repo = build_persistent_cache_repo(&cfg, CancellationToken::new())
            .await
            .unwrap();

        assert_eq!(repo.cache_size(), 536_870_912);
        assert_eq!(repo.sweep_interval(), Duration::from_secs(1800));
    }

    #[tokio::test]
    async fn factory_defaults_sweep_interval_to_one_hour() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.redb").to_string_lossy().to_string();
        let cfg = repo_config(path, Some("512MiB"), None, None);

        let repo = build_persistent_cache_repo(&cfg, CancellationToken::new())
            .await
            .unwrap();

        assert_eq!(repo.sweep_interval(), Duration::from_secs(3600));
    }

    #[tokio::test]
    async fn factory_defaults_stale_retention_to_seven_days() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.redb").to_string_lossy().to_string();
        let cfg = repo_config(path, Some("512MiB"), Some("30m"), None);

        let repo = build_persistent_cache_repo(&cfg, CancellationToken::new())
            .await
            .unwrap();

        assert_eq!(repo.stale_retention(), Duration::from_secs(7 * 24 * 3600));
    }

    #[tokio::test]
    async fn omitted_stale_retention_falls_back_in_wiring_for_redb() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.redb").to_string_lossy().to_string();
        let cfg = repo_config(path, Some("256MiB"), None, None);

        let repo = build_persistent_cache_repo(&cfg, CancellationToken::new())
            .await
            .unwrap();

        assert_eq!(repo.stale_retention(), Duration::from_secs(7 * 24 * 3600));
    }

    #[tokio::test]
    async fn factory_rejects_malformed_sweep_interval() {
        let cfg = repo_config(
            "/tmp/never-opened.redb".to_string(),
            Some("512MiB"),
            Some("1x"),
            None,
        );

        let err = build_persistent_cache_repo(&cfg, CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(err, CamelError::Config(_)));
        assert!(
            err.to_string().contains("cache_repo.sweep_interval"),
            "error must name cache_repo.sweep_interval: {err}"
        );
    }

    #[tokio::test]
    async fn factory_rejects_zero_sweep_interval() {
        let cfg = repo_config(
            "/tmp/never-opened.redb".to_string(),
            Some("512MiB"),
            Some("0s"),
            None,
        );

        let err = build_persistent_cache_repo(&cfg, CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(err, CamelError::Config(_)));
    }

    #[tokio::test]
    async fn factory_rejects_malformed_cache_size() {
        let cfg = repo_config(
            "/tmp/never-opened.redb".to_string(),
            Some("thirty"),
            Some("30m"),
            None,
        );

        let err = build_persistent_cache_repo(&cfg, CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(err, CamelError::Config(_)));
        assert!(
            err.to_string().contains("cache_repo.cache_size"),
            "error must name cache_repo.cache_size: {err}"
        );
    }

    #[tokio::test]
    async fn factory_rejects_missing_cache_size() {
        let cfg = repo_config(
            "/tmp/never-opened.redb".to_string(),
            None,
            Some("30m"),
            None,
        );

        let err = build_persistent_cache_repo(&cfg, CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(err, CamelError::Config(_)));
        assert!(
            err.to_string().contains("cache_repo.cache_size"),
            "error must name cache_repo.cache_size: {err}"
        );
    }

    #[tokio::test]
    async fn factory_rejects_missing_path() {
        let cfg = CacheRepoConfig {
            backend: "redb".to_string(),
            name: None,
            max_capacity: None,
            path: None,
            cache_size: Some("256MiB".to_string()),
            stale_retention: None,
            sweep_interval: None,
            payload: None,
            payload_dir: None,
            payload_sweep_interval: None,
            payload_max_ttl: None,
            max_entries: None,
            url: None,
            sentinel_nodes: None,
            master_name: None,
            sentinel_username: None,
            sentinel_password: None,
            password: None,
            username: None,
            db: None,
            key_prefix: None,
        };

        let err = build_persistent_cache_repo(&cfg, CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(err, CamelError::Config(_)));
        assert!(
            err.to_string().contains("cache_repo.path"),
            "error must name cache_repo.path: {err}"
        );
    }

    fn redis_cache_config(
        url: Option<&str>,
        sentinel_nodes: Option<Vec<&str>>,
        master_name: Option<&str>,
        sentinel_username: Option<&str>,
        sentinel_password: Option<&str>,
    ) -> CacheRepoConfig {
        CacheRepoConfig {
            backend: "redis".to_string(),
            name: None,
            url: url.map(str::to_string),
            sentinel_nodes: sentinel_nodes
                .map(|nodes| nodes.into_iter().map(str::to_string).collect::<Vec<_>>()),
            master_name: master_name.map(str::to_string),
            sentinel_username: sentinel_username.map(str::to_string),
            sentinel_password: sentinel_password.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn redis_endpoint_helper_maps_url_and_sentinel() {
        // url-only → standalone endpoint via the component URI dialect
        let cfg = redis_cache_config(Some("redis://cache.internal:6379"), None, None, None, None);
        let endpoint = redis_endpoint_from_cache_repo(&cfg).unwrap();
        assert!(
            matches!(endpoint.topology_kind, TopologyKind::Standalone),
            "url-only config must map to a standalone topology"
        );
        assert_eq!(endpoint.host.as_deref(), Some("cache.internal"));
        assert_eq!(endpoint.port, Some(6379));

        // nodes + master + credentials → sentinel topology carrying all three
        let cfg = redis_cache_config(
            None,
            Some(vec!["s-a:26379", "s-b:26379"]),
            Some("orders"),
            Some("svc"),
            Some("hunter2"),
        );
        let endpoint = redis_endpoint_from_cache_repo(&cfg).unwrap();
        match &endpoint.topology_kind {
            TopologyKind::Sentinel(sentinel) => {
                assert_eq!(
                    sentinel.nodes,
                    vec![
                        "redis://s-a:26379".to_string(),
                        "redis://s-b:26379".to_string()
                    ],
                    "nodes must carry the redis:// prefix exactly as the component parses them"
                );
                assert_eq!(sentinel.master_name, "orders");
                assert_eq!(sentinel.username.as_deref(), Some("svc"));
                assert_eq!(sentinel.password.as_deref(), Some("hunter2"));
            }
            other => panic!("sentinel config must map to a sentinel topology, got {other:?}"),
        }
        assert_eq!(endpoint.db, 0);

        // url + sentinel both → Err, mirroring validation
        let cfg = redis_cache_config(
            Some("redis://cache.internal:6379"),
            Some(vec!["s-a:26379"]),
            Some("orders"),
            None,
            None,
        );
        let err = redis_endpoint_from_cache_repo(&cfg).unwrap_err();
        assert!(
            err.to_string().contains("mutually exclusive"),
            "url + sentinel_nodes must be rejected: {err}"
        );
    }

    /// Local recording double mirroring camel-api's `RecordingComponentMetrics`:
    /// captures error-family and component-op emissions.
    struct RecordingCollector {
        errors: std::sync::Mutex<Vec<(String, String)>>,
        ops: std::sync::Mutex<Vec<(String, String, String)>>,
    }

    impl RecordingCollector {
        fn new() -> Self {
            Self {
                errors: std::sync::Mutex::new(Vec::new()),
                ops: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    impl camel_api::metrics::MetricsCollector for RecordingCollector {
        fn record_exchange_duration(&self, _route_id: &str, _duration: Duration) {}
        fn increment_errors(&self, route_id: &str, error_type: &str) {
            self.errors
                .lock()
                .expect("errors lock")
                .push((route_id.to_string(), error_type.to_string()));
        }
        fn increment_exchanges(&self, _route_id: &str) {}
        fn set_queue_depth(&self, _queue: &str, _depth: usize) {}
        fn record_circuit_breaker_change(&self, _route_id: &str, _from: &str, _to: &str) {}
        fn record_component_operation(&self, component: &str, operation: &str, outcome: &str) {
            self.ops.lock().expect("ops lock").push((
                component.to_string(),
                operation.to_string(),
                outcome.to_string(),
            ));
        }
    }

    fn config_with_lever(components_on: bool) -> CamelConfig {
        let mut config = CamelConfig::default();
        config.observability.metrics = camel_core::MetricsLeversConfig {
            enabled: true,
            exchange: true,
            duration: true,
            components: components_on,
            component_overrides: std::collections::BTreeMap::new(),
            instruments: Vec::new(),
        };
        config
    }

    /// Task 2.1: the `[observability.metrics].components` lever gates ONLY
    /// the component-operations family through the builder helper's facade;
    /// error-family forwarding is unconditional. The facade is constructed
    /// BEFORE the collector is registered on the handle, exercising the
    /// late-bound contract: a collector registered after facade
    /// construction is still observed.
    #[test]
    fn redis_repo_component_metrics_gates_operations_by_lever() {
        for lever_on in [true, false] {
            let config = config_with_lever(lever_on);
            let handle = Arc::new(camel_api::metrics::MetricsHandle::new());
            // Facade FIRST, registration SECOND (late-bound contract).
            let facade = redis_repo_component_metrics(
                handle.clone() as Arc<dyn camel_api::MetricsCollector>,
                &config,
            );
            let collector = Arc::new(RecordingCollector::new());
            handle.register(Arc::clone(&collector) as Arc<dyn camel_api::MetricsCollector>);

            facade.observe("get", true);

            assert_eq!(
                collector.errors.lock().expect("errors lock").clone(),
                vec![("redis".to_string(), "e:redis:get".to_string())],
                "failure must hit the error family regardless of the lever"
            );
            let ops = collector.ops.lock().expect("ops lock").clone();
            if lever_on {
                assert_eq!(
                    ops,
                    vec![(
                        "redis".to_string(),
                        "get".to_string(),
                        "failure".to_string()
                    )],
                    "lever on must record the component op through the late-bound collector"
                );
            } else {
                assert!(
                    ops.is_empty(),
                    "lever off must suppress component ops, got {ops:?}"
                );
            }
        }
    }

    /// The redis offload tier is fail-closed: `payload = "redis"` without a
    /// payload store must be a config error, never a silently un-offloaded
    /// backend. (Production wiring always builds the store via
    /// `connect_with_payload_store`; `None` only reaches the wrapper from a
    /// backend whose validation forbids the redis tier.)
    #[test]
    fn wrap_payload_offload_redis_tier_without_store_is_config_error() {
        let ccfg = CacheRepoConfig {
            backend: "redis".to_string(),
            payload: Some(PayloadMode::Redis),
            ..Default::default()
        };
        let backend: Arc<dyn CacheRepository> = Arc::new(
            camel_core::cache::MemoryCacheRepository::new("wrap-redis-tier", 16),
        );

        let err = wrap_payload_offload(&ccfg, backend, CancellationToken::new(), None)
            .expect_err("redis tier without a payload store must fail");
        assert!(
            err.to_string().contains("requires the redis payload store"),
            "error must name the missing redis payload store: {err}"
        );
    }

    /// No offload tier (`payload` absent) selects the bare backend: the
    /// wrapper must return the identical `Arc`, not a decoration or a copy.
    #[test]
    fn wrap_payload_offload_inline_returns_bare_backend() {
        let ccfg = CacheRepoConfig {
            backend: "redis".to_string(),
            payload: None,
            ..Default::default()
        };
        let backend: Arc<dyn CacheRepository> = Arc::new(
            camel_core::cache::MemoryCacheRepository::new("wrap-inline", 16),
        );

        let out = wrap_payload_offload(&ccfg, Arc::clone(&backend), CancellationToken::new(), None)
            .expect("payload absent must pass the bare backend through");
        assert_eq!(
            Arc::as_ptr(&out) as *const (),
            Arc::as_ptr(&backend) as *const (),
            "no offload tier must return the identical backend Arc"
        );
    }
}
