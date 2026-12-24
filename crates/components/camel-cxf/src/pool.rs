use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use camel_bridge::download::ensure_binary_for_spec;
use camel_bridge::health::wait_for_health;
use camel_bridge::process::{BridgeProcess, BridgeProcessConfig, CxfProfileEnvVars, Redacted};
use camel_bridge::spec::CXF_BRIDGE;
use camel_component_api::CamelError;
use dashmap::DashMap;
use dashmap::mapref::entry::Entry;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tonic::transport::Channel;
use tracing::{error, info, warn};

use camel_component_api::NetworkRetryPolicy;

use crate::config::{CxfListenerTls, CxfPoolConfig, CxfProfileConfig, validate_profile_name};
use crate::error::CxfError;
use crate::proto::{HealthRequest, cxf_bridge_client::CxfBridgeClient};

/// Env var KEY names for trace logging (bd rc-m1qw7). Values never enter the
/// log: `CXF_ADDRESS` is a URL-shaped consumer bind address, `*_SIG_USERNAME`
/// and `*_ENC_USERNAME` are credentials, and `CxfProfileEnvVars::to_env_vars`
/// Deref-unwraps `Redacted` passwords into plain strings, so the flattened
/// `env_vars` values are not safe to Debug-print at any level. A key-only dump
/// keeps the ADR-0051 manual-redaction boundary that `BridgeProcessConfig`'s
/// own `Debug` impl already enforces, without a per-key value policy that one
/// missed suffix would defeat.
pub(crate) fn env_var_keys(env_vars: &[(String, String)]) -> Vec<&str> {
    env_vars.iter().map(|(k, _)| k.as_str()).collect()
}

/// Map configured profiles onto the bridge env-var carrier. Shared by the
/// initial slot start and the health-monitor restart so both paths build
/// identical per-profile env from one truth.
pub(crate) fn profile_env_vars_for(profiles: &[CxfProfileConfig]) -> Vec<CxfProfileEnvVars> {
    profiles
        .iter()
        .map(|p| CxfProfileEnvVars {
            name: p.name.clone(),
            wsdl_path: p.wsdl_path.clone(),
            service_name: p.service_name.clone(),
            port_name: p.port_name.clone(),
            address: p.address.clone(),
            keystore_path: p.security.keystore_path.clone(),
            keystore_password: p.security.keystore_password.clone().map(Redacted::new),
            truststore_path: p.security.truststore_path.clone(),
            truststore_password: p.security.truststore_password.clone().map(Redacted::new),
            sig_username: p.security.sig_username.clone(),
            sig_password: p.security.sig_password.clone().map(Redacted::new),
            enc_username: p.security.enc_username.clone(),
            security_actions_out: p.security.security_actions_out.clone(),
            security_actions_in: p.security.security_actions_in.clone(),
            signature_algorithm: p.security.signature_algorithm.clone(),
            signature_digest_algorithm: p.security.signature_digest_algorithm.clone(),
            signature_c14n_algorithm: p.security.signature_c14n_algorithm.clone(),
            signature_parts: p.security.signature_parts.clone(),
            allowed_signature_algorithms: p.security.allowed_signature_algorithms.clone(),
            allowed_digest_algorithms: p.security.allowed_digest_algorithms.clone(),
            allow_expired_pinned_certificate: p.security.allow_expired_pinned_certificate,
            timestamp_ttl_seconds: p.security.timestamp_ttl_seconds,
            timestamp_future_tolerance_seconds: p.security.timestamp_future_tolerance_seconds,
            fault_status: p.security.fault_status,
            exposed_soap_headers: p.security.exposed_soap_headers.clone(),
            tls: p.security.tls.as_ref().map(|t| t.to_env()),
        })
        .collect()
}

/// Build the bridge `BridgeProcessConfig` for a slot and emit the env-var
/// trace (bd rc-2eckt). Split out of `start_bridge_inner` — which downloads
/// the bridge binary first — so the log statement is unit-test-drivable
/// through a capture subscriber; see `pool_env_test`.
///
/// The listener TLS record travels as the five `CXF_SOAP_TLS_*` pool env vars
/// on THIS non-profile path only (never `CXF_PROFILE_<NAME>_*`), with the
/// PKCS#12 password value redacted from `Debug` and absent from the key-only
/// trace. `expect_soap_ready` opts in only when a SOAP bind is configured.
pub(crate) fn bridge_config_with_env_trace(
    slot_key: &str,
    binary_path: PathBuf,
    profiles: &[CxfProfileEnvVars],
    bind_address: Option<&str>,
    start_timeout_ms: u64,
    listener_tls: Option<&CxfListenerTls>,
) -> BridgeProcessConfig {
    let config = BridgeProcessConfig::cxf_profiles(binary_path, profiles, start_timeout_ms);
    let mut config = config;
    config.expect_soap_ready = bind_address.is_some();
    if let Some(addr) = bind_address {
        config
            .env_vars
            .push(("CXF_ADDRESS".to_string(), addr.to_string()));
    }
    if let Some(tls) = listener_tls {
        for (key, value) in [
            ("CXF_SOAP_TLS_CERT_PATH", &tls.cert_path),
            ("CXF_SOAP_TLS_KEY_PATH", &tls.key_path),
            ("CXF_SOAP_TLS_CLIENT_CA_PATH", &tls.client_ca_path),
            ("CXF_SOAP_TLS_PKCS12_PATH", &tls.pkcs12_path),
            ("CXF_SOAP_TLS_PKCS12_PASSWORD", &tls.pkcs12_password),
        ] {
            if let Some(value) = value {
                config.env_vars.push((key.to_string(), value.clone()));
            }
        }
    }
    tracing::trace!(
        key = %slot_key,
        env_keys = ?env_var_keys(&config.env_vars),
        "starting CXF bridge process with env vars"
    );
    config
}

/// Build the `BridgeProcessConfig` for a slot from its PERSISTED fields
/// (`configured_profiles`, `bind_address`, `listener_tls`). This is the single
/// builder used by both the initial start and the health-monitor restart, so a
/// restarted mutual-TLS listener re-emits the same `CXF_SOAP_TLS_*` material,
/// `CXF_ADDRESS`, and `expect_soap_ready` opt-in as startup instead of silently
/// dropping them.
pub(crate) fn bridge_config_for_slot(
    slot: &BridgeSlot,
    binary_path: PathBuf,
    start_timeout_ms: u64,
) -> BridgeProcessConfig {
    let profiles = profile_env_vars_for(&slot.configured_profiles);
    bridge_config_with_env_trace(
        &slot.key,
        binary_path,
        &profiles,
        slot.bind_address.as_deref(),
        start_timeout_ms,
        slot.listener_tls.as_ref(),
    )
}

// ── Bridge gRPC decode limit ─────────────────────────────────────────────────

/// Maximum inbound gRPC message size accepted when decoding Java CXF bridge
/// messages.
///
/// The Java side caps listener request bodies at 16 MiB by default and rejects
/// configured caps above a 17 MiB ceiling (see
/// `SoapEndpointPublisher.parseCap`); the extra headroom covers the protobuf
/// envelope and headers around a maximal body. Without this, tonic's 4 MiB
/// default rejects legal maximal `ConsumerRequest`s mid-stream.
pub(crate) const CXF_BRIDGE_MAX_DECODING_MESSAGE_SIZE: usize = 18 * 1024 * 1024;

pub(crate) fn cxf_bridge_decode_limit() -> usize {
    CXF_BRIDGE_MAX_DECODING_MESSAGE_SIZE
}

/// Production-path constructor for bridge gRPC clients.
///
/// Applies [`cxf_bridge_decode_limit`] to every RPC issued through
/// this client. All `CxfBridgeClient` construction sites must go through this
/// helper rather than calling `CxfBridgeClient::new` directly, so a channel
/// handed over by the pool always decodes maximal legal messages.
pub(crate) fn cxf_bridge_client(
    channel: Channel,
) -> crate::proto::cxf_bridge_client::CxfBridgeClient<Channel> {
    CxfBridgeClient::new(channel).max_decoding_message_size(cxf_bridge_decode_limit())
}

// ── BridgeState ──────────────────────────────────────────────────────────────

/// Read-only snapshot of the running bridge process's announced metadata
/// (Task 2.8): the gRPC port, the optional `soap-ready` SOAP port, and the
/// child PID for owned-lifecycle operations.
#[derive(Debug, Clone, Copy)]
pub struct BridgeListenerInfo {
    pub grpc_port: u16,
    pub soap_port: Option<u16>,
    pub pid: Option<u32>,
}

#[derive(Debug, Clone)]
pub enum BridgeState {
    Starting,
    Ready { channel: Channel },
    Degraded(String),
    Restarting { attempt: u32, next_at: Instant },
    Stopped,
}

// ── BridgeSlot ───────────────────────────────────────────────────────────────

pub struct BridgeSlot {
    pub key: String,
    pub configured_profiles: Vec<crate::config::CxfProfileConfig>,
    pub bind_address: Option<String>,
    /// Persisted pool-level listener TLS record (cxf-listener-tls): re-emitted
    /// on health-monitor restart through `bridge_config_for_slot`.
    pub listener_tls: Option<CxfListenerTls>,
    pub state_rx: watch::Receiver<BridgeState>,
    pub(crate) state_tx: watch::Sender<BridgeState>,
    pub process: Arc<tokio::sync::Mutex<Option<BridgeProcess>>>,
    pub(crate) health_monitor_handle: Arc<tokio::sync::Mutex<Option<JoinHandle<()>>>>,
}

#[cfg(any(test, feature = "test-util"))]
impl BridgeSlot {
    pub fn new_ready_for_test(channel: Channel) -> Self {
        let (state_tx, state_rx) = watch::channel(BridgeState::Ready { channel });
        Self {
            key: "test-slot".to_string(),
            configured_profiles: vec![],
            bind_address: None,
            listener_tls: None,
            state_rx,
            state_tx,
            process: Arc::new(tokio::sync::Mutex::new(None)),
            health_monitor_handle: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }
}

impl std::fmt::Debug for BridgeSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BridgeSlot")
            .field("key", &self.key)
            .field("state", &*self.state_rx.borrow())
            .finish()
    }
}

// ── Consumer profile registry ────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RegistrationToken(u64);

#[derive(Debug, Default)]
pub(crate) struct ConsumerProfileRegistry {
    active: DashMap<String, RegistrationToken>,
    next_token: AtomicU64,
}

impl ConsumerProfileRegistry {
    pub(crate) fn register(
        self: &Arc<Self>,
        profile: &str,
    ) -> Result<ConsumerProfileGuard, CamelError> {
        let token = RegistrationToken(self.next_token.fetch_add(1, Ordering::Relaxed) + 1);
        match self.active.entry(profile.to_string()) {
            Entry::Occupied(_) => Err(CamelError::Config(format!(
                "cxf consumer profile '{profile}' already has an active consumer route in this pool; one consumer route per profile is supported"
            ))),
            Entry::Vacant(entry) => {
                entry.insert(token);
                Ok(ConsumerProfileGuard {
                    registry: Arc::clone(self),
                    profile: profile.to_string(),
                    token,
                    released: false,
                })
            }
        }
    }

    #[cfg(any(test, feature = "test-util"))]
    pub(crate) fn is_active(&self, profile: &str) -> bool {
        self.active.contains_key(profile)
    }

    fn release(&self, profile: &str, token: RegistrationToken) -> bool {
        self.active.remove_if(profile, |_, t| *t == token).is_some()
    }
}

#[derive(Debug)]
pub(crate) struct ConsumerProfileGuard {
    registry: Arc<ConsumerProfileRegistry>,
    profile: String,
    token: RegistrationToken,
    released: bool,
}

impl ConsumerProfileGuard {
    #[cfg(test)]
    pub(crate) fn token(&self) -> RegistrationToken {
        self.token
    }

    pub(crate) fn release(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        self.registry.release(&self.profile, self.token);
    }
}

impl Drop for ConsumerProfileGuard {
    fn drop(&mut self) {
        self.release();
    }
}

// ── CxfBridgePool ────────────────────────────────────────────────────────────

const MAX_RESTART_ATTEMPTS: u32 = 10;

/// Failure carrier for the injected refresh connect step. `refresh_slot_channel`
/// maps `BridgeError` into this shape so `finalize_refresh` can log the failure
/// neutrally without claiming that a demotion happened.
struct RefreshConnectFailure {
    message: String,
    endpoint: String,
}

pub struct CxfBridgePool {
    pub(crate) slots: DashMap<String, Arc<BridgeSlot>>,
    /// Atomic counter for exact pool-size enforcement (CXF-016).
    /// Incremented on insert, decremented on remove, so that concurrent
    /// callers cannot race past `max_bridges`.
    pub(crate) slot_count: AtomicUsize,
    pub(crate) shutting_down: Arc<AtomicBool>,
    pub(crate) max_bridges: usize,
    pub(crate) bridge_start_timeout_ms: u64,
    pub(crate) health_check_interval_ms: u64,
    pub(crate) bridge_version: String,
    pub(crate) bridge_cache_dir: PathBuf,
    pub(crate) configured_profiles: Vec<crate::config::CxfProfileConfig>,
    pub(crate) bind_address: Option<String>,
    pub(crate) listener_tls: Option<CxfListenerTls>,
    pub(crate) reconnect: NetworkRetryPolicy,
    pub(crate) consumer_profiles: Arc<ConsumerProfileRegistry>,
}

impl CxfBridgePool {
    pub fn from_config(pool_config: CxfPoolConfig) -> Result<Self, CamelError> {
        // Validate all profile names before any bridge is spawned.
        for profile in &pool_config.profiles {
            validate_profile_name(&profile.name)?;
        }
        let bridge_cache_dir = pool_config
            .bridge_cache_dir
            .unwrap_or_else(|| camel_bridge::download::default_cache_dir_for_spec(&CXF_BRIDGE));
        let configured_profiles = pool_config.profiles.clone();
        Ok(Self {
            slots: DashMap::new(),
            slot_count: AtomicUsize::new(0),
            shutting_down: Arc::new(AtomicBool::new(false)),
            max_bridges: pool_config.max_bridges,
            bridge_start_timeout_ms: pool_config.bridge_start_timeout_ms,
            health_check_interval_ms: pool_config.health_check_interval_ms,
            bridge_version: pool_config.version,
            bridge_cache_dir,
            configured_profiles,
            bind_address: pool_config.bind_address,
            listener_tls: pool_config.listener_tls,
            reconnect: pool_config.reconnect,
            consumer_profiles: Arc::new(ConsumerProfileRegistry::default()),
        })
    }

    pub(crate) fn register_consumer_profile(
        &self,
        profile: &str,
    ) -> Result<ConsumerProfileGuard, CamelError> {
        self.consumer_profiles.register(profile)
    }

    #[cfg(any(test, feature = "test-util"))]
    pub fn consumer_profile_active_for_test(&self, profile: &str) -> bool {
        self.consumer_profiles.is_active(profile)
    }

    pub fn slot_key() -> String {
        "cxf".to_string()
    }

    /// Announced listener metadata of the CURRENT bridge process (Task 2.8).
    /// Read-only: returns `None` when no slot exists, no process is running, or
    /// the process lock stays busy past the pool's own startup budget — it
    /// never creates a slot and never starts a bridge.
    pub async fn listener_info(&self) -> Option<BridgeListenerInfo> {
        let slot = {
            let entry = self.slots.get(&Self::slot_key())?;
            Arc::clone(entry.value())
        };
        // Bound the process-lock acquisition by the pool's own startup budget.
        // A caller polling announcements (readiness loops call this) must never
        // park forever behind a long-held lock (restart teardown); a deadline
        // reports `None` (busy/unavailable) instead of hanging.
        let guard = tokio::time::timeout(
            Duration::from_millis(self.bridge_start_timeout_ms),
            slot.process.lock(),
        )
        .await
        .ok()?;
        let process = guard.as_ref()?;
        Some(BridgeListenerInfo {
            grpc_port: process.grpc_port(),
            soap_port: process.soap_port(),
            pid: process.child_pid(),
        })
    }

    /// Announced SOAP listener port of the current bridge process. `None` until
    /// a `soap-ready` line lands (or when no bridge is running). Read-only —
    /// never starts a bridge.
    pub async fn announced_soap_port(&self) -> Option<u16> {
        self.listener_info().await?.soap_port
    }

    #[cfg(any(test, feature = "test-util"))]
    pub fn insert_slot_for_test(&self, key: String, slot: BridgeSlot) {
        self.slots.insert(key, Arc::new(slot));
        self.slot_count.fetch_add(1, Ordering::Relaxed);
    }

    pub fn begin_shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
    }

    pub async fn get_channel(self: &Arc<Self>) -> Result<Channel, CxfError> {
        let key = Self::slot_key();
        let slot = self.get_or_create_slot(&key).await?;
        self.await_ready_channel(&slot).await
    }

    pub async fn get_or_create_slot(
        self: &Arc<Self>,
        key: &str,
    ) -> Result<Arc<BridgeSlot>, CxfError> {
        if let Some(entry) = self.slots.get(key) {
            return Ok(Arc::clone(entry.value()));
        }

        // CXF-016: use atomic compare-and-swap so concurrent callers cannot
        // race past max_bridges. AcqRel ensures the slot insertion is
        // ordered after the count increment.
        loop {
            let current = self.slot_count.load(Ordering::Acquire);
            if current >= self.max_bridges {
                return Err(CxfError::Config(format!(
                    "cannot create bridge slot '{}': max_bridges limit ({}) reached",
                    key, self.max_bridges
                )));
            }
            if self
                .slot_count
                .compare_exchange(current, current + 1, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                break;
            }
            // CAS failed — another thread incremented; retry.
        }

        let key_owned = key.to_string();
        let start_timeout_ms = self.bridge_start_timeout_ms;
        let bridge_version = self.bridge_version.clone();
        let bridge_cache_dir = self.bridge_cache_dir.clone();
        let profiles = self.configured_profiles.clone();
        let bind_address = self.bind_address.clone();
        let listener_tls = self.listener_tls.clone();

        let slot = match self.slots.entry(key_owned.clone()) {
            dashmap::Entry::Occupied(existing) => {
                // Another thread won the race — undo the counter increment.
                self.slot_count.fetch_sub(1, Ordering::AcqRel);
                return Ok(Arc::clone(existing.get()));
            }
            dashmap::Entry::Vacant(entry) => {
                let (state_tx, state_rx) = watch::channel(BridgeState::Starting);
                let slot = Arc::new(BridgeSlot {
                    key: key_owned,
                    configured_profiles: profiles,
                    bind_address,
                    listener_tls,
                    state_rx,
                    state_tx,
                    process: Arc::new(tokio::sync::Mutex::new(None)),
                    health_monitor_handle: Arc::new(tokio::sync::Mutex::new(None)),
                });
                entry.insert(Arc::clone(&slot));
                slot
            }
        };

        let start_result =
            Self::start_bridge_inner(&slot, &bridge_version, &bridge_cache_dir, start_timeout_ms)
                .await;

        match start_result {
            Ok((process, channel)) => {
                {
                    let mut guard = slot.process.lock().await;
                    *guard = Some(process);
                }
                let _ = slot.state_tx.send(BridgeState::Ready { channel });
            }
            Err(e) => {
                // Intentionally keep slot_count at +1 for degraded slots: the health
                // monitor will attempt to restart this slot, so it continues to occupy
                // one pool position. This prevents unbounded re-allocation attempts.
                let _ = slot
                    .state_tx
                    .send(BridgeState::Degraded(format!("Initial start failed: {e}")));
            }
        }

        Self::spawn_health_monitor(Arc::clone(self), Arc::clone(&slot)).await;

        Ok(slot)
    }

    async fn start_bridge_inner(
        slot: &Arc<BridgeSlot>,
        bridge_version: &str,
        bridge_cache_dir: &Path,
        start_timeout_ms: u64,
    ) -> Result<(BridgeProcess, Channel), CxfError> {
        tracing::trace!(
            key = %slot.key,
            profile_count = slot.configured_profiles.len(),
            "starting CXF bridge slot"
        );

        let result = tokio::time::timeout(Duration::from_millis(start_timeout_ms), async {
            let binary_path = ensure_binary_for_spec(&CXF_BRIDGE, bridge_version, bridge_cache_dir)
                .await
                .map_err(|e| CxfError::Bridge {
                    message: e.to_string(),
                    slot_key: slot.key.clone(),
                    source: None,
                })?;

            let config = bridge_config_for_slot(slot, binary_path, start_timeout_ms);

            let (process, channel) =
                BridgeProcess::start_and_connect(&config)
                    .await
                    .map_err(|e| CxfError::Bridge {
                        message: e.to_string(),
                        slot_key: slot.key.clone(),
                        source: None,
                    })?;

            wait_for_health(&channel, Duration::from_secs(10), |ch| {
                let mut client = cxf_bridge_client(ch);
                async move {
                    let resp = client.health(HealthRequest {}).await?;
                    Ok(resp.into_inner().healthy)
                }
            })
            .await
            .map_err(|e| CxfError::Bridge {
                message: e.to_string(),
                slot_key: slot.key.clone(),
                source: None,
            })?;

            Ok::<(BridgeProcess, Channel), CxfError>((process, channel))
        })
        .await
        .map_err(|_| CxfError::Bridge {
            message: format!("CXF bridge start timed out after {}ms", start_timeout_ms),
            slot_key: slot.key.clone(),
            source: None,
        })??;
        Ok(result)
    }

    async fn spawn_health_monitor(pool: Arc<CxfBridgePool>, slot: Arc<BridgeSlot>) {
        let health_interval = pool.health_check_interval_ms;
        let bridge_version = pool.bridge_version.clone();
        let bridge_cache_dir = pool.bridge_cache_dir.clone();
        let start_timeout_ms = pool.bridge_start_timeout_ms;

        let monitor_slot = Arc::clone(&slot);
        let handle = tokio::spawn(async move {
            loop {
                let state = monitor_slot.state_rx.borrow().clone();
                match state {
                    BridgeState::Stopped => {
                        info!(
                            "Health monitor for '{}' exiting (Stopped)",
                            monitor_slot.key
                        );
                        break;
                    }
                    BridgeState::Ready { ref channel } => {
                        tokio::time::sleep(Duration::from_millis(health_interval)).await;
                        let mut client = cxf_bridge_client(channel.clone());
                        let health_timeout = Duration::from_secs(3);
                        match tokio::time::timeout(health_timeout, client.health(HealthRequest {}))
                            .await
                        {
                            Ok(Ok(resp)) => {
                                let inner = resp.into_inner();
                                if !inner.healthy {
                                    warn!(
                                        key = %monitor_slot.key,
                                        message = %inner.message,
                                        "CXF bridge unhealthy"
                                    );
                                    let _ = monitor_slot.state_tx.send(BridgeState::Degraded(
                                        format!("unhealthy: {}", inner.message),
                                    ));
                                }
                            }
                            Ok(Err(e)) => {
                                warn!(
                                    key = %monitor_slot.key,
                                    error = %e,
                                    "CXF bridge health check failed"
                                );
                                let _ = monitor_slot
                                    .state_tx
                                    .send(BridgeState::Degraded(e.to_string()));
                            }
                            Err(_) => {
                                let msg = format!(
                                    "health RPC timed out after {}ms",
                                    health_timeout.as_millis()
                                );
                                warn!(
                                    key = %monitor_slot.key,
                                    "CXF bridge health check timed out"
                                );
                                let _ = monitor_slot.state_tx.send(BridgeState::Degraded(msg));
                            }
                        }
                    }
                    BridgeState::Degraded(_) | BridgeState::Starting => {
                        if matches!(*monitor_slot.state_rx.borrow(), BridgeState::Stopped) {
                            break;
                        }
                        if pool.shutting_down.load(Ordering::SeqCst) {
                            tracing::info!("Pool shutting down — not restarting bridge");
                            break;
                        }
                        info!(
                            "Health monitor for '{}' found degraded/starting, triggering restart",
                            monitor_slot.key
                        );
                        let _ = monitor_slot.state_tx.send(BridgeState::Restarting {
                            attempt: 0,
                            next_at: Instant::now(),
                        });
                    }
                    BridgeState::Restarting { attempt, next_at } => {
                        if pool.shutting_down.load(Ordering::SeqCst) {
                            tracing::info!("Pool shutting down — aborting restart");
                            break;
                        }
                        if attempt >= MAX_RESTART_ATTEMPTS {
                            // log-policy: system-broken
                            error!(
                                "Max restart attempts ({}) reached — staying degraded",
                                attempt
                            );
                            let _ = monitor_slot.state_tx.send(BridgeState::Degraded(format!(
                                "max restart attempts ({}) exceeded",
                                attempt
                            )));
                            break;
                        }

                        let now = Instant::now();
                        if now < next_at {
                            tokio::time::sleep(next_at - now).await;
                        }

                        if matches!(*monitor_slot.state_rx.borrow(), BridgeState::Stopped) {
                            break;
                        }

                        info!(
                            "Restarting CXF bridge for '{}' (attempt {})",
                            monitor_slot.key,
                            attempt + 1
                        );

                        let old_process = {
                            let mut guard = monitor_slot.process.lock().await;
                            guard.take()
                        };
                        if let Some(p) = old_process {
                            let _ = p.stop().await;
                        }

                        let start_result: Result<(BridgeProcess, Channel), CxfError> = async {
                            let binary_path = ensure_binary_for_spec(
                                &CXF_BRIDGE,
                                &bridge_version,
                                &bridge_cache_dir,
                            )
                            .await
                            .map_err(|e| CxfError::Bridge {
                                message: e.to_string(),
                                slot_key: monitor_slot.key.clone(),
                                source: None,
                            })?;

                            // Single builder shared with the initial start: the
                            // slot's persisted listener_tls/bind_address re-emit
                            // the CXF_SOAP_TLS_* pool vars, CXF_ADDRESS, and the
                            // soap-ready opt-in instead of dropping them here.
                            let config = bridge_config_for_slot(
                                &monitor_slot,
                                binary_path,
                                start_timeout_ms,
                            );

                            let (process, channel) = BridgeProcess::start_and_connect(&config)
                                .await
                                .map_err(|e| CxfError::Bridge {
                                    message: e.to_string(),
                                    slot_key: monitor_slot.key.clone(),
                                    source: None,
                                })?;

                            wait_for_health(&channel, Duration::from_secs(10), |ch| {
                                let mut client = cxf_bridge_client(ch);
                                async move {
                                    let resp = client.health(HealthRequest {}).await?;
                                    Ok(resp.into_inner().healthy)
                                }
                            })
                            .await
                            .map_err(|e| CxfError::Bridge {
                                message: e.to_string(),
                                slot_key: monitor_slot.key.clone(),
                                source: None,
                            })?;

                            Ok((process, channel))
                        }
                        .await;

                        match start_result {
                            Ok((process, channel)) => {
                                if matches!(*monitor_slot.state_rx.borrow(), BridgeState::Stopped) {
                                    let _ = process.stop().await;
                                    break;
                                }
                                {
                                    let mut guard = monitor_slot.process.lock().await;
                                    *guard = Some(process);
                                }
                                let _ = monitor_slot.state_tx.send(BridgeState::Ready { channel });
                                info!("CXF bridge '{}' restarted successfully", monitor_slot.key);
                            }
                            Err(e) => {
                                if matches!(*monitor_slot.state_rx.borrow(), BridgeState::Stopped) {
                                    break;
                                }
                                let delay_secs = std::cmp::min(2u64.pow(attempt.min(5)), 30);
                                let next = Instant::now() + Duration::from_secs(delay_secs);
                                warn!(
                                    "Failed to restart CXF bridge for '{}' (attempt {}): {e}. Retry in {delay_secs}s",
                                    monitor_slot.key,
                                    attempt + 1
                                );
                                let _ = monitor_slot.state_tx.send(BridgeState::Restarting {
                                    attempt: attempt + 1,
                                    next_at: next,
                                });
                            }
                        }
                    }
                }
            }
        });

        let mut guard = slot.health_monitor_handle.lock().await;
        *guard = Some(handle);
    }

    pub fn restart_slot(&self, key: &str) {
        if let Some(slot) = self.slots.get(key) {
            let _ = slot.state_tx.send(BridgeState::Restarting {
                attempt: 0,
                next_at: Instant::now(),
            });
        }
    }

    /// Single entry-gate authority for slot refresh recovery. The caller holds
    /// the slot process lock across this decision, so monitor-owned states
    /// delegate without connecting or writing, a successful connect against a
    /// `Ready` slot publishes the refreshed channel, and a failed connect
    /// against a `Ready` slot demotes it exactly once. Every path returns
    /// success so callers never escalate a stale generation.
    async fn finalize_refresh(
        slot: &Arc<BridgeSlot>,
        connector: impl Future<Output = Result<Channel, RefreshConnectFailure>> + Send,
    ) -> Result<(), CxfError> {
        // Entry gate: read and clone before awaiting; never hold the watch
        // borrow guard across the connector await.
        let state = slot.state_rx.borrow().clone();
        // Non-Ready delegates: the enum is closed and in-crate; a future
        // variant must revisit the delta spec (cxf-slot-recovery-ownership)
        // before silently delegating.
        if !matches!(state, BridgeState::Ready { .. }) {
            return Ok(());
        }

        match connector.await {
            Ok(channel) => {
                slot.state_tx.send_if_modified(|state| {
                    if matches!(state, BridgeState::Ready { .. }) {
                        *state = BridgeState::Ready {
                            channel: channel.clone(),
                        };
                        true
                    } else {
                        false
                    }
                });
            }
            Err(failure) => {
                tracing::warn!(
                    message = %failure.message,
                    endpoint = %camel_api::redact::redact_url(&failure.endpoint),
                    "CXF refresh connect failed"
                );
                slot.state_tx.send_if_modified(|state| {
                    if matches!(state, BridgeState::Ready { .. }) {
                        *state = BridgeState::Restarting {
                            attempt: 0,
                            next_at: Instant::now(),
                        };
                        true
                    } else {
                        false
                    }
                });
            }
        }
        Ok(())
    }

    pub async fn refresh_slot_channel(&self, key: &str) -> Result<(), CxfError> {
        let slot = self
            .slots
            .get(key)
            .map(|entry| Arc::clone(entry.value()))
            .ok_or_else(|| CxfError::Bridge {
                message: format!("no slot for key '{}'", key),
                slot_key: key.to_string(),
                source: None,
            })?;

        // Lock is held during the whole decision (connect includes TLS
        // handshake + retries). Derivation preconditions only: ownership of
        // monitor states and the atomic state gate live in finalize_refresh.
        let guard = slot.process.lock().await;
        let Some(process) = guard.as_ref() else {
            return Ok(());
        };
        let endpoint = format!("grpc://127.0.0.1:{}", process.grpc_port());
        let connector = async move {
            process.connect().await.map_err(|e| RefreshConnectFailure {
                message: e.to_string(),
                endpoint,
            })
        };
        Self::finalize_refresh(&slot, connector).await
    }

    async fn await_ready_channel(&self, slot: &Arc<BridgeSlot>) -> Result<Channel, CxfError> {
        let mut rx = slot.state_rx.clone();
        loop {
            match &*rx.borrow() {
                BridgeState::Ready { channel } => return Ok(channel.clone()),
                BridgeState::Stopped => {
                    return Err(CxfError::Bridge {
                        message: format!("CXF bridge '{}' is stopped", slot.key),
                        slot_key: slot.key.clone(),
                        source: None,
                    });
                }
                _ => {}
            }
            if rx.changed().await.is_err() {
                return Err(CxfError::Bridge {
                    message: format!("CXF bridge '{}' state channel closed", slot.key),
                    slot_key: slot.key.clone(),
                    source: None,
                });
            }
        }
    }

    pub async fn shutdown(&self) -> Result<(), CamelError> {
        self.begin_shutdown();
        let mut tasks = Vec::new();
        for entry in self.slots.iter() {
            let slot = Arc::clone(entry.value());
            tasks.push(tokio::spawn(async move {
                let process = {
                    let mut guard = slot.process.lock().await;
                    guard.take()
                };
                let _ = slot.state_tx.send(BridgeState::Stopped);
                if let Some(p) = process {
                    let _ = p.stop().await;
                }
                if let Some(handle) = slot.health_monitor_handle.lock().await.take()
                    && tokio::time::timeout(Duration::from_secs(5), handle)
                        .await
                        .is_err()
                {
                    warn!("Health monitor task did not stop in 5s; may have been aborted");
                }
            }));
        }
        for t in tasks {
            let _ = t.await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tonic::transport::Endpoint;

    fn test_pool_config() -> CxfPoolConfig {
        CxfPoolConfig {
            profiles: vec![],
            max_bridges: 2,
            bridge_start_timeout_ms: 15_000,
            health_check_interval_ms: 3_000,
            bridge_cache_dir: None,
            version: crate::BRIDGE_VERSION.to_string(),
            bind_address: None,
            listener_tls: None,
            reconnect: NetworkRetryPolicy::default(),
        }
    }

    #[test]
    fn consumer_profile_registry_rejects_duplicate() {
        let registry = Arc::new(ConsumerProfileRegistry::default());
        let _g1 = registry.register("v11").expect("first registration");
        match registry.register("v11") {
            Err(CamelError::Config(msg)) => assert!(msg.contains("'v11'"), "{msg}"),
            other => panic!("expected Config error, got {other:?}"),
        }
        let _g2 = registry.register("v12").expect("other profile");
    }

    #[test]
    fn consumer_profile_guard_drop_releases() {
        let registry = Arc::new(ConsumerProfileRegistry::default());
        {
            let _g = registry.register("v11").expect("register");
            assert!(registry.is_active("v11"));
        }
        assert!(!registry.is_active("v11"));
        registry.register("v11").expect("re-register after drop");
    }

    #[test]
    fn consumer_profile_guard_release_is_idempotent_and_token_scoped() {
        let registry = Arc::new(ConsumerProfileRegistry::default());
        let mut g1 = registry.register("v11").expect("g1");
        g1.release();
        g1.release();
        let g2 = registry.register("v11").expect("g2");
        assert_ne!(g2.token(), g1.token());
        assert!(!registry.release("v11", g1.token()));
        drop(g1);
        assert!(registry.is_active("v11"));
        drop(g2);
        assert!(!registry.is_active("v11"));
    }

    #[test]
    fn slot_key_is_constant() {
        let key = CxfBridgePool::slot_key();
        assert_eq!(key, "cxf");
    }

    #[test]
    fn from_config_uses_defaults() {
        let pool_config = test_pool_config();
        let pool = CxfBridgePool::from_config(pool_config).expect("valid config");
        assert_eq!(pool.max_bridges, 2);
        assert_eq!(pool.bridge_start_timeout_ms, 15_000);
        assert_eq!(pool.bridge_version, crate::BRIDGE_VERSION);
    }

    #[test]
    fn from_config_uses_explicit_cache_dir_and_bind_address() {
        let mut pool_config = test_pool_config();
        pool_config.bridge_cache_dir = Some(PathBuf::from("/tmp/cxf-cache"));
        pool_config.bind_address = Some("http://127.0.0.1:9000/cxf".to_string());

        let pool = CxfBridgePool::from_config(pool_config).expect("valid config");
        assert_eq!(pool.bridge_cache_dir, PathBuf::from("/tmp/cxf-cache"));
        assert_eq!(
            pool.bind_address.as_deref(),
            Some("http://127.0.0.1:9000/cxf")
        );
    }

    #[test]
    fn from_config_rejects_invalid_profile_name() {
        let mut pool_config = test_pool_config();
        pool_config.profiles = vec![crate::config::CxfProfileConfig {
            name: "Bad-Name".to_string(),
            address: None,
            wsdl_path: "service.wsdl".to_string(),
            service_name: "MyService".to_string(),
            port_name: "MyPort".to_string(),
            security: crate::config::CxfSecurityFields::default(),
        }];

        let err = CxfBridgePool::from_config(pool_config)
            .err()
            .expect("expected invalid profile");
        assert!(
            err.to_string()
                .contains("must contain only lowercase letters")
        );
    }

    #[test]
    fn bridge_state_debug_format() {
        let state = BridgeState::Starting;
        let s = format!("{:?}", state);
        assert!(s.contains("Starting"), "got: {s}");

        let state = BridgeState::Degraded("connection lost".to_string());
        let s = format!("{:?}", state);
        assert!(s.contains("Degraded"), "got: {s}");
        assert!(s.contains("connection lost"), "got: {s}");

        let state = BridgeState::Stopped;
        let s = format!("{:?}", state);
        assert!(s.contains("Stopped"), "got: {s}");
    }

    #[test]
    fn restart_slot_updates_state() {
        let pool_config = test_pool_config();
        let pool = CxfBridgePool::from_config(pool_config).expect("valid config");

        let (state_tx, state_rx) = watch::channel(BridgeState::Starting);
        let slot = Arc::new(BridgeSlot {
            key: "test-key".to_string(),
            configured_profiles: vec![],
            bind_address: None,
            listener_tls: None,
            state_rx,
            state_tx,
            process: Arc::new(tokio::sync::Mutex::new(None)),
            health_monitor_handle: Arc::new(tokio::sync::Mutex::new(None)),
        });
        pool.slots.insert("test-key".to_string(), slot);

        pool.restart_slot("test-key");

        let state = pool
            .slots
            .get("test-key")
            .unwrap()
            .state_rx
            .borrow()
            .clone();
        match state {
            BridgeState::Restarting { attempt, .. } => assert_eq!(attempt, 0),
            other => panic!("expected Restarting, got: {:?}", other),
        }
    }

    #[test]
    fn max_bridges_enforced() {
        let mut pool_config = test_pool_config();
        pool_config.max_bridges = 0;
        let pool = Arc::new(CxfBridgePool::from_config(pool_config).expect("valid config"));
        let rt = tokio::runtime::Runtime::new().unwrap();
        let result = rt.block_on(pool.get_or_create_slot("key"));
        assert!(result.is_err(), "should fail when max_bridges is 0");
        let err = result.unwrap_err();
        assert!(err.to_string().contains("max_bridges"), "got: {err}");
    }

    #[test]
    fn get_or_create_slot_returns_existing_without_starting_bridge() {
        let pool = Arc::new(CxfBridgePool::from_config(test_pool_config()).expect("valid config"));
        let rt = tokio::runtime::Runtime::new().unwrap();
        let slot = rt
            .block_on(async {
                let channel = Endpoint::from_static("http://127.0.0.1:50051").connect_lazy();
                pool.insert_slot_for_test(
                    "existing".to_string(),
                    BridgeSlot::new_ready_for_test(channel),
                );
                pool.get_or_create_slot("existing").await
            })
            .expect("existing slot");
        assert_eq!(slot.key, "test-slot");
    }

    #[test]
    fn await_ready_channel_returns_error_when_stopped() {
        let pool = CxfBridgePool::from_config(test_pool_config()).expect("valid config");
        let (state_tx, state_rx) = watch::channel(BridgeState::Stopped);
        let slot = Arc::new(BridgeSlot {
            key: "stopped-slot".to_string(),
            configured_profiles: vec![],
            bind_address: None,
            listener_tls: None,
            state_rx,
            state_tx,
            process: Arc::new(tokio::sync::Mutex::new(None)),
            health_monitor_handle: Arc::new(tokio::sync::Mutex::new(None)),
        });

        let rt = tokio::runtime::Runtime::new().unwrap();
        let err = rt
            .block_on(pool.await_ready_channel(&slot))
            .expect_err("expected stopped error");
        assert!(err.to_string().contains("is stopped"));
    }

    #[test]
    fn shutdown_marks_slot_stopped() {
        let pool = Arc::new(CxfBridgePool::from_config(test_pool_config()).expect("valid config"));
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let channel = Endpoint::from_static("http://127.0.0.1:50051").connect_lazy();
            pool.insert_slot_for_test("slot1".to_string(), BridgeSlot::new_ready_for_test(channel));
            pool.shutdown().await
        })
        .expect("shutdown ok");

        let state = pool
            .slots
            .get("slot1")
            .expect("slot exists")
            .state_rx
            .borrow()
            .clone();
        assert!(matches!(state, BridgeState::Stopped));
    }

    #[tokio::test]
    async fn slot_count_reflects_atomic_tracking() {
        let pool = CxfBridgePool::from_config(test_pool_config()).expect("valid config");
        assert_eq!(pool.slot_count.load(Ordering::Relaxed), 0);

        let channel = Endpoint::from_static("http://127.0.0.1:50051").connect_lazy();
        pool.insert_slot_for_test("a".to_string(), BridgeSlot::new_ready_for_test(channel));
        assert_eq!(pool.slot_count.load(Ordering::Relaxed), 1);

        let channel = Endpoint::from_static("http://127.0.0.1:50051").connect_lazy();
        pool.insert_slot_for_test("b".to_string(), BridgeSlot::new_ready_for_test(channel));
        assert_eq!(pool.slot_count.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn atomic_count_prevents_exceeding_max_bridges_concurrently() {
        let mut pool_config = test_pool_config();
        pool_config.max_bridges = 1;
        let pool = Arc::new(CxfBridgePool::from_config(pool_config).expect("valid config"));

        // Pre-fill the one allowed slot.
        let channel = Endpoint::from_static("http://127.0.0.1:50051").connect_lazy();
        pool.insert_slot_for_test("slot0".to_string(), BridgeSlot::new_ready_for_test(channel));

        // Attempting a second slot should fail because count == max_bridges.
        let err = pool.get_or_create_slot("slot1").await;
        assert!(err.is_err(), "should fail when max_bridges already reached");
        assert!(
            err.unwrap_err().to_string().contains("max_bridges"),
            "error should mention max_bridges"
        );
    }

    #[tokio::test]
    async fn listener_info_lock_wait_is_bounded() {
        // Short positive lock budget; the outer deadline below is much longer, so
        // a return proves the bound is the pool's own budget, not the test's.
        let mut pool_config = test_pool_config();
        pool_config.bridge_start_timeout_ms = 50;
        let pool = Arc::new(CxfBridgePool::from_config(pool_config).expect("valid config"));

        let channel = Endpoint::from_static("http://127.0.0.1:50051").connect_lazy();
        pool.insert_slot_for_test(
            CxfBridgePool::slot_key(),
            BridgeSlot::new_ready_for_test(channel),
        );
        let slot = Arc::clone(pool.slots.get(&CxfBridgePool::slot_key()).unwrap().value());

        // Hold the process mutex for the duration of the probe. `try_lock` pins it
        // without an unbounded await on an uncontended mutex.
        let guard = slot.process.try_lock().expect("uncontended process mutex");

        // The outer deadline outlasts the pool budget by two orders of magnitude:
        // the getter must return on its OWN bound, never by the outer timeout.
        let outer = Duration::from_secs(5);
        let outcome = tokio::time::timeout(outer, pool.listener_info())
            .await
            .expect("listener_info must return on its own budget, not the outer deadline");
        assert!(
            outcome.is_none(),
            "a busy process lock must report None instead of hanging"
        );

        // Releasing the lock does not resurrect a process: the slot holds none.
        drop(guard);
        assert!(pool.listener_info().await.is_none(), "no process => None");
    }

    fn lazy_channel() -> Channel {
        Endpoint::from_shared("http://127.0.0.1:1")
            .expect("valid lazy endpoint uri")
            .connect_lazy()
    }

    #[tokio::test]
    async fn refresh_delegates_when_monitor_owns_restart() {
        let slot = Arc::new(BridgeSlot::new_ready_for_test(lazy_channel()));
        let _ = slot.state_tx.send(BridgeState::Restarting {
            attempt: 7,
            next_at: Instant::now(),
        });
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_connector = Arc::clone(&calls);
        let connector = async move {
            calls_for_connector.fetch_add(1, Ordering::SeqCst);
            panic!("connector must not be polled for monitor-owned states");
        };

        let mut rx = slot.state_rx.clone();
        rx.borrow_and_update();

        let result = CxfBridgePool::finalize_refresh(&slot, connector).await;
        assert!(result.is_ok(), "expected Ok(()) for monitor-owned state");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(
            matches!(rx.has_changed(), Ok(false)),
            "no state write expected on monitor-owned state"
        );
        let state = slot.state_rx.borrow().clone();
        assert!(
            matches!(state, BridgeState::Restarting { attempt: 7, .. }),
            "attempt must not be reset, got: {state:?}"
        );
    }

    #[tokio::test]
    async fn refresh_delegates_when_degraded_or_stopped_or_starting() {
        let initial_states = [
            BridgeState::Degraded("x".to_string()),
            BridgeState::Stopped,
            BridgeState::Starting,
        ];
        for initial in initial_states {
            let slot = Arc::new(BridgeSlot::new_ready_for_test(lazy_channel()));
            let _ = slot.state_tx.send(initial.clone());
            let calls = Arc::new(AtomicUsize::new(0));
            let calls_for_connector = Arc::clone(&calls);
            let connector = async move {
                calls_for_connector.fetch_add(1, Ordering::SeqCst);
                panic!("connector must not be polled for monitor-owned states");
            };

            let mut rx = slot.state_rx.clone();
            rx.borrow_and_update();

            let result = CxfBridgePool::finalize_refresh(&slot, connector).await;
            assert!(result.is_ok(), "expected Ok(()) for initial {initial:?}");
            assert_eq!(calls.load(Ordering::SeqCst), 0);
            assert!(
                matches!(rx.has_changed(), Ok(false)),
                "no state write expected for initial {initial:?}"
            );
            let state = slot.state_rx.borrow().clone();
            match &initial {
                BridgeState::Degraded(msg) => {
                    assert!(
                        matches!(&state, BridgeState::Degraded(actual) if actual == msg),
                        "degraded state must be unchanged, got: {state:?}"
                    );
                }
                BridgeState::Stopped => {
                    assert!(
                        matches!(state, BridgeState::Stopped),
                        "stopped state must be unchanged, got: {state:?}"
                    );
                }
                BridgeState::Starting => {
                    assert!(
                        matches!(state, BridgeState::Starting),
                        "starting state must be unchanged, got: {state:?}"
                    );
                }
                other => panic!("unexpected initial state: {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn refresh_on_ready_without_connector_returns_ok() {
        let pool = Arc::new(CxfBridgePool::from_config(test_pool_config()).expect("valid config"));
        let key = CxfBridgePool::slot_key();
        pool.insert_slot_for_test(key.clone(), BridgeSlot::new_ready_for_test(lazy_channel()));
        let slot = Arc::clone(pool.slots.get(&key).expect("slot exists").value());

        let mut rx = slot.state_rx.clone();
        rx.borrow_and_update();

        let result = pool.refresh_slot_channel(&key).await;
        assert!(result.is_ok(), "expected Ok(()) with no process present");
        assert!(
            matches!(rx.has_changed(), Ok(false)),
            "no state write expected when process is absent"
        );
        let state = slot.state_rx.borrow().clone();
        assert!(matches!(state, BridgeState::Ready { .. }));
    }

    #[tokio::test]
    async fn ready_plus_connect_failure_demotes_exactly_once() {
        let slot = Arc::new(BridgeSlot::new_ready_for_test(lazy_channel()));
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_connector = Arc::clone(&calls);
        let connector = async move {
            calls_for_connector.fetch_add(1, Ordering::SeqCst);
            Err::<Channel, RefreshConnectFailure>(RefreshConnectFailure {
                message: "connect refused".to_string(),
                endpoint: "grpc://127.0.0.1:1".to_string(),
            })
        };

        let mut rx = slot.state_rx.clone();
        rx.borrow_and_update();

        let result = CxfBridgePool::finalize_refresh(&slot, connector).await;
        assert!(result.is_ok(), "refresh must report success to the caller");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let state = slot.state_rx.borrow().clone();
        assert!(
            matches!(state, BridgeState::Restarting { attempt: 0, .. }),
            "expected Restarting attempt 0, got: {state:?}"
        );
        assert!(matches!(rx.has_changed(), Ok(true)));
    }

    #[tokio::test]
    async fn delayed_stale_recovery_against_live_replacement() {
        // (a) delayed refresh against a live replacement publishes Ready and
        // never demotes.
        {
            let slot = Arc::new(BridgeSlot::new_ready_for_test(lazy_channel()));
            let calls = Arc::new(AtomicUsize::new(0));
            let calls_for_connector = Arc::clone(&calls);
            let connector = async move {
                calls_for_connector.fetch_add(1, Ordering::SeqCst);
                Ok::<Channel, RefreshConnectFailure>(lazy_channel())
            };

            let mut rx = slot.state_rx.clone();
            rx.borrow_and_update();

            let result = CxfBridgePool::finalize_refresh(&slot, connector).await;
            assert!(result.is_ok(), "refresh must report success");
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert!(
                matches!(rx.has_changed(), Ok(true)),
                "publication write must fire"
            );
            let state = slot.state_rx.borrow().clone();
            assert!(
                matches!(state, BridgeState::Ready { .. }),
                "expected Ready after successful connect, got: {state:?}"
            );
            assert!(!matches!(state, BridgeState::Restarting { .. }));
        }

        // (b) a new failed connect against the replacement is a new dead
        // generation and legally demotes.
        {
            let slot = Arc::new(BridgeSlot::new_ready_for_test(lazy_channel()));
            let calls = Arc::new(AtomicUsize::new(0));
            let calls_for_connector = Arc::clone(&calls);
            let connector = async move {
                calls_for_connector.fetch_add(1, Ordering::SeqCst);
                Err::<Channel, RefreshConnectFailure>(RefreshConnectFailure {
                    message: "replacement refused".to_string(),
                    endpoint: "grpc://127.0.0.1:1".to_string(),
                })
            };

            let result = CxfBridgePool::finalize_refresh(&slot, connector).await;
            assert!(result.is_ok(), "refresh must report success");
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            let state = slot.state_rx.borrow().clone();
            assert!(
                matches!(state, BridgeState::Restarting { attempt: 0, .. }),
                "expected Restarting attempt 0, got: {state:?}"
            );
        }
    }

    #[tokio::test]
    async fn monitor_wins_during_connect_suppresses_writes() {
        for succeed in [true, false] {
            let slot = Arc::new(BridgeSlot::new_ready_for_test(lazy_channel()));
            let calls = Arc::new(AtomicUsize::new(0));
            let shared_rx = Arc::new(std::sync::Mutex::new(slot.state_rx.clone()));

            let slot_for_connector = Arc::clone(&slot);
            let shared_for_connector = Arc::clone(&shared_rx);
            let calls_for_connector = Arc::clone(&calls);
            let connector = async move {
                calls_for_connector.fetch_add(1, Ordering::SeqCst);
                let _ = slot_for_connector
                    .state_tx
                    .send(BridgeState::Degraded("health".to_string()));
                {
                    let mut rx = shared_for_connector.lock().expect("shared receiver lock");
                    rx.borrow_and_update();
                }
                if succeed {
                    Ok::<Channel, RefreshConnectFailure>(lazy_channel())
                } else {
                    Err(RefreshConnectFailure {
                        message: "connect refused".to_string(),
                        endpoint: "grpc://127.0.0.1:1".to_string(),
                    })
                }
            };

            let result = CxfBridgePool::finalize_refresh(&slot, connector).await;
            assert!(
                result.is_ok(),
                "refresh must report success (succeed={succeed})"
            );
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            let state = slot.state_rx.borrow().clone();
            assert!(
                matches!(state, BridgeState::Degraded(_)),
                "Degraded must win (succeed={succeed}), got: {state:?}"
            );
            let rx = shared_rx.lock().expect("shared receiver lock");
            assert!(
                matches!(rx.has_changed(), Ok(false)),
                "refresh must not write after monitor won (succeed={succeed})"
            );
        }
    }

    #[tokio::test]
    async fn restart_slot_from_ready_demotes_once() {
        let pool = Arc::new(CxfBridgePool::from_config(test_pool_config()).expect("valid config"));
        let key = CxfBridgePool::slot_key();
        pool.insert_slot_for_test(key.clone(), BridgeSlot::new_ready_for_test(lazy_channel()));

        pool.restart_slot(&key);

        let slot = pool.slots.get(&key).expect("slot exists");
        let state = slot.state_rx.borrow().clone();
        assert!(
            matches!(state, BridgeState::Restarting { attempt: 0, .. }),
            "expected Restarting attempt 0, got: {state:?}"
        );
    }
}
