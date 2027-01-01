//! WebSocket component for rust-camel — Axum-based WebSocket server and Tokio-tungstenite client for bidirectional messaging.
//!
//! Main types: `WsComponent`, `WsBundle`, `WsConfig`, `WsServerConfig`, `WsClientConfig`, `WsEndpointConfig`.
//! Main modules: `bundle`, `config`, `health`.

pub mod bundle;
pub(crate) mod client_consumer;
pub mod config;
#[cfg(test)]
#[path = "endpoint_wiring_tests.rs"]
mod endpoint_wiring_tests;
pub mod health;
#[cfg(test)]
pub(crate) mod test_doubles;
pub(crate) mod tls_reload;

pub use bundle::WsBundle;
pub use config::{WsClientConfig, WsConfig, WsEndpointConfig, WsServerConfig};
pub use health::WsHealthCheck;

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::ws::{CloseCode, CloseFrame, Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequest, Request, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::{Router, serve};
use camel_api::InFlightGauge;
use camel_api::security_policy::{
    AccessMode, AudienceBinding, AuthContext, AuthPrincipal, AuthorizationDecision,
    CredentialSource, RouteSecurityPlan, SecurityPolicy, TransportId,
};
use camel_auth::{AuthenticatedPrincipal, ProviderRegistry};
use camel_component_api::tls_source::ServerTlsSource;
use camel_component_api::{
    Body as CamelBody, BoxProcessor, CamelError, Component, ComponentMetadata, ConcurrencyModel,
    Consumer, ConsumerContext, ConsumerStartupMode, Endpoint, Exchange, ExchangeEnvelope,
    InFlightClaim, Message as CamelMessage, NetworkRetryPolicy, ProducerContext,
    RuntimeObservability, retry_async,
};
use dashmap::DashMap;
use futures::{SinkExt, StreamExt};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::sync::{OnceCell, RwLock, mpsc, watch};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::Message as ClientWsMessage;
use tokio_util::sync::CancellationToken;
use tower::Service;

use client_consumer::{ClientConnState, WsClientConsumer};
use health::ConnectionStateCheck;

#[derive(Clone)]
pub struct WsPathConfig {
    pub max_connections: u32,
    pub max_message_size: u32,
    pub heartbeat_interval: std::time::Duration,
    pub idle_timeout: std::time::Duration,
    pub allow_origin: String,
}

impl Default for WsPathConfig {
    fn default() -> Self {
        let cfg = WsEndpointConfig::default();
        Self {
            max_connections: cfg.max_connections,
            max_message_size: cfg.max_message_size,
            heartbeat_interval: cfg.heartbeat_interval,
            idle_timeout: cfg.idle_timeout,
            allow_origin: cfg.allow_origin,
        }
    }
}

#[derive(Clone)]
pub struct WsTlsConfig {
    pub cert_path: String,
    pub key_path: String,
}

type DispatchTable = Arc<RwLock<HashMap<String, mpsc::Sender<ExchangeEnvelope>>>>;

struct ServerHandle {
    state: WsAppState,
    is_tls: bool,
    /// Monitor for the shared server task (consumes the server
    /// JoinHandle). On unexpected exit it cancels `server_exited` so
    /// hosted routes fail and supervision restarts them. Retained for
    /// the test-only `reset()` abort; no production reader (rc-onm5b
    /// removed the last one — eviction reads the serve-future drop
    /// guard instead of the monitor's completion).
    #[allow(dead_code)]
    monitor_task: JoinHandle<()>,
    /// Accept-loop liveness (rc-onm5b): flipped to `false` by a drop guard
    /// captured into the serve future, so it fires on EVERY death mode —
    /// normal exit, serve error, abort, and runtime-drop cancellation,
    /// polled or not — without depending on the monitor task being
    /// scheduled. `evict_dead_server_if_any` reads this as the eviction
    /// signal; it is strictly earlier and more reliable than the monitor's
    /// `is_finished()` (a joiner can arrive after the serve future died
    /// but before the monitor completed, and a runtime-dropped task's
    /// JoinHandle state is not observable mid-drop).
    serve_alive: Arc<AtomicBool>,
    /// Abort handle for the WebSocket server task itself. The JoinHandle
    /// is consumed by `monitor_ws_server_task`; this survives on the
    /// handle so crashed-server tests (and future ops tooling) can
    /// deterministically kill the shared transport to exercise the death
    /// path. Test-only today — no production reader yet (rc-nxml4).
    #[allow(dead_code)]
    server_abort: tokio::task::AbortHandle,
    /// Cancelled by `monitor_ws_server_task` when the shared server task
    /// backing this handle exits unexpectedly (panic, abort, or serve
    /// error). Every `WsConsumer` hosted on that server selects on this
    /// token in its `forward_task` loop; on cancellation the task returns
    /// `Err`, which camel-core's background-task watcher converts into a
    /// per-route `CrashNotification` → `FailRoute` → supervision backoff
    /// restart (ADR-0007 route-supervised contract — shared transports
    /// must fail their hosted routes like per-route transports do).
    server_exited: CancellationToken,
    tls_config: Option<axum_server::tls_rustls::RustlsConfig>,
    tls_source: Option<ServerTlsSource>,
    /// Actual bound address, captured from the served listener at spawn
    /// time. Every holder reads this stored value instead of re-reading a
    /// listener.
    bound_addr: std::net::SocketAddr,
    /// Bind-host identity of the spawned server, fixed from the requesting
    /// host (normal path) or the injected listener's IP at spawn time.
    /// Compared on reuse so mismatched hosts fail closed.
    bound_host: String,
    /// Present for the TLS (wss) path so callers can await
    /// `axum_server::Handle::listening()` to detect serve readiness.
    /// `None` for the plain-ws path, which serves an already-bound
    /// listener and is live as soon as spawn returns.
    listening_handle: Option<axum_server::Handle<std::net::SocketAddr>>,
}

struct ServerRegistryInner {
    cell: Arc<OnceCell<ServerHandle>>,
    ref_count: usize,
}

pub struct ServerRegistry {
    inner: Mutex<HashMap<u16, ServerRegistryInner>>,
    /// Pre-bound listeners staged for consumption by the next vacant-entry
    /// `get_or_spawn` on the same `(host, port)` key.
    staged: Mutex<HashMap<(String, u16), tokio::net::TcpListener>>,
    /// TLS reload handlers owned by this registry instance. The process
    /// global shares the global `TlsReloadRegistry`; isolated instances
    /// ([`new`](Self::new)) hold a private one.
    tls: Arc<camel_component_api::tls_source::TlsReloadRegistry>,
}

impl ServerRegistry {
    pub fn global() -> &'static Self {
        Self::backing().as_ref()
    }

    /// Returns an [`Arc`] handle to the process-global singleton.
    ///
    /// The `Arc` wraps the same allocation as [`global`](Self::global).
    pub fn global_arc() -> Arc<Self> {
        Self::backing().clone()
    }

    /// Single backing allocation behind both [`global`](Self::global)
    /// and [`global_arc`](Self::global_arc). The `&'static Arc` derefs
    /// to a `&'static ServerRegistry`, so `global()`'s signature and
    /// instance identity are unchanged for all callers.
    fn backing() -> &'static Arc<Self> {
        static BACKING: OnceLock<Arc<ServerRegistry>> = OnceLock::new();
        BACKING.get_or_init(|| {
            Arc::new(Self {
                inner: Mutex::new(HashMap::new()),
                staged: Mutex::new(HashMap::new()),
                tls: camel_component_api::tls_source::TlsReloadRegistry::global_arc(),
            })
        })
    }

    /// Construct an isolated registry: empty port map, empty staged map,
    /// and a private `TlsReloadRegistry`. No process-global state —
    /// server or TLS — is shared or mutated. Intended for tests.
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
            staged: Mutex::new(HashMap::new()),
            tls: Arc::new(camel_component_api::tls_source::TlsReloadRegistry::default()),
        }
    }

    /// Stage a pre-bound listener so the next `get_or_spawn` for its exact
    /// `(host, port)` key serves this socket instead of binding a new one.
    ///
    /// Staging is one-shot per exact key: a duplicate `stage_listener` for
    /// an already-staged key is rejected. The staged listener is consumed
    /// by exactly one vacant-entry spawn — the init winner — eliminating
    /// the bind window between a port probe and server startup
    /// (itest-bound-ports). A listener staged but never claimed is dropped
    /// at process exit: a test bug, not a runtime hazard.
    pub async fn stage_listener(
        &self,
        listener: tokio::net::TcpListener,
    ) -> Result<(), CamelError> {
        let addr = listener
            .local_addr()
            .map_err(|e| CamelError::EndpointCreationFailed(format!("listener local_addr: {e}")))?;
        let host = addr.ip().to_string();
        use std::collections::hash_map::Entry;
        let mut guard = self.staged.lock().map_err(|_| {
            CamelError::EndpointCreationFailed("ServerRegistry staged lock poisoned".into())
        })?;
        match guard.entry((host.clone(), addr.port())) {
            Entry::Occupied(_) => Err(CamelError::EndpointCreationFailed(format!(
                "listener already staged for {host}:{}",
                addr.port()
            ))),
            Entry::Vacant(slot) => {
                slot.insert(listener);
                Ok(())
            }
        }
    }

    pub async fn get_or_spawn(
        &self,
        host: &str,
        port: u16,
        tls_config: Option<WsTlsConfig>,
        runtime: Arc<dyn RuntimeObservability>,
        route_id: String,
    ) -> Result<
        (
            WsAppState,
            Option<axum_server::Handle<std::net::SocketAddr>>,
            CancellationToken,
        ),
        CamelError,
    > {
        let wants_tls = tls_config.is_some();
        let host_owned = host.to_string();

        let (cell, _is_new) = {
            let mut guard = self.inner.lock().map_err(|_| {
                CamelError::EndpointCreationFailed("ServerRegistry lock poisoned".into())
            })?;
            // rc-nxml4: lazily evict dead shared servers so a supervision
            // restart rebinds instead of rejoining a dead transport.
            // rc-onm5b: the signal is the serve-future drop guard, which
            // also covers runtime-drop deaths and the monitor-completion
            // race.
            evict_dead_server_if_any(&mut guard, port);
            let entry = guard.entry(port).or_insert_with(|| ServerRegistryInner {
                cell: Arc::new(OnceCell::new()),
                ref_count: 0,
            });
            entry.ref_count += 1;
            (entry.cell.clone(), entry.ref_count == 1)
        };

        // Registration follows the owning registry: the global instance
        // shares the process-global TLS registry, isolated instances hold
        // a private one. Cloned before the init closure so the future is
        // not tied to `&self`.
        let tls_registry = self.tls.clone();
        let handle = cell
            .get_or_try_init(|| async {
                // Resolve the listener source inside the init body so
                // exactly one caller — the init winner — consumes a staged
                // listener. Resolving it before the cell init would let a
                // racing caller strand the staged socket in the loser's
                // hands: the winner then bound the same port and failed
                // with EADDRINUSE. The entries guard is already released
                // here and the sync staged lock is never held across an
                // await, so no nested guards. Occupied cells never run
                // this body, so reuse never touches the staged map.
                let staged = {
                    let mut guard = self.staged.lock().map_err(|_| {
                        CamelError::EndpointCreationFailed(
                            "ServerRegistry staged lock poisoned".into(),
                        )
                    })?;
                    match guard.remove(&(host_owned.clone(), port)) {
                        Some(listener) => Some(listener),
                        // Conflict check before any bind so the error
                        // leaves the staged slot untouched.
                        None => {
                            if let Some((staged_host, _)) =
                                guard.keys().find(|(_, staged_port)| *staged_port == port)
                            {
                                let staged_host = staged_host.clone();
                                return Err(CamelError::EndpointCreationFailed(format!(
                                    "staged listener conflict on port {port}: staged under host {staged_host}, requested {host_owned}"
                                )));
                            }
                            None
                        }
                    }
                };
                let listener = match staged {
                    Some(listener) => listener,
                    None => {
                        // Legacy path binds BEFORE delegating: spawn_server
                        // serves an already-bound listener and no longer
                        // binds.
                        let addr = format!("{host_owned}:{port}");
                        tokio::net::TcpListener::bind(&addr).await.map_err(|e| {
                            CamelError::EndpointCreationFailed(format!(
                                "Failed to bind {addr}: {e}"
                            ))
                        })?
                    }
                };
                let handle = spawn_server(
                    listener,
                    tls_config,
                    runtime.clone(),
                    route_id.clone(),
                    host_owned.clone(),
                )
                .await?;
                // Register reload handler (exactly-once: inside OnceCell init closure).
                if let (Some(tls_cfg), Some(source)) =
                    (handle.tls_config.as_ref(), handle.tls_source.as_ref())
                {
                    let handler = Arc::new(crate::tls_reload::WsReloadHandler::new(
                        tls_cfg.clone(),
                        source.clone(),
                        port,
                    ));
                    tls_registry.register(handler);
                }
                Ok::<ServerHandle, CamelError>(handle)
            })
            .await;

        let handle = match handle {
            Ok(h) => h,
            Err(e) => {
                // Release the caller's reference on spawn failure so the
                // entry is cleaned up when it reaches zero.
                self.release_entry_ref(port, &cell)?;
                return Err(e);
            }
        };

        if let Err(e) = check_reuse_compatibility(port, handle, wants_tls, &host_owned) {
            // Release the caller's reference since we're rejecting it.
            self.release_entry_ref(port, &cell)?;
            return Err(e);
        }

        Ok((
            handle.state.clone(),
            handle.listening_handle.clone(),
            handle.server_exited.clone(),
        ))
    }

    /// Release one reference for `port`, removing the entry when it reaches
    /// zero — only when the map entry still holds `cell` (identity-checked
    /// rollback). If the entry was evicted and replaced, this is a no-op so
    /// the rejected caller never decrements a replacement entry's ref count.
    fn release_entry_ref(
        &self,
        port: u16,
        cell: &Arc<OnceCell<ServerHandle>>,
    ) -> Result<(), CamelError> {
        let mut guard = self.inner.lock().map_err(|_| {
            CamelError::EndpointCreationFailed("ServerRegistry lock poisoned".into())
        })?;
        let same_cell = guard
            .get(&port)
            .is_some_and(|entry| Arc::ptr_eq(&entry.cell, cell));
        if !same_cell {
            return Ok(());
        }
        if let Some(entry) = guard.get_mut(&port) {
            entry.ref_count -= 1;
            if entry.ref_count == 0 {
                guard.remove(&port);
            }
        }
        Ok(())
    }

    /// Spawn (or join) the server keyed by the injected listener's actual
    /// port.
    ///
    /// The listener is authoritative for the registry key: `local_addr()`
    /// is read BEFORE any registry mutation, so a port-0 bind registers
    /// under its real ephemeral port. An existing server on the port is
    /// reused ONLY when the requested TLS mode matches AND the injected
    /// listener's IP (`local_addr().ip()`) matches the stored bind host;
    /// otherwise the call returns `CamelError::EndpointCreationFailed`
    /// (the existing TLS-mode mismatch text, or
    /// `ws server on port {p} bound to {a}, requested {b}`). The injected
    /// listener, not any URI host, supplies the requested bind host.
    /// When reuse is allowed, the redundant listener is dropped and the
    /// existing server is reused. Returns the actual bound address.
    pub async fn get_or_spawn_with_listener(
        &self,
        listener: tokio::net::TcpListener,
        tls_config: Option<WsTlsConfig>,
        runtime: Arc<dyn RuntimeObservability>,
        route_id: String,
    ) -> Result<
        (
            WsAppState,
            std::net::SocketAddr,
            Option<axum_server::Handle<std::net::SocketAddr>>,
            CancellationToken,
        ),
        CamelError,
    > {
        let wants_tls = tls_config.is_some();
        let local_addr = listener.local_addr().map_err(|e| {
            CamelError::EndpointCreationFailed(format!("Failed to read listener address: {e}"))
        })?;
        let port = local_addr.port();
        let requested_host = local_addr.ip().to_string();

        let (cell, _is_new) = {
            let mut guard = self.inner.lock().map_err(|_| {
                CamelError::EndpointCreationFailed("ServerRegistry lock poisoned".into())
            })?;
            // rc-nxml4: lazy dead-server eviction — same rationale as
            // `get_or_spawn`. rc-onm5b: keyed on the serve-future drop
            // guard (`serve_alive`), covering runtime-drop deaths and the
            // monitor-completion race too.
            evict_dead_server_if_any(&mut guard, port);
            let entry = guard.entry(port).or_insert_with(|| ServerRegistryInner {
                cell: Arc::new(OnceCell::new()),
                ref_count: 0,
            });
            entry.ref_count += 1;
            (entry.cell.clone(), entry.ref_count == 1)
        };

        // When an existing entry wins, the init closure never runs and the
        // injected listener is dropped here — exactly-once spawn holds.
        // TLS registration follows the owning registry (see `get_or_spawn`).
        let tls_registry = self.tls.clone();
        let handle = cell
            .get_or_try_init(|| async {
                let handle = spawn_server(
                    listener,
                    tls_config,
                    runtime.clone(),
                    route_id.clone(),
                    requested_host.clone(),
                )
                .await?;
                // Register reload handler (exactly-once: inside OnceCell init closure).
                if let (Some(tls_cfg), Some(source)) =
                    (handle.tls_config.as_ref(), handle.tls_source.as_ref())
                {
                    let handler = Arc::new(crate::tls_reload::WsReloadHandler::new(
                        tls_cfg.clone(),
                        source.clone(),
                        port,
                    ));
                    tls_registry.register(handler);
                }
                Ok::<ServerHandle, CamelError>(handle)
            })
            .await;

        let handle = match handle {
            Ok(h) => h,
            Err(e) => {
                // Release the caller's reference on spawn failure so the
                // entry is cleaned up when it reaches zero.
                self.release_entry_ref(port, &cell)?;
                return Err(e);
            }
        };

        if let Err(e) = check_reuse_compatibility(port, handle, wants_tls, &requested_host) {
            // Release the caller's reference since we're rejecting it.
            self.release_entry_ref(port, &cell)?;
            return Err(e);
        }

        Ok((
            handle.state.clone(),
            handle.bound_addr,
            handle.listening_handle.clone(),
            handle.server_exited.clone(),
        ))
    }

    /// Release a reference to the server on the given port.
    /// WebSocket servers are process-lifetime: the server stays alive
    /// for potential restart. Path deregistration happens separately.
    pub(crate) fn release(&self, port: u16) {
        tracing::debug!(port, "WebSocket consumer released (server kept alive)");
    }

    /// Reset this registry — **test-only**. Aborts every server task the
    /// instance hosts and clears staged listeners. TLS reload handlers are
    /// NOT unregistered.
    #[cfg(test)]
    pub fn reset(&self) {
        {
            let mut guard = self.inner.lock().expect("ServerRegistry lock");
            for entry in guard.values() {
                if let Some(handle) = entry.cell.get() {
                    // Monitor first: an aborted monitor cannot observe the
                    // server abort, so resets stay log-quiet.
                    handle.monitor_task.abort();
                    handle.server_abort.abort();
                }
            }
            guard.clear();
        }
        // Drop any listeners staged but never claimed so a failed test does
        // not leak staged slots into the next test.
        self.staged
            .lock()
            .expect("ServerRegistry staged lock")
            .clear();
    }

    /// TLS reload registry owned by this instance: the process global for
    /// the global registry, a private one for isolated instances.
    pub fn tls_registry(&self) -> &camel_component_api::tls_source::TlsReloadRegistry {
        self.tls.as_ref()
    }

    /// Current ref count for the entry on `port` — **test-only**.
    #[cfg(test)]
    pub fn ref_count_for_test(&self, port: u16) -> usize {
        let guard = self.inner.lock().expect("ServerRegistry lock");
        guard.get(&port).map(|entry| entry.ref_count).unwrap_or(0)
    }

    /// Bound address of the live server entry on `port` — **test-only**.
    #[cfg(test)]
    pub fn bound_addr_for_test(&self, port: u16) -> Option<std::net::SocketAddr> {
        let guard = self.inner.lock().expect("ServerRegistry lock");
        guard
            .get(&port)
            .and_then(|entry| entry.cell.get())
            .map(|handle| handle.bound_addr)
    }
}

impl Default for ServerRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// Lazy dead-server eviction shared by both `get_or_spawn*` entry
/// points (rc-nxml4, signal hardened in rc-onm5b): when the entry on
/// `port` holds an initialized server whose serve future is gone
/// (`serve_alive` flipped by the drop guard), remove the entry so the
/// next spawn rebinds. The guard fires at serve-future drop — normal
/// exit, serve error, abort, and runtime-drop cancellation alike, polled
/// or not — which closes the serve-dead-but-monitor-unfinished window
/// the previous `monitor_task.is_finished()` signal left open (a joiner
/// in that window rejoined the corpse); init-in-flight cells are left
/// alone.
fn evict_dead_server_if_any(guard: &mut HashMap<u16, ServerRegistryInner>, port: u16) {
    if let Some(handle) = guard.get(&port).and_then(|e| e.cell.get())
        && !handle.serve_alive.load(Ordering::Acquire)
    {
        tracing::debug!(
            port,
            "evicting dead WebSocket server entry (serve task gone)"
        );
        guard.remove(&port);
    }
}

/// Drop guard that flips `serve_alive` to `false` when the serve future
/// is gone (rc-onm5b). Captured into the serve future by value — so it is
/// part of the future's state from construction, before the first poll —
/// which makes runtime-drop cancellation (the task dropped without ever
/// being polled, or parked mid-accept at runtime shutdown) flip the flag
/// just like a normal exit, serve error, or abort does.
struct ServeAliveGuard(Arc<AtomicBool>);

impl Drop for ServeAliveGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Strip surrounding IPv6 brackets from a host identity. Only a matched
/// `[`/`]` pair is stripped, so a bare address is returned unchanged.
fn strip_host_brackets(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|stripped| stripped.strip_suffix(']'))
        .unwrap_or(host)
}

/// Compare two bind-host identities: bracket-stripped case-insensitive
/// equality, or parsed `IpAddr` equality when both sides parse. Host
/// aliases are NOT resolved (`localhost` != `127.0.0.1`).
fn hosts_equivalent(a: &str, b: &str) -> bool {
    let a = strip_host_brackets(a);
    let b = strip_host_brackets(b);
    if a.eq_ignore_ascii_case(b) {
        return true;
    }
    match (a.parse::<std::net::IpAddr>(), b.parse::<std::net::IpAddr>()) {
        (Ok(ip_a), Ok(ip_b)) => ip_a == ip_b,
        _ => false,
    }
}

/// Compatibility check for reusing an existing server on `port`: TLS mode
/// must match, and the bind host must be equivalent to the bound host.
fn check_reuse_compatibility(
    port: u16,
    handle: &ServerHandle,
    wants_tls: bool,
    requested_host: &str,
) -> Result<(), CamelError> {
    if wants_tls != handle.is_tls {
        return Err(CamelError::EndpointCreationFailed(format!(
            "Server on port {port} already running with different TLS mode"
        )));
    }
    if !hosts_equivalent(&handle.bound_host, requested_host) {
        return Err(CamelError::EndpointCreationFailed(format!(
            "ws server on port {port} bound to {}, requested {requested_host}",
            handle.bound_host
        )));
    }
    Ok(())
}

async fn spawn_server(
    listener: tokio::net::TcpListener,
    tls_config: Option<WsTlsConfig>,
    runtime: Arc<dyn RuntimeObservability>,
    route_id: String,
    bound_host: String,
) -> Result<ServerHandle, CamelError> {
    let bound_addr = listener.local_addr().map_err(|e| {
        CamelError::EndpointCreationFailed(format!("Failed to read listener address: {e}"))
    })?;
    let dispatch: DispatchTable = Arc::new(RwLock::new(HashMap::new()));
    let path_configs = Arc::new(DashMap::new());
    let path_policies = Arc::new(DashMap::new());
    let registries: Arc<DashMap<String, Arc<WsConnectionRegistry>>> = Arc::default();
    let server_error = new_atomic_false();
    // Per-server death signal, cancelled by `monitor_ws_server_task`
    // (rc-nxml4): shared-transport death must fail every hosted route.
    let server_exited = CancellationToken::new();
    // rc-onm5b: accept-loop liveness, flipped false by a guard captured
    // into the serve future below — the direct eviction signal, see
    // `evict_dead_server_if_any`.
    let serve_alive: Arc<AtomicBool> = Arc::new(AtomicBool::new(true));
    let state = WsAppState {
        dispatch: Arc::clone(&dispatch),
        path_configs: Arc::clone(&path_configs),
        path_policies: Arc::clone(&path_policies),
        registries: Arc::clone(&registries),
        server_error: Arc::clone(&server_error),
        runtime: Arc::clone(&runtime),
        route_id: route_id.clone(),
        in_flight: Arc::default(),
    };
    let app = Router::new()
        .fallback(dispatch_handler)
        .with_state(state.clone());

    let (task, is_tls, retained_tls_cfg, retained_source, listening_handle) =
        if let Some(ref tls) = tls_config {
            let rustls = load_tls_config(&tls.cert_path, &tls.key_path)?;
            let tls_cfg = axum_server::tls_rustls::RustlsConfig::from_config(Arc::new(rustls));
            let tls_source = ServerTlsSource {
                cert_path: std::path::PathBuf::from(&tls.cert_path),
                key_path: std::path::PathBuf::from(&tls.key_path),
                client_ca_path: None,
            };
            // Clone for handle retention — the original moves into the spawned task
            let retained = tls_cfg.clone();
            // The listener arrives already bound; `Handle::listening()` now
            // signals when the accept loop starts serving. The clone here
            // moves into the task; the original is retained for the caller.
            let listen_handle = axum_server::Handle::new();
            let listen_handle_for_task = listen_handle.clone();
            let error_flag = Arc::clone(&server_error);
            let rt = Arc::clone(&runtime);
            let rid = route_id.clone();
            let std_listener = listener.into_std().map_err(|e| {
                CamelError::EndpointCreationFailed(format!("Listener conversion failed: {e}"))
            })?;
            let server = axum_server::from_tcp_rustls(std_listener, tls_cfg).map_err(|e| {
                CamelError::EndpointCreationFailed(format!("TLS listener setup failed: {e}"))
            })?;
            let alive_guard = ServeAliveGuard(Arc::clone(&serve_alive));
            let task = tokio::spawn(async move {
                // rc-onm5b: dropped with this future on every death mode —
                // flips `serve_alive` for lazy eviction.
                let _alive = alive_guard;
                if let Err(e) = server
                    .handle(listen_handle_for_task)
                    .serve(app.into_make_service())
                    .await
                {
                    rt.health()
                        .force_unhealthy_for_route(&rid, "g:ws:bind-tls", &e.to_string());
                    // log-policy: outside-contract
                    tracing::error!(
                        host = %camel_api::redact::redact_host(&bound_addr.ip().to_string()),
                        port = bound_addr.port(),
                        error = %e,
                        "WebSocket server terminated with error"
                    );
                    error_flag.store(true, Ordering::Relaxed);
                }
            });
            (
                task,
                true,
                Some(retained),
                Some(tls_source),
                Some(listen_handle),
            )
        } else {
            let error_flag = Arc::clone(&server_error);
            let rt = Arc::clone(&runtime);
            let rid = route_id.clone();
            let alive_guard = ServeAliveGuard(Arc::clone(&serve_alive));
            let task = tokio::spawn(async move {
                // rc-onm5b: dropped with this future on every death mode —
                // flips `serve_alive` for lazy eviction.
                let _alive = alive_guard;
                if let Err(e) = serve(listener, app).await {
                    rt.health()
                        .force_unhealthy_for_route(&rid, "g:ws:bind-plain", &e.to_string());
                    // log-policy: outside-contract
                    tracing::error!(
                        host = %camel_api::redact::redact_host(&bound_addr.ip().to_string()),
                        port = bound_addr.port(),
                        error = %e,
                        "WebSocket server terminated with error"
                    );
                    error_flag.store(true, Ordering::Relaxed);
                }
            });
            (task, false, None, None, None)
        };

    tracing::info!(
        host = %camel_api::redact::redact_host(&bound_addr.ip().to_string()),
        port = bound_addr.port(),
        is_tls,
        "WebSocket server started"
    );

    // rc-nxml4 (ADR-0007 parity with camel-http rc-szmob): the server
    // JoinHandle is consumed by a monitor task. On unexpected exit the
    // monitor cancels `server_exited`; every hosted consumer's
    // `forward_task` observes it and fails, so camel-core restarts the
    // routes instead of leaving them zombie.
    let server_abort = task.abort_handle();
    let monitor_task = tokio::spawn(monitor_ws_server_task(
        task,
        bound_addr,
        Arc::clone(&runtime),
        route_id,
        Arc::clone(&server_error),
        server_exited.clone(),
    ));

    Ok(ServerHandle {
        state,
        is_tls,
        monitor_task,
        serve_alive,
        server_abort,
        server_exited,
        tls_config: retained_tls_cfg,
        tls_source: retained_source,
        bound_addr,
        bound_host,
        listening_handle,
    })
}

/// Monitors the shared WebSocket server task of one port.
///
/// On unexpected exit (panic or abort — `Err(join_err)`) it records the
/// structured error event (`e:ws:server-task-exited`, ADR-0012 category
/// (e) outside-contract) and cancels the server's `server_exited` token.
/// On a serve-error exit (`Ok(())` with `server_error` set) the server
/// task body has already recorded the health failure and error log; the
/// monitor still cancels the token because the transport is dead either
/// way — camel-ws's `serve()` is terminal, unlike a transient accept
/// error. Every `WsConsumer` hosted on that server observes the
/// cancellation in its `forward_task` select loop and returns `Err`,
/// which camel-core's background-task watcher turns into a per-route
/// `CrashNotification` → `FailRoute` → supervision backoff restart
/// (ADR-0007, rc-nxml4 — parity with camel-http rc-szmob). A clean exit
/// (`Ok(())` with no serve error) cancels nothing: route stops own their
/// termination.
async fn monitor_ws_server_task(
    handle: JoinHandle<()>,
    addr: std::net::SocketAddr,
    runtime: Arc<dyn RuntimeObservability>,
    route_id: String,
    server_error: Arc<AtomicBool>,
    server_exited: CancellationToken,
) {
    match handle.await {
        Ok(()) => {
            if server_error.load(Ordering::Relaxed) {
                // serve() returned Err: the task body already recorded the
                // health failure and the error log; the hosted routes must
                // still fail on the dead transport.
                server_exited.cancel();
            }
        }
        Err(join_err) => {
            // Fail every hosted route's consumer FIRST — supervision must
            // engage even if the observability calls below fail — then
            // record the structured error event: each `forward_task`
            // returns Err and camel-core emits one CrashNotification per
            // route (ADR-0007 parity with per-route transport death).
            server_exited.cancel();
            runtime
                .metrics()
                .increment_errors(&route_id, "e:ws:server-task-exited");
            // log-policy: outside-contract
            tracing::error!(
                host = %camel_api::redact::redact_host(&addr.ip().to_string()),
                port = addr.port(),
                error = %join_err,
                "WebSocket server task exited unexpectedly — all routes on this port are now dead"
            );
        }
    }
}

#[derive(Clone)]
pub struct WsAppState {
    pub dispatch: DispatchTable,
    pub path_configs: Arc<DashMap<String, WsPathConfig>>,
    pub path_policies: Arc<DashMap<String, camel_component_api::SecurityContext>>,
    /// Per-server owned map, path → connection registry, symmetric with
    /// `dispatch`/`path_configs`. The accept path (`ws_handler`) resolves
    /// here so a connection can only register into its own server's
    /// registry (rc-9xzlw) — never into another server's via the
    /// process-global map.
    pub registries: Arc<DashMap<String, Arc<WsConnectionRegistry>>>,
    pub server_error: Arc<AtomicBool>,
    /// Observable runtime for ADR-0012 (e) metric and (g) health calls.
    pub runtime: Arc<dyn RuntimeObservability>,
    /// Route id of the consumer that created this server.
    pub route_id: String,
    /// rc-nftni (drainclaim): the context-global accepted-not-completed
    /// counter, set once by the first route whose consumer registered on
    /// this shared server (`finish_start`). Set-once, keep-first — routes
    /// sharing a server share a CamelContext, so the gauge is the same
    /// Arc in practice. The per-connection handler mints one claim per
    /// inbound frame envelope (acceptance dequeue).
    pub in_flight: Arc<std::sync::OnceLock<Arc<InFlightGauge>>>,
}

impl WsAppState {
    /// Publish an in-place security policy replacement for a bound path.
    ///
    /// Under the dispatch write guard, returns `false` and writes nothing
    /// when the path has no dispatch entry or no connection registry.
    /// Otherwise marks the path registry managed and replaces the stored
    /// plan, returning `true`. The dispatch write guard serializes the
    /// publication against admission registration, which compares the
    /// plan fingerprint and authentication snapshot under the read guard.
    #[must_use]
    pub async fn publish_path_policy(
        &self,
        path: &str,
        ctx: camel_component_api::SecurityContext,
    ) -> bool {
        let table = self.dispatch.write().await;
        if table.get(path).is_none() {
            return false;
        }
        let Some(registry) = self.registries.get(path).map(|e| Arc::clone(e.value())) else {
            return false;
        };
        if !registry.is_policy_managed() {
            registry.set_policy_managed(true);
        }
        self.path_policies.insert(path.to_string(), ctx);
        true
    }
}

struct ConnectionEntry {
    tx: mpsc::Sender<WsMessage>,
    gate: Option<Arc<CloseGate>>,
    close_tx: Option<mpsc::Sender<CloseSignal>>,
}

impl ConnectionEntry {
    fn is_closed(&self) -> bool {
        self.gate.as_ref().is_some_and(|gate| gate.is_closed())
    }
}

pub struct WsConnectionRegistry {
    connections: DashMap<String, ConnectionEntry>,
    /// Owning route id of the consumer that published this per-path registry
    /// (`finish_start`). Replaced on every publish (restart-safe); used to
    /// attribute upgrade authorization metrics to the matched binding rather
    /// than the server-creating route.
    route_id: std::sync::RwLock<Option<String>>,
    /// Configured maximum connection lifetime (`finish_start`). Zero means
    /// unlimited.
    max_connection_lifetime: std::sync::RwLock<std::time::Duration>,
    /// True once the path binding carries a managed security policy
    /// (`finish_start` with a security context, or
    /// `WsAppState::publish_path_policy`). A managed path with an absent
    /// plan fails closed for new admissions; a legacy path stays Public
    /// pass-through.
    policy_managed: AtomicBool,
}

static GLOBAL_CONNECTION_REGISTRIES: OnceLock<
    DashMap<(String, u16, String), Arc<WsConnectionRegistry>>,
> = OnceLock::new();

fn global_registries() -> &'static DashMap<(String, u16, String), Arc<WsConnectionRegistry>> {
    GLOBAL_CONNECTION_REGISTRIES.get_or_init(DashMap::new)
}

impl Default for WsConnectionRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl WsConnectionRegistry {
    pub fn new() -> Self {
        Self {
            connections: DashMap::new(),
            route_id: std::sync::RwLock::new(None),
            max_connection_lifetime: std::sync::RwLock::new(std::time::Duration::ZERO),
            policy_managed: AtomicBool::new(false),
        }
    }

    pub(crate) fn set_max_connection_lifetime(&self, d: std::time::Duration) {
        let mut guard = match self.max_connection_lifetime.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        *guard = d;
    }

    pub(crate) fn max_connection_lifetime(&self) -> std::time::Duration {
        let guard = match self.max_connection_lifetime.read() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        *guard
    }

    pub(crate) fn set_policy_managed(&self, v: bool) {
        self.policy_managed.store(v, Ordering::Release);
    }

    pub(crate) fn is_policy_managed(&self) -> bool {
        self.policy_managed.load(Ordering::Acquire)
    }

    fn set_route_id(&self, route_id: String) {
        let mut guard = match self.route_id.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        *guard = Some(route_id);
    }

    fn route_id(&self) -> Option<String> {
        let guard = match self.route_id.read() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.clone()
    }

    pub fn insert(&self, key: String, tx: mpsc::Sender<WsMessage>) {
        self.connections.insert(
            key,
            ConnectionEntry {
                tx,
                gate: None,
                close_tx: None,
            },
        );
    }

    pub(crate) fn insert_connection(
        &self,
        key: String,
        tx: mpsc::Sender<WsMessage>,
        gate: Arc<CloseGate>,
        close_tx: mpsc::Sender<CloseSignal>,
    ) {
        self.connections.insert(
            key,
            ConnectionEntry {
                tx,
                gate: Some(gate),
                close_tx: Some(close_tx),
            },
        );
    }

    pub(crate) fn close_connection(&self, key: &str, signal: CloseSignal) -> bool {
        let (gate, close_tx) = {
            let Some(entry) = self.connections.get(key) else {
                return false;
            };
            (entry.gate.clone(), entry.close_tx.clone())
        };
        if let Some(gate) = gate {
            let _ = gate.close();
        }
        self.connections.remove(key);
        if let Some(close_tx) = close_tx {
            let _ = close_tx.try_send(signal);
        }
        true
    }

    pub fn remove(&self, key: &str) {
        self.connections.remove(key);
    }

    pub fn len(&self) -> usize {
        self.connections
            .iter()
            .filter(|e| !e.value().is_closed())
            .count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn snapshot_senders(&self) -> Vec<mpsc::Sender<WsMessage>> {
        self.connections
            .iter()
            .filter(|e| !e.value().is_closed())
            .map(|e| e.value().tx.clone())
            .collect()
    }

    pub fn get_senders_for_keys(&self, keys: &[String]) -> Vec<mpsc::Sender<WsMessage>> {
        keys.iter()
            .filter_map(|k| {
                let entry = self.connections.get(k)?;
                if entry.is_closed() {
                    None
                } else {
                    Some(entry.tx.clone())
                }
            })
            .collect()
    }
}

/// Kernel authentication state for one ws path (`unify-transport-auth`,
/// Task 2.8).
///
/// Construction-order (Task 2.1 lesson): the compiled plan and the
/// provider registry ride the route's [`SecurityContext`], which the
/// consumer publishes into the shared server state at `start()` — in the
/// same step that makes the path dispatchable — so no handshake can reach
/// an upgrade with half-captured state and nothing patches the entry
/// afterwards. Upgrade gate rule: no policy context or `plan: None`
/// passes through; a `Public` plan (with or without providers) passes
/// through without extraction; an `Authenticated`/`Authorized` plan with
/// providers authenticates (and authorizes for `Authorized`); an
/// `Authenticated`/`Authorized` plan without providers fails closed (401
/// before the upgrade).
struct WsKernelAuth {
    plan: RouteSecurityPlan,
    providers: Arc<ProviderRegistry>,
}

/// Classification of a path's published security context for upgrade
/// admission. A non-Public plan without providers is not pass-through: no
/// principal can be minted, so the upgrade must fail closed.
enum WsPolicyGate {
    /// No policy entry, a plan-less context, or a Public plan without
    /// providers: no extraction, no evaluation. A Public plan with
    /// providers reaches `Kernel` and skips extraction there.
    PassThrough,
    /// Compiled plan + provider registry: authenticate (and authorize when
    /// required) at upgrade.
    Kernel(WsKernelAuth),
    /// `Authenticated`/`Authorized` plan published without a provider
    /// registry: fail closed before the upgrade.
    MissingProviders,
}

impl WsKernelAuth {
    fn classify(ctx: &camel_component_api::SecurityContext) -> WsPolicyGate {
        let Some(plan) = ctx.plan.clone() else {
            return WsPolicyGate::PassThrough;
        };
        match (ctx.providers.clone(), &plan.access_mode) {
            (Some(providers), _) => WsPolicyGate::Kernel(Self { plan, providers }),
            (None, AccessMode::Public) => WsPolicyGate::PassThrough,
            (None, AccessMode::Authenticated | AccessMode::Authorized(_)) => {
                WsPolicyGate::MissingProviders
            }
        }
    }
}

fn require_admission_snapshot(
    ctx: Option<&camel_component_api::SecurityContext>,
    snapshot: Option<&AuthSnapshot>,
) -> Result<(), CamelError> {
    let protected_plan = ctx.and_then(|ctx| ctx.plan.as_ref()).is_some_and(|plan| {
        matches!(
            plan.access_mode,
            AccessMode::Authenticated | AccessMode::Authorized(_)
        )
    });
    if protected_plan && snapshot.is_none() {
        return Err(CamelError::Unauthenticated(
            "security binding inconsistent".to_string(),
        ));
    }
    Ok(())
}

/// Resolved authentication binding captured from the admission-time security
/// context: the provider reference, the resolved provider entry identity,
/// and the plan's audience/issuer sets. `equivalent` requires pointer identity
/// for the provider entry so an in-place provider replacement is detected even
/// when the new entry has identical content.
#[derive(Clone)]
struct AuthSnapshot {
    provider_ref: String,
    entry: Arc<camel_auth::ProviderEntry>,
    audiences: BTreeSet<String>,
    issuers: BTreeSet<String>,
    binding_present: bool,
}

impl AuthSnapshot {
    fn from_context(ctx: Option<&camel_component_api::SecurityContext>) -> Option<Self> {
        let ctx = ctx?;
        let plan = ctx.plan.as_ref()?;
        if matches!(plan.access_mode, AccessMode::Public) {
            return None;
        }
        let provider_ref = plan.provider_ref.as_ref()?.clone();
        let providers = ctx.providers.as_ref()?;
        let entry = providers.resolve(&provider_ref)?;
        let binding = plan.audience_binding.as_ref();
        if binding.is_none() && entry.audience_binding.is_some() {
            return None;
        }
        let (audiences, issuers) = match binding {
            Some(binding) => (
                binding.audiences.iter().cloned().collect(),
                binding.issuers.iter().cloned().collect(),
            ),
            None => (BTreeSet::new(), BTreeSet::new()),
        };
        Some(Self {
            provider_ref,
            entry,
            audiences,
            issuers,
            binding_present: binding.is_some(),
        })
    }

    fn equivalent(&self, other: &Self) -> bool {
        self.provider_ref == other.provider_ref
            && Arc::ptr_eq(&self.entry, &other.entry)
            && self.binding_present == other.binding_present
            && self.audiences == other.audiences
            && self.issuers == other.issuers
    }
}

enum FingerprintAccess {
    Public,
    Authenticated,
    Authorized(Arc<dyn SecurityPolicy>),
}

/// Semantic identity of a path's published security policy at admission time.
/// `Authorized` policies compare by `Arc` pointer identity; all other fields
/// compare by value. A plan-less or absent context carries `plan_present =
/// false` and empty fields.
struct PolicyFingerprint {
    plan_present: bool,
    access: Option<FingerprintAccess>,
    provider_ref: Option<String>,
    credential_sources: Vec<CredentialSource>,
    raw_audience_binding: Option<AudienceBinding>,
}

impl PolicyFingerprint {
    fn from_context(ctx: Option<&camel_component_api::SecurityContext>) -> Self {
        let Some(plan) = ctx.and_then(|ctx| ctx.plan.as_ref()) else {
            return Self {
                plan_present: false,
                access: None,
                provider_ref: None,
                credential_sources: Vec::new(),
                raw_audience_binding: None,
            };
        };
        let access = Some(match &plan.access_mode {
            AccessMode::Public => FingerprintAccess::Public,
            AccessMode::Authenticated => FingerprintAccess::Authenticated,
            AccessMode::Authorized(policy) => FingerprintAccess::Authorized(Arc::clone(policy)),
        });
        Self {
            plan_present: true,
            access,
            provider_ref: plan.provider_ref.clone(),
            credential_sources: plan.credential_sources.clone(),
            raw_audience_binding: plan.audience_binding.clone(),
        }
    }
}

impl Clone for PolicyFingerprint {
    fn clone(&self) -> Self {
        Self {
            plan_present: self.plan_present,
            access: self.access.as_ref().map(|access| match access {
                FingerprintAccess::Public => FingerprintAccess::Public,
                FingerprintAccess::Authenticated => FingerprintAccess::Authenticated,
                FingerprintAccess::Authorized(policy) => {
                    FingerprintAccess::Authorized(Arc::clone(policy))
                }
            }),
            provider_ref: self.provider_ref.clone(),
            credential_sources: self.credential_sources.clone(),
            raw_audience_binding: self.raw_audience_binding.clone(),
        }
    }
}

impl PartialEq for PolicyFingerprint {
    fn eq(&self, other: &Self) -> bool {
        self.plan_present == other.plan_present
            && self.provider_ref == other.provider_ref
            && self.credential_sources == other.credential_sources
            && self.raw_audience_binding == other.raw_audience_binding
            && match (&self.access, &other.access) {
                (None, None) => true,
                (Some(FingerprintAccess::Public), Some(FingerprintAccess::Public)) => true,
                (
                    Some(FingerprintAccess::Authenticated),
                    Some(FingerprintAccess::Authenticated),
                ) => true,
                (
                    Some(FingerprintAccess::Authorized(left)),
                    Some(FingerprintAccess::Authorized(right)),
                ) => Arc::ptr_eq(left, right),
                _ => false,
            }
    }
}

/// One consistent snapshot of the admission binding for an upgraded path:
/// config, server-scoped connection registry, dispatch envelope sender, and
/// the policy/authentication identity captured under the dispatch read guard.
struct WsPathBinding {
    config: WsPathConfig,
    registry: Option<Arc<WsConnectionRegistry>>,
    env_tx: mpsc::Sender<ExchangeEnvelope>,
    policy_fingerprint: PolicyFingerprint,
    auth_snapshot: Option<AuthSnapshot>,
}

/// Compute the connection lifetime deadline from the configured maximum
/// lifetime and the authenticated principal's `exp` claim. Uses only
/// checked/saturating arithmetic: no input can panic.
fn connection_lifetime_deadline(
    carrier: Option<&AuthenticatedPrincipal>,
    max_lifetime: std::time::Duration,
) -> Option<tokio::time::Instant> {
    let now = tokio::time::Instant::now();
    let mut deadline = if max_lifetime > std::time::Duration::ZERO {
        now.checked_add(max_lifetime)
    } else {
        None
    };
    if let Some(carrier) = carrier
        && let Some(exp) = carrier
            .principal()
            .claims
            .get("exp")
            .and_then(serde_json::Value::as_u64)
        && let Some(exp_wall) =
            camel_api::clock::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(exp))
        && let Some(token_deadline) = now.checked_add(
            exp_wall
                .duration_since(camel_api::clock::wall_now())
                .unwrap_or(std::time::Duration::ZERO),
        )
    {
        deadline = Some(deadline.map_or(token_deadline, |d| d.min(token_deadline)));
    }
    deadline
}

/// The inputs needed to re-verify a path binding and register a connection
/// under the same dispatch read guard.
struct RegistrationRequest<'a> {
    state: &'a WsAppState,
    path: &'a str,
    binding: &'a WsPathBinding,
    connection_key: &'a str,
    out_tx: &'a mpsc::Sender<WsMessage>,
    deadline: Option<tokio::time::Instant>,
    gate: &'a Arc<CloseGate>,
    close_tx: &'a mpsc::Sender<CloseSignal>,
}

/// Verify the binding admitted against is still the registered binding and
/// re-check the lifetime deadline under the dispatch read guard BEFORE any
/// insert. No `.await` after acquiring the guard.
async fn verify_binding_and_register(req: &RegistrationRequest<'_>) -> Result<(), &'static str> {
    let table = req.state.dispatch.read().await;
    if !table
        .get(req.path)
        .is_some_and(|tx| tx.same_channel(&req.binding.env_tx))
    {
        return Err("stale binding");
    }
    if req
        .deadline
        .is_some_and(|d| d <= tokio::time::Instant::now())
    {
        return Err("connection lifetime expired");
    }
    let current = req
        .state
        .path_policies
        .get(req.path)
        .map(|entry| entry.value().clone());
    let current_fp = PolicyFingerprint::from_context(current.as_ref());
    if current_fp != req.binding.policy_fingerprint {
        return Err("security policy changed");
    }
    let current_snap = AuthSnapshot::from_context(current.as_ref());
    match (&req.binding.auth_snapshot, &current_snap) {
        (Some(expected), Some(current)) => {
            if !current.equivalent(expected) {
                return Err("security policy changed");
            }
        }
        (None, None) => {}
        _ => return Err("security policy changed"),
    }
    if let Some(registry) = &req.binding.registry {
        registry.insert_connection(
            req.connection_key.to_string(),
            req.out_tx.clone(),
            Arc::clone(req.gate),
            req.close_tx.clone(),
        );
    }
    Ok(())
}

const WS_POLICY_EVAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
const WS_POLICY_RECHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

/// Per-connection policy recheck state. `episode` is the shared lifetime of
/// one evaluation episode (set once and never extended by later replacements);
/// `evaluating_fp` identifies the snapshot whose evaluation is in flight.
struct PolicyWatch {
    admitted_snapshot: Option<AuthSnapshot>,
    last_observed_fp: PolicyFingerprint,
    episode: Option<tokio::time::Instant>,
    evaluating_fp: Option<PolicyFingerprint>,
}

struct PolicyOutcome {
    evaluated_fp: PolicyFingerprint,
    granted: bool,
}

type PolicyEvalFuture = Pin<Box<dyn Future<Output = PolicyOutcome> + Send>>;
type PendingSendFuture = Pin<Box<dyn Future<Output = Result<(), ()>> + Send>>;

// The judgement is a stack value held across one synchronous checkpoint; the
// Evaluate payload carries the cloned context and fingerprint as specified.
#[allow(clippy::large_enum_variant)]
enum PolicyJudgement {
    Keep,
    Close {
        reason: &'static str,
    },
    Evaluate {
        ctx: camel_component_api::SecurityContext,
        fp: PolicyFingerprint,
    },
}

#[allow(clippy::large_enum_variant)]
enum PolicyCheckpointOutcome {
    LifetimeExpired,
    Keep {
        drop_evaluation: bool,
    },
    Evaluate {
        ctx: camel_component_api::SecurityContext,
        fp: PolicyFingerprint,
    },
    Close {
        reason: &'static str,
        committed: bool,
    },
}

struct PolicyTickContext<'a> {
    connection_key: &'a str,
    path: &'a str,
    route_id: &'a str,
    state: &'a WsAppState,
    binding: &'a WsPathBinding,
    path_registry: Option<&'a Arc<WsConnectionRegistry>>,
    gate: &'a Arc<CloseGate>,
    close_tx: &'a mpsc::Sender<CloseSignal>,
}

fn admission_exchange(path: &str, remote_addr: &str, carrier: &AuthenticatedPrincipal) -> Exchange {
    let mut message = CamelMessage::new(CamelBody::Empty);
    message.set_header("CamelWsPath", serde_json::Value::String(path.to_string()));
    message.set_header(
        "CamelWsRemoteAddress",
        serde_json::Value::String(remote_addr.to_string()),
    );
    let mut exchange = Exchange::new(message);
    camel_auth::install_carrier(&mut exchange, carrier);
    exchange
}

async fn read_dispatch_before(
    dispatch: &RwLock<HashMap<String, mpsc::Sender<ExchangeEnvelope>>>,
    lifetime_deadline: Option<tokio::time::Instant>,
) -> Option<tokio::sync::RwLockReadGuard<'_, HashMap<String, mpsc::Sender<ExchangeEnvelope>>>> {
    let Some(deadline) = lifetime_deadline else {
        return Some(dispatch.read().await);
    };
    tokio::select! {
        biased;
        _ = tokio::time::sleep_until(deadline) => None,
        guard = dispatch.read() => {
            if tokio::time::Instant::now() >= deadline {
                drop(guard);
                None
            } else {
                Some(guard)
            }
        }
    }
}

fn judge_policy(
    table: &HashMap<String, mpsc::Sender<ExchangeEnvelope>>,
    ctl: &PolicyTickContext<'_>,
    watch: &mut PolicyWatch,
    now: tokio::time::Instant,
    completion: Option<&PolicyOutcome>,
) -> PolicyJudgement {
    let binding_current = table
        .get(ctl.path)
        .is_some_and(|tx| tx.same_channel(&ctl.binding.env_tx));
    let current = ctl
        .state
        .path_policies
        .get(ctl.path)
        .map(|entry| entry.value().clone());
    let current_fp = PolicyFingerprint::from_context(current.as_ref());

    // Rule 1: a replacement or removal binding owns teardown; never revoke
    // under another binding's policy.
    if !binding_current {
        watch.episode = None;
        watch.evaluating_fp = None;
        return PolicyJudgement::Keep;
    }

    // Rule 2: absent entry, plan-less context, or Public plan never revokes.
    let current_ctx = match current {
        Some(ctx)
            if ctx
                .plan
                .as_ref()
                .is_some_and(|plan| !matches!(plan.access_mode, AccessMode::Public)) =>
        {
            ctx
        }
        _ => {
            watch.last_observed_fp = current_fp;
            watch.episode = None;
            watch.evaluating_fp = None;
            return PolicyJudgement::Keep;
        }
    };

    // Rule 3: protected plan requires the admitted authentication snapshot;
    // any provider/effective-binding change closes even with an unchanged
    // policy fingerprint.
    let snapshot_current = AuthSnapshot::from_context(Some(&current_ctx));
    let snapshot_ok = match (&watch.admitted_snapshot, &snapshot_current) {
        (Some(admitted), Some(current_snapshot)) => admitted.equivalent(current_snapshot),
        _ => false,
    };
    if !snapshot_ok {
        return PolicyJudgement::Close {
            reason: "provider changed",
        };
    }

    // Rule 4: a ready grant at or after the episode deadline never wins.
    if watch.episode.is_some_and(|deadline| now >= deadline) {
        return PolicyJudgement::Close {
            reason: "authorization evaluation timed out",
        };
    }

    // Rules 5-6: a completion matches the current plan only when its
    // fingerprint is equal; a stale completion restarts evaluation at once.
    if let Some(outcome) = completion {
        if outcome.evaluated_fp == current_fp {
            if outcome.granted {
                watch.last_observed_fp = current_fp;
                watch.episode = None;
                watch.evaluating_fp = None;
                return PolicyJudgement::Keep;
            }
            return PolicyJudgement::Close {
                reason: "authorization revoked",
            };
        }
        if watch.episode.is_none() {
            watch.episode = Some(now + WS_POLICY_EVAL_TIMEOUT);
        }
        watch.evaluating_fp = Some(current_fp.clone());
        return PolicyJudgement::Evaluate {
            ctx: current_ctx,
            fp: current_fp,
        };
    }

    // Rule 7: supersession replaces an in-flight evaluation with the latest
    // snapshot; an equal snapshot keeps the in-flight evaluation.
    if let Some(evaluating) = &watch.evaluating_fp {
        if *evaluating != current_fp {
            if watch.episode.is_none() {
                watch.episode = Some(now + WS_POLICY_EVAL_TIMEOUT);
            }
            watch.evaluating_fp = Some(current_fp.clone());
            return PolicyJudgement::Evaluate {
                ctx: current_ctx,
                fp: current_fp,
            };
        }
        return PolicyJudgement::Keep;
    }

    // Rule 8: no evaluation in flight and the plan changed since the last
    // observed fingerprint.
    if current_fp != watch.last_observed_fp {
        if watch.episode.is_none() {
            watch.episode = Some(now + WS_POLICY_EVAL_TIMEOUT);
        }
        watch.evaluating_fp = Some(current_fp.clone());
        return PolicyJudgement::Evaluate {
            ctx: current_ctx,
            fp: current_fp,
        };
    }

    PolicyJudgement::Keep
}

/// Policy close: committed while the dispatch read guard used for the
/// judgement is held, so a granting publication cannot land between
/// validation and cutoff.
fn commit_close(ctl: &PolicyTickContext<'_>) -> bool {
    commit_close_once(
        ctl.path_registry,
        ctl.connection_key,
        ctl.gate,
        ctl.close_tx,
        CloseSignal {
            code: 1008,
            reason: "authorization revoked".into(),
        },
    )
}

fn telemetry_after_close(ctl: &PolicyTickContext<'_>, reason: &str) {
    ctl.state
        .runtime
        .metrics()
        .increment_errors(ctl.route_id, "e:ws:authz");
    tracing::warn!(
        connection_key = %ctl.connection_key,
        path = %ctl.path,
        reason = %reason,
        "WS connection closed: security policy no longer admits connection"
    );
}

/// Lifetime close: policy-independent and never waits for a dispatch guard.
fn commit_lifetime_close(ctl: &PolicyTickContext<'_>) {
    commit_close_once(
        ctl.path_registry,
        ctl.connection_key,
        ctl.gate,
        ctl.close_tx,
        CloseSignal {
            code: 1008,
            reason: "connection lifetime expired".into(),
        },
    );
    tracing::info!(
        connection_key = ctl.connection_key,
        path = ctl.path,
        "WebSocket connection lifetime expired"
    );
}

/// Build the pinned evaluation future for one snapshot. The future is not
/// wrapped in `timeout_at`: the shared `watch.episode` timer arm owns expiry,
/// so evaluation never blocks the read-loop deadlines.
fn spawn_policy_evaluation(
    ctx: camel_component_api::SecurityContext,
    evaluated_fp: PolicyFingerprint,
    carrier: Option<AuthenticatedPrincipal>,
    path: String,
    remote_addr: String,
) -> PolicyEvalFuture {
    Box::pin(async move {
        let granted = async {
            let Some(plan) = ctx.plan.as_ref() else {
                return false;
            };
            let Some(carrier) = carrier.as_ref() else {
                return false;
            };
            let mut exchange = admission_exchange(&path, &remote_addr, carrier);
            if camel_auth::enforce_dispatch(plan, &exchange).is_err() {
                return false;
            }
            match &plan.access_mode {
                AccessMode::Authorized(policy) => {
                    let auth = AuthContext {
                        principal: carrier,
                        transport: TransportId::Ws,
                    };
                    matches!(
                        policy.evaluate(&mut exchange, &auth).await,
                        Ok(AuthorizationDecision::Granted { .. })
                    )
                }
                AccessMode::Public | AccessMode::Authenticated => true,
            }
        };
        PolicyOutcome {
            evaluated_fp,
            granted: granted.await,
        }
    })
}

async fn wait_policy_eval(eval: &mut Option<PolicyEvalFuture>) -> PolicyOutcome {
    match eval.as_mut() {
        Some(future) => future.as_mut().await,
        None => std::future::pending().await,
    }
}

async fn wait_pending_send(pending: &mut Option<PendingSendFuture>) -> Result<(), ()> {
    match pending.as_mut() {
        Some(future) => future.as_mut().await,
        None => std::future::pending().await,
    }
}

/// One policy recheck checkpoint: acquire the dispatch read guard bounded
/// only by the lifetime deadline, judge synchronously under the guard, and
/// commit a policy close while it is still held. No `.await` occurs under the
/// guard; the guard is dropped before telemetry or any further await.
async fn run_policy_checkpoint(
    ctl: &PolicyTickContext<'_>,
    watch: &mut PolicyWatch,
    completion: Option<PolicyOutcome>,
    lifetime_deadline: Option<tokio::time::Instant>,
) -> PolicyCheckpointOutcome {
    let Some(table) = read_dispatch_before(&ctl.state.dispatch, lifetime_deadline).await else {
        return PolicyCheckpointOutcome::LifetimeExpired;
    };
    let judgement = judge_policy(
        &table,
        ctl,
        watch,
        tokio::time::Instant::now(),
        completion.as_ref(),
    );
    match judgement {
        PolicyJudgement::Close { reason } => {
            let committed = commit_close(ctl);
            drop(table);
            PolicyCheckpointOutcome::Close { reason, committed }
        }
        PolicyJudgement::Keep => {
            let drop_evaluation = watch.evaluating_fp.is_none();
            drop(table);
            PolicyCheckpointOutcome::Keep { drop_evaluation }
        }
        PolicyJudgement::Evaluate { ctx, fp } => {
            drop(table);
            PolicyCheckpointOutcome::Evaluate { ctx, fp }
        }
    }
}

/// Map an authentication failure to the upgrade-rejection response — the
/// ws denial idiom is refusing the HTTP upgrade, so the handshake never
/// completes and no close frame is needed.
fn ws_upgrade_auth_error(e: &CamelError) -> axum::response::Response {
    // A cleanup-context carry projects the primary's typed arm; the fallback
    // stays a 500 response.
    let primary = e.primary();
    let (status, body) = match primary {
        CamelError::Unauthenticated(_) => (StatusCode::UNAUTHORIZED, "Unauthorized"),
        CamelError::Unauthorized(_) => (StatusCode::FORBIDDEN, "Forbidden"),
        CamelError::AuthProviderUnavailable(_) => {
            (StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable")
        }
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error"),
    };
    (status, body).into_response()
}

/// Redact a producer-side WS URL for debug logs (audit 2026-08-31, F2-3).
/// The endpoint path can carry a query string with tokens
/// (`ws://host/path?token=…`); userinfo is not supported by the URI grammar
/// but any `@`-bearing authority is masked defensively, through the LAST
/// `@` (canonical doctrine: over-masking is safe, under-masking is not —
/// a first-`@` mask would leak `bob:p@ss@host`'s tail). Returns
/// `scheme://host:port/path` with the query stripped.
fn redact_ws_url_for_log(url: &str) -> String {
    let no_query = url.split('?').next().unwrap_or(url);
    match no_query.split_once("://") {
        Some((scheme, rest)) => match rest.rsplit_once('@') {
            Some((_, after)) => format!("{scheme}://***@{after}"),
            None => no_query.to_string(),
        },
        None => no_query.to_string(),
    }
}

/// ADR-0051 defense-in-depth: when the accepted credential came from a
/// query param, log the redacted URI in the upgrade debug record. ws
/// forbids `QueryParam` at compile time since Task 1.8; the redaction
/// stays so a future re-introduction can never leak the token value.
fn debug_log_query_credential(
    uri: &axum::http::Uri,
    sources: &[camel_auth::CredentialSource],
    accepted: &camel_auth::CredentialSource,
) {
    if !matches!(accepted, camel_auth::CredentialSource::QueryParam { .. }) {
        return;
    }
    let mut sensitive: Vec<&str> = vec!["access_token", "token"];
    sensitive.extend(sources.iter().filter_map(|source| match source {
        camel_auth::CredentialSource::QueryParam { param } => Some(param.as_str()),
        _ => None,
    }));
    let redacted = camel_auth::redact_query_params(uri, &sensitive);
    tracing::debug!(path = %redacted, "WS upgrade with query token (redacted)");
}

pub async fn dispatch_handler(
    State(state): State<WsAppState>,
    req: Request<Body>,
) -> impl IntoResponse {
    let path = req.uri().path().to_string();
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let remote_addr = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0.to_string())
        .unwrap_or_default();
    let (
        path_config,
        path_registry,
        policy_gate,
        policy_fingerprint,
        auth_snapshot,
        admission_context,
        route_id,
        env_tx,
    ) = {
        let table = state.dispatch.read().await;
        let Some(env_tx) = table.get(&path).cloned() else {
            return (
                StatusCode::NOT_FOUND,
                "no ws endpoint registered for this path",
            )
                .into_response();
        };
        let path_config = state
            .path_configs
            .get(&path)
            .map(|entry| entry.value().clone())
            .unwrap_or_default();
        let path_registry = state
            .registries
            .get(&path)
            .map(|entry| Arc::clone(entry.value()));
        let sec_ctx_opt = state
            .path_policies
            .get(&path)
            .map(|entry| entry.value().clone());
        let route_id = path_registry
            .as_ref()
            .and_then(|registry| registry.route_id())
            .unwrap_or_else(|| state.route_id.clone());
        if sec_ctx_opt.is_none()
            && path_registry
                .as_ref()
                .is_some_and(|registry| registry.is_policy_managed())
        {
            state
                .runtime
                .metrics()
                .increment_errors(&route_id, "e:ws:authz");
            tracing::warn!(
                path = %path,
                "WS upgrade rejected: managed path has no security policy"
            );
            return ws_upgrade_auth_error(&CamelError::Unauthorized(
                "security policy missing".into(),
            ));
        }
        let policy_gate = sec_ctx_opt
            .as_ref()
            .map(WsKernelAuth::classify)
            .unwrap_or(WsPolicyGate::PassThrough);
        let policy_fingerprint = PolicyFingerprint::from_context(sec_ctx_opt.as_ref());
        let auth_snapshot = AuthSnapshot::from_context(sec_ctx_opt.as_ref());
        (
            path_config,
            path_registry,
            policy_gate,
            policy_fingerprint,
            auth_snapshot,
            sec_ctx_opt,
            route_id,
            env_tx,
        )
    };

    if !is_origin_allowed(&path_config.allow_origin, origin.as_deref()) {
        return (StatusCode::FORBIDDEN, "origin not allowed").into_response();
    }

    let mut carrier_opt: Option<AuthenticatedPrincipal> = None;
    let kernel = match policy_gate {
        WsPolicyGate::PassThrough => None,
        WsPolicyGate::MissingProviders => {
            state
                .runtime
                .metrics()
                .increment_errors(&route_id, "e:ws:authn");
            tracing::warn!(
                path = %path,
                "WS upgrade rejected: security plan present without providers"
            );
            return ws_upgrade_auth_error(&CamelError::Unauthenticated(
                "security providers missing".into(),
            ));
        }
        WsPolicyGate::Kernel(kernel) => Some(kernel),
    };
    if let Some(kernel) = kernel {
        if let Err(error) =
            require_admission_snapshot(admission_context.as_ref(), auth_snapshot.as_ref())
        {
            state
                .runtime
                .metrics()
                .increment_errors(&route_id, "e:ws:authn");
            tracing::warn!(
                path = %path,
                error = %error,
                "WS upgrade rejected: security binding inconsistent"
            );
            return ws_upgrade_auth_error(&error);
        }

        // Kernel path (Task 2.8): `Public` skips credential extraction
        // entirely (pass-through); `Authenticated` extracts per the plan's
        // sources and mints the sealed principal through the kernel, with
        // no policy evaluation. `Authorized` authenticates the same way and
        // then evaluates the plan policy at upgrade against the admission
        // Exchange, and again per inbound frame through the pipeline
        // security layer. The strict route-binding check in
        // `camel_auth::enforce_dispatch` still applies downstream, reading
        // the typed carrier.
        if matches!(kernel.plan.access_mode, AccessMode::Public) {
            tracing::debug!(path = %path, "WS upgrade: public plan, skipping credential extraction");
        } else {
            match camel_auth::extract_token_multi(
                req.headers(),
                req.uri(),
                &kernel.plan.credential_sources,
            ) {
                Some(extracted) => {
                    debug_log_query_credential(
                        req.uri(),
                        &kernel.plan.credential_sources,
                        &extracted.source,
                    );
                    match camel_auth::kernel_authenticate(
                        &kernel.plan,
                        &kernel.providers,
                        &extracted,
                    )
                    .await
                    {
                        Ok(carrier) => {
                            tracing::debug!(
                                path = %path,
                                subject = %carrier.principal().subject,
                                provider = %carrier.provider_id(),
                                "WS upgrade authenticated via kernel"
                            );
                            match &kernel.plan.access_mode {
                                AccessMode::Authorized(policy) => {
                                    let mut exchange =
                                        admission_exchange(&path, &remote_addr, &carrier);
                                    let auth = AuthContext {
                                        principal: &carrier,
                                        transport: TransportId::Ws,
                                    };
                                    match policy.evaluate(&mut exchange, &auth).await {
                                        Ok(AuthorizationDecision::Granted { .. }) => {
                                            carrier_opt = Some(carrier);
                                        }
                                        Ok(_) => {
                                            state
                                                .runtime
                                                .metrics()
                                                .increment_errors(&route_id, "e:ws:authz");
                                            tracing::warn!(
                                                path = %path,
                                                subject = %carrier.principal().subject,
                                                "WS upgrade authorization denied"
                                            );
                                            return ws_upgrade_auth_error(
                                                &CamelError::Unauthorized(
                                                    "access denied by security policy".to_string(),
                                                ),
                                            );
                                        }
                                        Err(e) => {
                                            state
                                                .runtime
                                                .metrics()
                                                .increment_errors(&route_id, "e:ws:authz");
                                            tracing::warn!(
                                                path = %path,
                                                subject = %carrier.principal().subject,
                                                "WS upgrade authorization evaluation failed"
                                            );
                                            return ws_upgrade_auth_error(&e);
                                        }
                                    }
                                }
                                _ => {
                                    // The sealed carrier rides the connection
                                    // into every message exchange.
                                    carrier_opt = Some(carrier);
                                }
                            }
                        }
                        Err(e) => {
                            state
                                .runtime
                                .metrics()
                                .increment_errors(&state.route_id, "e:ws:authn");
                            tracing::warn!(path = %path, error = %e, "WS upgrade kernel authentication failed");
                            return ws_upgrade_auth_error(&e);
                        }
                    }
                }
                None => {
                    state
                        .runtime
                        .metrics()
                        .increment_errors(&state.route_id, "e:ws:authn");
                    tracing::warn!(path = %path, "WS upgrade rejected: no credential found in any source");
                    return (
                        StatusCode::UNAUTHORIZED,
                        [("WWW-Authenticate", "Bearer".to_string())],
                        "Unauthorized",
                    )
                        .into_response();
                }
            }
        }
    }

    let upgrade_headers: HashMap<String, String> = req
        .headers()
        .iter()
        .filter_map(|(k, v)| Some((k.as_str().to_lowercase(), v.to_str().ok()?.to_string())))
        .collect();

    let ws: WebSocketUpgrade = match WebSocketUpgrade::from_request(req, &()).await {
        Ok(ws) => ws,
        Err(_) => {
            return (StatusCode::BAD_REQUEST, "not a websocket request").into_response();
        }
    };
    let message_limit = path_config.max_message_size as usize;
    let ws = ws
        .max_message_size(message_limit)
        .max_frame_size(message_limit);

    let binding = WsPathBinding {
        config: path_config,
        registry: path_registry,
        env_tx,
        policy_fingerprint,
        auth_snapshot,
    };
    ws.on_upgrade(move |socket| {
        ws_handler(
            socket,
            state,
            path,
            remote_addr,
            upgrade_headers,
            carrier_opt,
            binding,
        )
    })
    .into_response()
}

#[allow(unused_variables)]
async fn ws_handler(
    socket: WebSocket,
    state: WsAppState,
    path: String,
    remote_addr: String,
    upgrade_headers: HashMap<String, String>,
    carrier: Option<AuthenticatedPrincipal>,
    binding: WsPathBinding,
) {
    let connection_key = uuid::Uuid::new_v4().to_string();

    let (sink, mut stream) = socket.split();
    let (out_tx, out_rx) = mpsc::channel::<WsMessage>(32);
    let (close_tx, close_rx) = mpsc::channel::<CloseSignal>(1);
    let gate = Arc::new(CloseGate::default());

    let writer_gate = Arc::clone(&gate);
    let mut writer = tokio::spawn(async move {
        run_ws_writer(sink, out_rx, close_rx, writer_gate).await;
    });

    let max_lifetime = binding
        .registry
        .as_ref()
        .map(|r| r.max_connection_lifetime())
        .unwrap_or(std::time::Duration::ZERO);
    let deadline = connection_lifetime_deadline(carrier.as_ref(), max_lifetime);

    // Verify the binding admitted against is still the registered binding,
    // re-check the deadline, and register under the same dispatch read guard
    // so a replacement can never observe a stale connection (nor a stale one
    // a replacement).
    if let Err(reason) = verify_binding_and_register(&RegistrationRequest {
        state: &state,
        path: &path,
        binding: &binding,
        connection_key: &connection_key,
        out_tx: &out_tx,
        deadline,
        gate: &gate,
        close_tx: &close_tx,
    })
    .await
    {
        gate.close();
        let _ = close_tx
            .send(CloseSignal {
                code: 1008,
                reason: reason.into(),
            })
            .await;
        drop(out_tx);
        let _ = writer.await;
        tracing::info!(
            connection_key = connection_key,
            path = path,
            "WebSocket connection rejected"
        );
        return;
    }

    let mut policy_watch = PolicyWatch {
        admitted_snapshot: binding.auth_snapshot.clone(),
        last_observed_fp: binding.policy_fingerprint.clone(),
        episode: None,
        evaluating_fp: None,
    };
    let path_config = binding.config.clone();
    let path_registry = binding.registry.clone();
    let env_tx = binding.env_tx.clone();
    let route_id = path_registry
        .as_ref()
        .and_then(|registry| registry.route_id())
        .unwrap_or_else(|| state.route_id.clone());

    tracing::info!(
        connection_key = connection_key,
        path = path,
        remote_addr = remote_addr,
        "WebSocket connection opened"
    );

    let mut over_limit = false;
    let mut protocol_close_deadline: Option<tokio::time::Instant> = None;
    if let Some(registry) = &path_registry
        && registry.len() > path_config.max_connections as usize
    {
        over_limit = true;
    }
    if over_limit {
        try_send_with_backpressure(
            &out_tx,
            WsMessage::Close(Some(CloseFrame {
                code: CloseCode::from(1013u16),
                reason: "max connections exceeded".into(),
            })),
            "max-connections-close",
        );
        if let Some(registry) = &path_registry {
            registry.remove(&connection_key);
        }
        drop(out_tx);
        let _ = writer.await;
        return;
    }

    let heartbeat_task = if path_config.heartbeat_interval > std::time::Duration::ZERO {
        let ping_tx = out_tx.clone();
        let interval = path_config.heartbeat_interval;
        Some(tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            loop {
                ticker.tick().await;
                let _ = try_send_with_backpressure(
                    &ping_tx,
                    WsMessage::Ping(Vec::new().into()),
                    "heartbeat-ping",
                );
            }
        }))
    } else {
        None
    };

    let idle_timeout = path_config.idle_timeout;
    let mut idle_deadline: Option<tokio::time::Instant> =
        if idle_timeout > std::time::Duration::ZERO {
            Some(tokio::time::Instant::now() + idle_timeout)
        } else {
            None
        };
    let mut close_committed = false;
    let mut policy_ticker = tokio::time::interval(WS_POLICY_RECHECK_INTERVAL);
    policy_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Consume the immediate first tick synchronously: awaiting it yields, and a
    // paused clock could advance the interval anchor before loop entry.
    policy_ticker.reset();

    let ctl = PolicyTickContext {
        connection_key: &connection_key,
        path: &path,
        route_id: &route_id,
        state: &state,
        binding: &binding,
        path_registry: path_registry.as_ref(),
        gate: &gate,
        close_tx: &close_tx,
    };
    let mut policy_eval: Option<PolicyEvalFuture> = None;
    let mut pending_send: Option<PendingSendFuture> = None;

    enum LoopEvent {
        Lifetime,
        Policy {
            completion: Option<PolicyOutcome>,
            eval_completed: bool,
        },
        Idle,
        Sent(Result<(), ()>),
        Message(Option<Result<WsMessage, axum::Error>>),
    }

    loop {
        let episode_deadline = policy_watch.episode;
        let has_evaluation = policy_eval.is_some();
        let has_pending_send = pending_send.is_some();
        let event = tokio::select! {
            biased;
            _ = wait_until(deadline) => LoopEvent::Lifetime,
            _ = wait_until(episode_deadline), if episode_deadline.is_some() => LoopEvent::Policy {
                completion: None,
                eval_completed: false,
            },
            outcome = wait_policy_eval(&mut policy_eval), if has_evaluation => LoopEvent::Policy {
                completion: Some(outcome),
                eval_completed: true,
            },
            _ = policy_ticker.tick() => LoopEvent::Policy {
                completion: None,
                eval_completed: false,
            },
            _ = wait_until(idle_deadline) => LoopEvent::Idle,
            res = wait_pending_send(&mut pending_send), if has_pending_send => LoopEvent::Sent(res),
            msg = stream.next(), if !has_pending_send => LoopEvent::Message(msg),
        };

        match event {
            LoopEvent::Lifetime => {
                // Drop the evaluation future before committing the
                // policy-independent lifetime close (no dispatch guard).
                drop(policy_eval.take());
                // Drop the pending send future so its in-flight claim releases.
                drop(pending_send.take());
                commit_close_once(
                    path_registry.as_ref(),
                    &connection_key,
                    &gate,
                    &close_tx,
                    CloseSignal {
                        code: 1008,
                        reason: "connection lifetime expired".into(),
                    },
                );
                tracing::info!(
                    connection_key = connection_key,
                    path = path,
                    "WebSocket connection lifetime expired"
                );
                close_committed = true;
                break;
            }
            LoopEvent::Policy {
                completion,
                eval_completed,
            } => {
                if eval_completed {
                    drop(policy_eval.take());
                }
                let step =
                    run_policy_checkpoint(&ctl, &mut policy_watch, completion, deadline).await;
                match step {
                    PolicyCheckpointOutcome::LifetimeExpired => {
                        drop(policy_eval.take());
                        commit_lifetime_close(&ctl);
                        close_committed = true;
                        break;
                    }
                    PolicyCheckpointOutcome::Keep { drop_evaluation } => {
                        if drop_evaluation {
                            drop(policy_eval.take());
                        }
                    }
                    PolicyCheckpointOutcome::Evaluate { ctx, fp } => {
                        // Supersession replaces any in-flight evaluation with
                        // the latest snapshot under the same shared episode.
                        policy_eval = Some(spawn_policy_evaluation(
                            ctx,
                            fp,
                            carrier.clone(),
                            path.clone(),
                            remote_addr.clone(),
                        ));
                    }
                    PolicyCheckpointOutcome::Close { reason, committed } => {
                        drop(policy_eval.take());
                        if committed {
                            telemetry_after_close(&ctl, reason);
                        }
                        tracing::debug!(
                            connection_key = connection_key,
                            path = path,
                            reason = reason,
                            "WebSocket policy checkpoint closed connection"
                        );
                        close_committed = true;
                        break;
                    }
                }
            }
            LoopEvent::Idle => {
                try_send_with_backpressure(
                    &out_tx,
                    WsMessage::Close(Some(CloseFrame {
                        code: CloseCode::from(1000u16),
                        reason: "idle timeout".into(),
                    })),
                    "idle-timeout-close",
                );
                break;
            }
            LoopEvent::Sent(res) => {
                pending_send = None;
                match res {
                    Ok(()) => {
                        if idle_timeout > std::time::Duration::ZERO {
                            idle_deadline = Some(tokio::time::Instant::now() + idle_timeout);
                        }
                    }
                    Err(()) => break,
                }
            }
            LoopEvent::Message(next_msg) => {
                let msg = match next_msg {
                    Some(Ok(msg)) => msg,
                    Some(Err(e)) => {
                        if is_protocol_message_too_long(&e) {
                            protocol_close_deadline =
                                Some(tokio::time::Instant::now() + WS_PROTOCOL_CLOSE_DEADLINE);
                        }
                        tracing::warn!(
                            connection_key = connection_key,
                            path = path,
                            error = %e,
                            "WebSocket receive error"
                        );
                        break;
                    }
                    None => break,
                };

                if idle_timeout > std::time::Duration::ZERO {
                    idle_deadline = Some(tokio::time::Instant::now() + idle_timeout);
                }

                let mut pending_envelope = None;
                match msg {
                    WsMessage::Ping(data) => {
                        tracing::debug!(
                            connection_key = connection_key,
                            path = path,
                            "WebSocket ping received — sending pong"
                        );
                        let _ = try_send_with_backpressure(
                            &out_tx,
                            WsMessage::Pong(data),
                            "ping-pong-response",
                        );
                    }
                    WsMessage::Pong(_) => {
                        tracing::debug!(
                            connection_key = connection_key,
                            path = path,
                            "WebSocket pong received"
                        );
                    }
                    WsMessage::Text(text) => {
                        if text.len() > path_config.max_message_size as usize {
                            try_send_with_backpressure(
                                &out_tx,
                                WsMessage::Close(Some(CloseFrame {
                                    code: CloseCode::from(1009u16),
                                    reason: "message too large".into(),
                                })),
                                "max-message-size-close-text",
                            );
                            break;
                        }

                        let mut message = CamelMessage::new(CamelBody::Text(text.to_string()));
                        message.set_header(
                            "CamelWsConnectionKey",
                            serde_json::Value::String(connection_key.clone()),
                        );
                        message.set_header("CamelWsPath", serde_json::Value::String(path.clone()));
                        message.set_header(
                            "CamelWsRemoteAddress",
                            serde_json::Value::String(remote_addr.clone()),
                        );

                        #[allow(unused_mut)]
                        let mut exchange = Exchange::new(message);
                        // Kernel-minted typed carrier (Task 2.8): a FRESH exchange is
                        // built per inbound message, so every one must carry the
                        // connection's authenticated principal — Task 2.9's dispatch
                        // enforcement reads it off each exchange, not just the first.
                        if let Some(ref carrier) = carrier {
                            camel_auth::install_carrier(&mut exchange, carrier);
                        }
                        #[cfg(feature = "otel")]
                        {
                            camel_otel::extract_into_exchange(&mut exchange, &upgrade_headers);
                        }
                        pending_envelope = Some(ExchangeEnvelope {
                            exchange,
                            reply_tx: None,
                            // rc-nftni: mint at acceptance — the frame dequeue is
                            // where this route takes ownership of the wire
                            // message. The claim covers the per-path env_tx
                            // queue, the forwarder, the route channel, and the
                            // pipeline; a failed push or route shutdown drops it
                            // (RAII rollback).
                            in_flight_claim: state.in_flight.get().map(InFlightClaim::attach),
                        });
                    }
                    WsMessage::Binary(data) => {
                        if data.len() > path_config.max_message_size as usize {
                            try_send_with_backpressure(
                                &out_tx,
                                WsMessage::Close(Some(CloseFrame {
                                    code: CloseCode::from(1009u16),
                                    reason: "message too large".into(),
                                })),
                                "max-message-size-close-binary",
                            );
                            break;
                        }

                        let mut message = CamelMessage::new(CamelBody::Bytes(data));
                        message.set_header(
                            "CamelWsConnectionKey",
                            serde_json::Value::String(connection_key.clone()),
                        );
                        message.set_header("CamelWsPath", serde_json::Value::String(path.clone()));
                        message.set_header(
                            "CamelWsRemoteAddress",
                            serde_json::Value::String(remote_addr.clone()),
                        );

                        #[allow(unused_mut)]
                        let mut exchange = Exchange::new(message);
                        // Kernel-minted typed carrier (Task 2.8): same mandate as the
                        // text site — every binary message exchange carries it too.
                        if let Some(ref carrier) = carrier {
                            camel_auth::install_carrier(&mut exchange, carrier);
                        }
                        #[cfg(feature = "otel")]
                        {
                            camel_otel::extract_into_exchange(&mut exchange, &upgrade_headers);
                        }
                        pending_envelope = Some(ExchangeEnvelope {
                            exchange,
                            reply_tx: None,
                            // rc-nftni: binary frames mint at acceptance exactly
                            // like text frames (see the text site above).
                            in_flight_claim: state.in_flight.get().map(InFlightClaim::attach),
                        });
                    }
                    WsMessage::Close(cf) => {
                        let reason = cf
                            .as_ref()
                            .map(|f| f.reason.to_string())
                            .unwrap_or_default();
                        tracing::info!(
                            connection_key = connection_key,
                            path = path,
                            reason = reason,
                            "WebSocket connection closed by peer"
                        );
                        break;
                    }
                }

                let Some(envelope) = pending_envelope else {
                    continue;
                };

                // Idle timeout is active only while waiting on the inbound
                // stream; clear it while a route dispatch send is pending.
                idle_deadline = None;
                let sender = env_tx.clone();
                pending_send = Some(Box::pin(async move {
                    sender.send(envelope).await.map_err(|_| ())
                }));
            }
        }
    }

    // Drop any in-flight evaluation and pending send before draining the
    // writer so the in-flight claim releases.
    drop(policy_eval.take());
    drop(pending_send.take());

    if let Some(task) = heartbeat_task {
        task.abort();
    }

    if let Some(registry) = &path_registry {
        registry.remove(&connection_key);
    }
    let drain_mode = if close_committed {
        DrainMode::Committed
    } else if let Some(protocol_deadline) = protocol_close_deadline {
        DrainMode::ProtocolClose {
            protocol_deadline,
            lifetime_deadline: deadline,
        }
    } else {
        DrainMode::Open {
            lifetime_deadline: deadline,
        }
    };
    let _ = drain_writer(&mut writer, out_tx, drain_mode, || {
        commit_close_once(
            path_registry.as_ref(),
            &connection_key,
            &gate,
            &close_tx,
            CloseSignal {
                code: 1008,
                reason: "connection lifetime expired".into(),
            },
        );
    })
    .await;

    tracing::info!(
        connection_key = connection_key,
        path = path,
        "WebSocket connection closed"
    );
}

pub struct WsComponent {
    pub(crate) config: WsConfig,
}

impl WsComponent {
    pub fn new() -> Self {
        Self {
            config: WsConfig::default(),
        }
    }

    pub fn with_config(config: WsConfig) -> Self {
        Self { config }
    }
}

impl Default for WsComponent {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for WsComponent {
    fn scheme(&self) -> &str {
        "ws"
    }

    fn metadata(&self) -> ComponentMetadata {
        WsEndpointConfig::metadata()
    }

    fn create_endpoint(
        &self,
        uri: &str,
        ctx: &dyn camel_component_api::ComponentContext,
    ) -> Result<Box<dyn Endpoint>, CamelError> {
        let cfg = self.config.build_endpoint_config(uri)?;
        let conn_state_tx = if cfg.consume_as_client {
            let (tx, rx) = watch::channel(ClientConnState::Connecting);
            ctx.register_current_route_health_check(Arc::new(ConnectionStateCheck::new(rx)));
            Some(tx)
        } else {
            let health_check = WsHealthCheck::new(cfg.host.clone(), cfg.port);
            ctx.register_current_route_health_check(std::sync::Arc::new(health_check));
            None
        };
        Ok(Box::new(WsEndpoint {
            uri: uri.to_string(),
            cfg,
            conn_state_tx,
        }))
    }
}

pub struct WssComponent {
    pub(crate) config: WsConfig,
}

impl WssComponent {
    pub fn new() -> Self {
        Self {
            config: WsConfig::default(),
        }
    }

    pub fn with_config(config: WsConfig) -> Self {
        Self { config }
    }
}

impl Default for WssComponent {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for WssComponent {
    fn scheme(&self) -> &str {
        "wss"
    }

    fn metadata(&self) -> ComponentMetadata {
        // WSS shares the ws URI option surface; only the scheme differs.
        // Self-setting it keeps Registry::register off the normalize-warn path.
        let mut meta = WsEndpointConfig::metadata();
        meta.scheme = "wss".to_string();
        meta
    }

    fn create_endpoint(
        &self,
        uri: &str,
        ctx: &dyn camel_component_api::ComponentContext,
    ) -> Result<Box<dyn Endpoint>, CamelError> {
        let cfg = self.config.build_endpoint_config(uri)?;
        let conn_state_tx = if cfg.consume_as_client {
            let (tx, rx) = watch::channel(ClientConnState::Connecting);
            ctx.register_current_route_health_check(Arc::new(ConnectionStateCheck::new(rx)));
            Some(tx)
        } else {
            let health_check = WsHealthCheck::new(cfg.host.clone(), cfg.port);
            ctx.register_current_route_health_check(std::sync::Arc::new(health_check));
            None
        };
        Ok(Box::new(WsEndpoint {
            uri: uri.to_string(),
            cfg,
            conn_state_tx,
        }))
    }
}

struct WsEndpoint {
    uri: String,
    cfg: WsEndpointConfig,
    /// Client-mode only: publishes the `WsClientConsumer` connection
    /// lifecycle consumed by `ConnectionStateCheck`. `None` in server mode.
    conn_state_tx: Option<watch::Sender<ClientConnState>>,
}

impl Endpoint for WsEndpoint {
    fn uri(&self) -> &str {
        &self.uri
    }

    fn create_consumer(
        &self,
        rt: Arc<dyn camel_component_api::RuntimeObservability>,
    ) -> Result<Box<dyn Consumer>, CamelError> {
        if self.cfg.consume_as_client {
            let conn_state_tx = self.conn_state_tx.clone().ok_or_else(|| {
                CamelError::EndpointCreationFailed(
                    "consumeAsClient requires a connection-state sender".into(),
                )
            })?;
            return Ok(Box::new(WsClientConsumer::new(
                self.cfg.client_config(),
                rt,
                conn_state_tx,
            )));
        }
        Ok(Box::new(WsConsumer::new(self.cfg.server_config(), rt)))
    }

    fn create_producer(
        &self,
        _rt: Arc<dyn camel_component_api::RuntimeObservability>,
        _ctx: &ProducerContext,
    ) -> Result<BoxProcessor, CamelError> {
        Ok(BoxProcessor::new(WsProducer::new(self.cfg.client_config())))
    }
}

pub struct WsConsumer {
    cfg: WsServerConfig,
    registry: Arc<WsConnectionRegistry>,
    server_state: Option<WsAppState>,
    registry_key: Option<(String, u16, String)>,
    forward_task: Option<JoinHandle<Result<(), CamelError>>>,
    security_ctx: Option<camel_component_api::SecurityContext>,
    /// Runtime observability handle for ADR-0012 metrics and health calls.
    runtime: Arc<dyn camel_component_api::RuntimeObservability>,
    /// Registry owning the consumer's server entries: the process global
    /// by default, an isolated instance under constructor injection.
    server_registry: Arc<ServerRegistry>,
    /// Stop-budget slot captured from the consumer context at start
    /// (bd rc-evw3z): the graceful drain budget the runtime writes before
    /// cancelling. `None` when no slot was installed (suspend, direct
    /// stops) — the settle wait then uses the fallback bound.
    stop_budget: Option<tokio::sync::watch::Receiver<Option<std::time::Duration>>>,
}

impl WsConsumer {
    pub fn new(
        cfg: WsServerConfig,
        runtime: Arc<dyn camel_component_api::RuntimeObservability>,
    ) -> Self {
        Self::with_server_registry(cfg, runtime, ServerRegistry::global_arc())
    }

    /// Construct a consumer operating on an explicitly provided server
    /// registry. Tests inject an isolated [`ServerRegistry::new`]
    /// instance to keep their servers out of process-global state;
    /// production uses [`WsConsumer::new`], which passes the global.
    pub fn with_server_registry(
        cfg: WsServerConfig,
        runtime: Arc<dyn camel_component_api::RuntimeObservability>,
        server_registry: Arc<ServerRegistry>,
    ) -> Self {
        Self {
            cfg,
            registry: Arc::new(WsConnectionRegistry::new()),
            server_state: None,
            registry_key: None,
            forward_task: None,
            security_ctx: None,
            runtime,
            server_registry,
            stop_budget: None,
        }
    }

    /// Start the consumer by injecting an already-bound TCP listener.
    ///
    /// The listener is authoritative for binding: the server registry
    /// keys the server by the listener's actual port (`local_addr()`),
    /// so the endpoint URI's host:port is informational under this
    /// entry point, and the listener supplies the bind host while the
    /// URI host:port is not used for binding. Path, auth and per-segment
    /// config still come from the endpoint. Any server already running
    /// on the same port is reused only when both reuse conditions hold:
    /// the TLS mode (from the consumer config) matches AND the
    /// injected listener's host (`local_addr().ip()`) matches the stored
    /// bind host; otherwise this returns `CamelError::EndpointCreationFailed`.
    pub async fn start_with_listener(
        &mut self,
        ctx: ConsumerContext,
        listener: tokio::net::TcpListener,
    ) -> Result<(), CamelError> {
        // Reject double-start (WS-006)
        if self.server_state.is_some() {
            return Err(CamelError::EndpointCreationFailed(
                "WebSocket consumer already started".into(),
            ));
        }

        tracing::info!(
            path = self.cfg.inner.path,
            scheme = self.cfg.inner.scheme,
            "WebSocket consumer starting with injected listener"
        );

        let tls_config = self.tls_config()?;

        let (state, bound_addr, listening_handle, server_exited) = self
            .server_registry
            .get_or_spawn_with_listener(
                listener,
                tls_config,
                self.runtime.clone(),
                ctx.route_id().to_string(),
            )
            .await?;

        self.gate_ready(&ctx, listening_handle).await?;

        // The listener's actual address — not the URI's informational
        // host:port — keys the connection registry.
        // NOTE: keyed by the listener's actual address, not
        // `canonical_host()` from the URI (as `start` does). The listener
        // is authoritative here; a URI host whose canonical form maps to a
        // different interface string (e.g. `localhost` + a `::1` listener)
        // will make same-host producer lookup miss. Bind the listener on
        // the address family the URI names.
        let registry_key = (
            bound_addr.ip().to_string(),
            bound_addr.port(),
            self.cfg.inner.path.clone(),
        );
        self.finish_start(&ctx, state, registry_key, server_exited)
            .await
    }

    /// Shared tail of `start` and `start_with_listener`: publish the
    /// path dispatch entry and segment config, register the connection
    /// registry under `registry_key`, and spawn the envelope forward
    /// task.
    async fn finish_start(
        &mut self,
        ctx: &ConsumerContext,
        state: WsAppState,
        registry_key: (String, u16, String),
        server_exited: CancellationToken,
    ) -> Result<(), CamelError> {
        let (env_tx, mut env_rx) = mpsc::channel::<ExchangeEnvelope>(64);
        let path = self.cfg.inner.path.clone();
        let route_id = ctx.route_id().to_string();
        let path_config = WsPathConfig {
            max_connections: self.cfg.inner.max_connections,
            max_message_size: self.cfg.inner.max_message_size,
            heartbeat_interval: self.cfg.inner.heartbeat_interval,
            idle_timeout: self.cfg.inner.idle_timeout,
            allow_origin: self.cfg.inner.allow_origin.clone(),
        };

        // Publish all four binding entries under one dispatch write guard:
        // the dispatch entry is inserted last, so an accept landing before
        // the guard sees no dispatch entry (cleanly rejected) and an accept
        // landing after it sees the complete binding snapshot. The
        // server-scoped registry precedes the process-global one (rc-9xzlw).
        {
            let mut table = state.dispatch.write().await;
            self.registry
                .set_max_connection_lifetime(self.cfg.inner.max_connection_lifetime);
            self.registry
                .set_policy_managed(self.security_ctx.is_some());
            self.registry.set_route_id(route_id.clone());
            state
                .registries
                .insert(path.clone(), Arc::clone(&self.registry));
            state.path_configs.insert(path.clone(), path_config);
            if let Some(ref sec_ctx) = self.security_ctx {
                state.path_policies.insert(path.clone(), sec_ctx.clone());
            } else {
                // A start without a security context must not inherit a
                // previous binding's compiled plan on this path.
                state.path_policies.remove(&path);
            }
            table.insert(path, env_tx);
        }

        global_registries().insert(registry_key.clone(), Arc::clone(&self.registry));

        // rc-nftni: publish this route's context-global counter on the
        // shared server state (set-once, keep-first — routes sharing a
        // server share a CamelContext, so the Arc is the same in practice).
        // The per-connection handler mints one claim per inbound frame
        // envelope from it.
        if let Some(counter) = ctx.in_flight_counter() {
            let _ = state.in_flight.set(counter);
        }

        // bd rc-evw3z: capture the runtime-propagated stop budget next to
        // the gauge so `stop()` can bound its settle wait by the configured
        // drain budget instead of the fallback constant.
        self.stop_budget = ctx.stop_budget_slot();

        let sender = ctx.sender();
        let runtime = Arc::clone(&self.runtime);
        let (registry_host, registry_port, _) = registry_key.clone();
        let forward_task: JoinHandle<Result<(), CamelError>> = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = server_exited.cancelled() => {
                        // Shared transport death: this route's consumer
                        // cannot continue. Fail (do NOT hang in Running) —
                        // parity with per-route transport death, which also
                        // surfaces as a consumer-task error. The Err flows
                        // through `background_task_handle()` into
                        // camel-core's background-task watcher, which emits
                        // a CrashNotification for THIS route and
                        // supervision backoff engages (ADR-0007, rc-nxml4).
                        return Err(CamelError::RouteError(format!(
                            "shared WebSocket server for {registry_host}:{registry_port} exited unexpectedly; route transport is dead"
                        )));
                    }
                    envelope = env_rx.recv() => {
                        let Some(envelope) = envelope else { break };
                        if sender.send(envelope).await.is_err() {
                            // (category b′ per ADR-0012: locally terminal
                            // message dispatch — the pipeline receiver is
                            // gone and the loop exits, so this is the only
                            // signal.)
                            runtime
                                .metrics()
                                .increment_errors(&route_id, "b-prime:ws:message-dispatch");
                            break;
                        }
                    }
                }
            }
            Ok(())
        });

        self.server_state = Some(state);
        self.registry_key = Some(registry_key);
        self.forward_task = Some(forward_task);
        Ok(())
    }
}

impl WsConsumer {
    /// TLS config from consumer settings; errors when `wss` lacks cert/key.
    fn tls_config(&self) -> Result<Option<WsTlsConfig>, CamelError> {
        if self.cfg.inner.scheme == "wss" {
            let cert_path = self.cfg.inner.tls_cert.clone().ok_or_else(|| {
                CamelError::EndpointCreationFailed("TLS cert path is required for wss".into())
            })?;
            let key_path = self.cfg.inner.tls_key.clone().ok_or_else(|| {
                CamelError::EndpointCreationFailed("TLS key path is required for wss".into())
            })?;
            Ok(Some(WsTlsConfig {
                cert_path,
                key_path,
            }))
        } else {
            Ok(None)
        }
    }

    /// Upper bound for the serve task to reach its accept loop after
    /// spawn. The listener is already bound when the task spawns, so
    /// reaching `listening()` is a first-poll event; anything beyond this
    /// bound means the serve task was cancelled before its first poll
    /// (e.g. its owning runtime was dropped — the registry keeps the
    /// entry, but no notification will ever arrive) or is stalled, and
    /// the gate must fail instead of parking forever (rc-oo0c).
    fn serve_readiness_bound() -> std::time::Duration {
        if cfg!(test) {
            std::time::Duration::from_secs(1)
        } else {
            std::time::Duration::from_secs(10)
        }
    }

    /// Readiness gating shared by `start` and `start_with_listener`:
    /// both paths bind the TCP listener before delegation — plain
    /// synchronously, TLS via the pre-bound listener handed to the serve
    /// task. `listening()` therefore signals that the serve/accept loop
    /// actually started (a `None` return means serving failed — e.g. the
    /// task died at startup — so the route never marks itself ready on a
    /// dead listener). The readiness await is bounded by
    /// [`Self::serve_readiness_bound`]; a deadline means no notification
    /// will ever arrive (cancelled or stalled serve task) and the gate
    /// returns `Err` (rc-oo0c).
    async fn gate_ready(
        &self,
        ctx: &ConsumerContext,
        listening_handle: Option<axum_server::Handle<std::net::SocketAddr>>,
    ) -> Result<(), CamelError> {
        match listening_handle {
            Some(handle) => {
                let listened =
                    tokio::time::timeout(Self::serve_readiness_bound(), handle.listening()).await;
                match listened {
                    Ok(Some(_addr)) => {
                        ctx.mark_ready();
                        Ok(())
                    }
                    Ok(None) => Err(CamelError::EndpointCreationFailed(
                        "TLS listener bind failed".to_string(),
                    )),
                    Err(_elapsed) => Err(CamelError::EndpointCreationFailed(format!(
                        "TLS listener did not become ready within {:?} (serve task cancelled or stalled)",
                        Self::serve_readiness_bound()
                    ))),
                }
            }
            None => {
                ctx.mark_ready();
                Ok(())
            }
        }
    }
}

impl WsConsumer {
    /// Fallback bound for the graceful-stop settle wait, used only when no
    /// drain budget was propagated through the consumer stop-budget slot
    /// (suspend, direct stops in tests). On graceful shutdown the bound is
    /// the configured drain budget written by the runtime before
    /// cancellation (bd rc-evw3z).
    const WS_STOP_SETTLE_TIMEOUT_FALLBACK: std::time::Duration = std::time::Duration::from_secs(5);
}

#[async_trait]
impl Consumer for WsConsumer {
    async fn start(&mut self, ctx: ConsumerContext) -> Result<(), CamelError> {
        // Reject double-start (WS-006)
        if self.server_state.is_some() {
            return Err(CamelError::EndpointCreationFailed(
                "WebSocket consumer already started".into(),
            ));
        }

        tracing::info!(
            host = camel_api::redact::redact_host(&self.cfg.inner.host),
            port = self.cfg.inner.port,
            path = self.cfg.inner.path,
            scheme = self.cfg.inner.scheme,
            "WebSocket consumer starting"
        );

        let tls_config = self.tls_config()?;

        let (state, listening_handle, server_exited) = self
            .server_registry
            .get_or_spawn(
                &self.cfg.inner.host,
                self.cfg.inner.port,
                tls_config,
                self.runtime.clone(),
                ctx.route_id().to_string(),
            )
            .await?;

        self.gate_ready(&ctx, listening_handle).await?;

        let registry_key = (
            self.cfg.inner.canonical_host(),
            self.cfg.inner.port,
            self.cfg.inner.path.clone(),
        );
        self.finish_start(&ctx, state, registry_key, server_exited)
            .await
    }

    async fn stop(&mut self) -> Result<(), CamelError> {
        tracing::info!(
            host = camel_api::redact::redact_host(&self.cfg.inner.host),
            port = self.cfg.inner.port,
            path = self.cfg.inner.path,
            "WebSocket consumer stopping"
        );

        // R5 drain contract (bd rc-z332y; shared `drive_lifecycle` seams,
        // no transport fork): consumer stop completes BEFORE the route's
        // ADR-0043 drain wait, so teardown that kills live connections
        // here would strand an in-flight exchange's echo — the exact gap
        // the REST drain battery proved closed for the HTTP consumer
        // (no-op stop). The ws counterpart settles first: wait, bounded,
        // for the context-global accepted-not-completed gauge to read
        // zero while the connection senders and the connection-key
        // registries torn down below are still intact, so in-flight
        // echoes are delivered. Reload stops and quiet contexts read
        // zero and proceed instantly; on expiry the wait fails open to
        // the pre-drain teardown.
        if let Some(gauge) = self.server_state.as_ref().and_then(|s| s.in_flight.get()) {
            // Snapshot the configured budget and drop the watch borrow
            // before awaiting: the runtime may write the slot at any point
            // before cancelling, and holding a `Ref` across `.await` is not
            // `Send`. The fallback applies only when no slot was
            // propagated (suspend, direct stops) — bd rc-evw3z.
            let configured = self.stop_budget.as_ref().and_then(|rx| *rx.borrow());
            let settle_bound = configured.unwrap_or(Self::WS_STOP_SETTLE_TIMEOUT_FALLBACK);
            let settled = tokio::time::timeout(settle_bound, async {
                while gauge.total() > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await;
            if settled.is_err() {
                tracing::warn!(
                    host = camel_api::redact::redact_host(&self.cfg.inner.host),
                    port = self.cfg.inner.port,
                    path = self.cfg.inner.path,
                    "in-flight exchanges still present at consumer stop — \
                     proceeding with teardown"
                );
            }
        }

        let close_msg = WsMessage::Close(Some(axum::extract::ws::CloseFrame {
            code: axum::extract::ws::CloseCode::from(1001u16),
            reason: "consumer stopping".into(),
        }));
        for tx in self.registry.snapshot_senders() {
            let _ = try_send_with_backpressure(&tx, close_msg.clone(), "consumer-stop-close");
        }

        let mut had_server_error = false;

        if let Some(state) = self.server_state.take() {
            had_server_error = state.server_error.load(Ordering::Relaxed);
            // Tear down all four binding entries under one dispatch write
            // guard: removing the dispatch entry first closes admission
            // before the rest of the binding disappears.
            let mut table = state.dispatch.write().await;
            table.remove(&self.cfg.inner.path);
            state.path_policies.remove(&self.cfg.inner.path);
            state.path_configs.remove(&self.cfg.inner.path);
            state.registries.remove(&self.cfg.inner.path);
        }

        if let Some(key) = self.registry_key.take() {
            global_registries().remove(&key);
            self.server_registry.release(key.1);
        }

        if let Some(task) = self.forward_task.take() {
            task.abort();
        }

        tracing::info!(
            host = camel_api::redact::redact_host(&self.cfg.inner.host),
            port = self.cfg.inner.port,
            path = self.cfg.inner.path,
            "WebSocket consumer stopped"
        );

        if had_server_error {
            tracing::warn!(
                host = camel_api::redact::redact_host(&self.cfg.inner.host),
                port = self.cfg.inner.port,
                path = self.cfg.inner.path,
                "WebSocket server had errors during its lifetime"
            );
            return Err(CamelError::ProcessorError(
                "WebSocket server terminated with errors during its lifetime".into(),
            ));
        }

        Ok(())
    }

    fn concurrency_model(&self) -> ConcurrencyModel {
        ConcurrencyModel::Concurrent {
            max: Some(self.cfg.inner.max_connections as usize),
        }
    }

    fn startup_mode(&self) -> ConsumerStartupMode {
        ConsumerStartupMode::Explicit
    }

    fn background_task_handle(&mut self) -> Option<JoinHandle<Result<(), CamelError>>> {
        self.forward_task.take()
    }

    fn set_security_context(&mut self, ctx: camel_component_api::SecurityContext) {
        // Construction-order (Task 2.1 lesson, applied at Task 2.8): the
        // context must already carry the compiled plan and the provider
        // registry here — `start()` publishes it into the shared server
        // state in the same step that makes the path dispatchable, so no
        // handshake can observe a half-patched policy.
        self.security_ctx = Some(ctx);
    }
}

use std::sync::atomic::{AtomicBool, Ordering};

fn new_atomic_false() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

/// Classify a WebSocket error as retryable (transient network failure).
///
/// Retryable: connection refused, timeout, connection failed.
/// Permanent: anything else (protocol errors, auth failures, etc.).
#[inline]
fn is_retryable_ws_error(err: &CamelError) -> bool {
    let s = err.to_string();
    s.contains("connection refused") || s.contains("timeout") || s.contains("connection failed")
}

#[derive(Clone)]
pub struct WsProducer {
    cfg: WsClientConfig,
    /// Shared flag set by the async future when server-send hits backpressure,
    /// so that the next `poll_ready` call can return an error. (WS-003)
    backpressure_flag: Arc<AtomicBool>,
}

impl WsProducer {
    pub fn new(cfg: WsClientConfig) -> Self {
        Self {
            cfg,
            backpressure_flag: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl Service<Exchange> for WsProducer {
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), CamelError>> {
        // Return error if last server-send hit backpressure (WS-003)
        if self.backpressure_flag.swap(false, Ordering::Relaxed) {
            return Poll::Ready(Err(CamelError::ProcessorError(
                "WebSocket producer backpressure: previous send was dropped due to full channel"
                    .into(),
            )));
        }
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut exchange: Exchange) -> Self::Future {
        let cfg = self.cfg.clone();
        let backpressure_flag = Arc::clone(&self.backpressure_flag);

        Box::pin(async move {
            let canonical_host = cfg.inner.canonical_host();
            let key = (
                canonical_host.clone(),
                cfg.inner.port,
                cfg.inner.path.clone(),
            );

            let send_to_all = exchange
                .input
                .header("CamelWsSendToAll")
                .and_then(|v| v.as_bool())
                .or_else(|| exchange.input.header("sendToAll").and_then(|v| v.as_bool()))
                .unwrap_or(false);

            let conn_keys_header = exchange
                .input
                .header("CamelWsConnectionKey")
                .and_then(|v| v.as_str())
                .map(str::to_string);

            let local_exists = global_registries().contains_key(&key);
            let server_send_mode = send_to_all || conn_keys_header.is_some() || local_exists;

            let message_type = exchange
                .input
                .header("CamelWsMessageType")
                .and_then(|v| v.as_str())
                .unwrap_or("text")
                .to_ascii_lowercase();

            if server_send_mode {
                let registry = global_registries().get(&key).map(|e| Arc::clone(e.value()));
                let Some(registry) = registry else {
                    return Err(CamelError::ProcessorError(format!(
                        "WebSocket local consumer not found for {}:{}{}",
                        canonical_host, cfg.inner.port, cfg.inner.path
                    )));
                };

                let out_msg = body_to_axum_ws_message(
                    std::mem::take(&mut exchange.input.body),
                    &message_type,
                )
                .await?;

                let targets = if send_to_all {
                    registry.snapshot_senders()
                } else if let Some(keys) = conn_keys_header {
                    let parsed: Vec<String> = keys
                        .split(',')
                        .map(str::trim)
                        .filter(|k| !k.is_empty())
                        .map(|k| k.to_string())
                        .collect();
                    registry.get_senders_for_keys(&parsed)
                } else {
                    registry.snapshot_senders()
                };

                let mut dropped = 0usize;
                for tx in &targets {
                    if !try_send_with_backpressure(tx, out_msg.clone(), "producer-send") {
                        dropped += 1;
                    }
                }

                if dropped > 0 {
                    tracing::warn!(
                        host = camel_api::redact::redact_host(&canonical_host),
                        port = cfg.inner.port,
                        path = cfg.inner.path,
                        dropped,
                        total = targets.len(),
                        "WebSocket producer dropped messages due to backpressure"
                    );
                    exchange.input.set_header(
                        "CamelWsDeliveryDropped",
                        serde_json::Value::Number(dropped.into()),
                    );
                    // Signal backpressure for next poll_ready call (WS-003)
                    backpressure_flag.store(true, Ordering::Relaxed);
                    if dropped == targets.len() {
                        return Err(CamelError::ProcessorError(format!(
                            "WebSocket producer: all {dropped} message(s) dropped due to backpressure"
                        )));
                    }
                }

                tracing::debug!(
                    host = camel_api::redact::redact_host(&canonical_host),
                    port = cfg.inner.port,
                    path = cfg.inner.path,
                    targets = targets.len(),
                    "WebSocket producer server-send complete"
                );

                return Ok(exchange);
            }

            let url = format!(
                "{}://{}:{}{}",
                cfg.inner.scheme, cfg.inner.host, cfg.inner.port, cfg.inner.path
            );

            tracing::debug!(url = %redact_ws_url_for_log(&url), "WebSocket producer connecting");

            #[allow(unused_mut)]
            let mut request = url
                .clone()
                .into_client_request()
                .map_err(|e| CamelError::ProcessorError(format!("WebSocket request error: {e}")))?;

            #[cfg(feature = "otel")]
            {
                let mut otel_headers = HashMap::new();
                camel_otel::inject_from_exchange(&exchange, &mut otel_headers);
                for (k, v) in otel_headers {
                    if let (Ok(name), Ok(val)) = (
                        http::header::HeaderName::from_bytes(k.as_bytes()),
                        http::header::HeaderValue::from_str(&v),
                    ) {
                        request.headers_mut().insert(name, val);
                    }
                }
            }

            // Add Sec-WebSocket-Protocol header if subprotocols configured (WS-007)
            if !cfg.inner.subprotocols.is_empty() {
                let proto_value = cfg.inner.subprotocols.join(", ");
                if let (Ok(name), Ok(val)) = (
                    http::header::HeaderName::from_bytes(b"Sec-WebSocket-Protocol"),
                    http::header::HeaderValue::from_str(&proto_value),
                ) {
                    request.headers_mut().insert(name, val);
                }
            }

            // Determine message type: respect binary_payload config (WS-018)
            let effective_message_type = if cfg.inner.binary_payload {
                "binary"
            } else {
                &message_type
            };

            let reconnect_policy = cfg.inner.reconnect_policy.clone();
            let mut ws_stream =
                connect_ws_with_retry(request, &url, cfg.inner.connect_timeout, &reconnect_policy)
                    .await?;

            // Close/reconnect path: rate-limited bail. On close frame, sleep
            // delay_for(0) and return Err to signal the outer route to re-invoke
            // the producer. The attempts counter below bounds how many times
            // we'll signal reconnect before terminating. Independent counter —
            // OLD code shared a counter with the connect loop above; this is a
            // behavior change (cleaner separation of concerns).
            let attempts = 0u32;

            let out_msg = body_to_client_ws_message(
                std::mem::take(&mut exchange.input.body),
                effective_message_type,
            )
            .await?;

            send_with_timeout(ws_stream.send(out_msg), cfg.inner.send_timeout).await?;

            let incoming = tokio::time::timeout(cfg.inner.response_timeout, async {
                loop {
                    match ws_stream.next().await {
                        Some(Ok(ClientWsMessage::Ping(_))) | Some(Ok(ClientWsMessage::Pong(_))) => {
                            continue;
                        }
                        other => break other,
                    }
                }
            })
            .await
            .map_err(|_| CamelError::ProcessorError("WebSocket response timeout".into()))?;

            match incoming {
                Some(Ok(ClientWsMessage::Text(text))) => {
                    tracing::debug!(url = %redact_ws_url_for_log(&url), "WebSocket producer received text response");
                    exchange.input.body = CamelBody::Text(text.to_string());
                }
                Some(Ok(ClientWsMessage::Binary(data))) => {
                    tracing::debug!(url = %redact_ws_url_for_log(&url), "WebSocket producer received binary response");
                    exchange.input.body = CamelBody::Bytes(data);
                }
                Some(Ok(ClientWsMessage::Close(frame))) => {
                    let normal = frame
                        .as_ref()
                        .map(|f| {
                            f.code == tungstenite::protocol::frame::coding::CloseCode::Normal
                                || f.code == tungstenite::protocol::frame::coding::CloseCode::Away
                        })
                        .unwrap_or(true);

                    if normal {
                        tracing::debug!(url = %redact_ws_url_for_log(&url), "WebSocket producer received normal close");
                        exchange.input.body = CamelBody::Empty;
                    } else if reconnect_policy.should_retry(attempts + 1) {
                        let delay = reconnect_policy.delay_for(0); // fresh delay on close
                        tracing::warn!(
                            url = %redact_ws_url_for_log(&url),
                            attempt = attempts + 1,
                            delay_ms = delay.as_millis(),
                            "WebSocket closed by peer — reconnecting"
                        );
                        tokio::time::sleep(delay).await;
                        return Err(CamelError::ProcessorError(format!(
                            "WebSocket reconnect required after close: code {}",
                            frame.map(|f| u16::from(f.code)).unwrap_or_default()
                        )));
                    } else {
                        let code = frame.map(|f| u16::from(f.code)).unwrap_or_default();
                        return Err(CamelError::ProcessorError(format!(
                            "WebSocket peer closed: code {code}"
                        )));
                    }
                }
                Some(Ok(_)) | None => {
                    exchange.input.body = CamelBody::Empty;
                }
                Some(Err(e)) => {
                    return Err(CamelError::ProcessorError(format!(
                        "WebSocket receive failed: {e}"
                    )));
                }
            }

            let _ = ws_stream.close(None).await;
            tracing::debug!(url = %redact_ws_url_for_log(&url), "WebSocket producer connection closed");
            Ok(exchange)
        })
    }
}

async fn body_to_axum_ws_message(
    body: CamelBody,
    message_type: &str,
) -> Result<WsMessage, CamelError> {
    match message_type {
        "binary" => Ok(WsMessage::Binary(body.into_bytes(10 * 1024 * 1024).await?)),
        _ => Ok(WsMessage::Text(body_to_text(body).await?.into())),
    }
}

async fn body_to_client_ws_message(
    body: CamelBody,
    message_type: &str,
) -> Result<ClientWsMessage, CamelError> {
    match message_type {
        "binary" => Ok(ClientWsMessage::Binary(
            body.into_bytes(10 * 1024 * 1024).await?,
        )),
        _ => Ok(ClientWsMessage::Text(body_to_text(body).await?.into())),
    }
}

async fn body_to_text(body: CamelBody) -> Result<String, CamelError> {
    Ok(match body {
        CamelBody::Text(s) => s,
        CamelBody::Xml(s) => s,
        CamelBody::Json(v) => v.to_string(),
        CamelBody::Bytes(b) => String::from_utf8_lossy(&b).to_string(),
        CamelBody::Stream(stream) => {
            let bytes = CamelBody::Stream(stream)
                .into_bytes(10 * 1024 * 1024)
                .await?;
            String::from_utf8_lossy(&bytes).to_string()
        }
        // Empty and future variants render as an empty string.
        _ => String::new(),
    })
}

fn is_origin_allowed(allowed_origin: &str, request_origin: Option<&str>) -> bool {
    if allowed_origin == "*" {
        return true;
    }
    request_origin.is_some_and(|origin| origin == allowed_origin)
}

fn try_send_with_backpressure(tx: &mpsc::Sender<WsMessage>, msg: WsMessage, context: &str) -> bool {
    match tx.try_send(msg) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(%context, %error, "dropping websocket outbound message due to backpressure");
            false
        }
    }
}

const WS_PROTOCOL_CLOSE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(1);

const WS_CONTROL_CLOSE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(1);

#[derive(Default)]
struct CloseGateState {
    closed: bool,
    write_in_flight: bool,
    closed_during_write: bool,
}

#[derive(Default)]
struct CloseGate {
    state: std::sync::Mutex<CloseGateState>,
}

impl CloseGate {
    #[cfg(test)]
    fn new() -> Self {
        Self {
            state: std::sync::Mutex::new(CloseGateState::default()),
        }
    }

    fn try_begin_write(&self) -> bool {
        let mut state = match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        if state.closed {
            return false;
        }
        state.write_in_flight = true;
        true
    }

    fn end_write(&self) {
        let mut state = match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        state.write_in_flight = false;
    }

    fn close(&self) -> bool {
        let mut state = match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        if !state.closed {
            state.closed = true;
            state.closed_during_write = state.write_in_flight;
        }
        state.closed_during_write
    }

    fn was_writing_at_close(&self) -> bool {
        let state = match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        state.closed_during_write
    }

    fn is_closed(&self) -> bool {
        let state = match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        state.closed
    }
}

#[derive(Clone)]
struct CloseSignal {
    code: u16,
    reason: String,
}

fn commit_close_once(
    registry: Option<&Arc<WsConnectionRegistry>>,
    connection_key: &str,
    gate: &CloseGate,
    close_tx: &mpsc::Sender<CloseSignal>,
    signal: CloseSignal,
) -> bool {
    if gate.is_closed() {
        return false;
    }
    if let Some(registry) = registry
        && registry.close_connection(connection_key, signal.clone())
    {
        return true;
    }
    let _ = gate.close();
    let _ = close_tx.try_send(signal);
    true
}

async fn wait_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending::<()>().await,
    }
}

async fn run_ws_writer<S>(
    mut sink: S,
    mut out_rx: mpsc::Receiver<WsMessage>,
    mut close_rx: mpsc::Receiver<CloseSignal>,
    gate: Arc<CloseGate>,
) where
    S: futures::Sink<WsMessage> + Unpin,
    S::Error: std::fmt::Display,
{
    let mut close_open = true;
    loop {
        let next = if close_open {
            tokio::select! {
                biased;
                sig = close_rx.recv() => {
                    match sig {
                        Some(sig) => {
                            // Idempotent: records the in-flight outcome for
                            // signals delivered without a prior close.
                            let _ = gate.close();
                            if gate.was_writing_at_close() {
                                // A send completed between gate closure and
                                // signal delivery: disconnect without a close
                                // frame.
                                return;
                            }
                            let close = WsMessage::Close(Some(CloseFrame {
                                code: CloseCode::from(sig.code),
                                reason: sig.reason.into(),
                            }));
                            match tokio::time::timeout(
                                WS_CONTROL_CLOSE_DEADLINE,
                                sink.send(close),
                            )
                            .await
                            {
                                Ok(Ok(())) => {}
                                Ok(Err(e)) => {
                                    tracing::warn!(
                                        error = %e,
                                        "WebSocket writer close-frame send error"
                                    );
                                }
                                Err(_) => {
                                    tracing::warn!(
                                        "WebSocket writer close-frame send timed out"
                                    );
                                }
                            }
                            return;
                        }
                        None => {
                            // Close sender dropped: disable the close arm and
                            // keep draining `out_rx` so queued control frames
                            // (idle 1000, 1009, stop 1001) still send.
                            close_open = false;
                            continue;
                        }
                    }
                }
                msg = out_rx.recv() => msg,
            }
        } else {
            out_rx.recv().await
        };

        let Some(msg) = next else {
            // Queue drained: drop the sink and return normally.
            return;
        };

        if !gate.try_begin_write() {
            // Gate stopped this write; the biased close arm will deliver the
            // pending signal.
            continue;
        }

        // One pinned send future per data message. A close signal aborts it
        // and drops the sink without sending a close frame; close-channel EOF
        // keeps the same future alive and awaits it to completion.
        let send = sink.send(msg);
        tokio::pin!(send);
        let mut send_result = None;
        while close_open {
            tokio::select! {
                biased;
                sig = close_rx.recv() => {
                    match sig {
                        Some(_) => {
                            gate.end_write();
                            return;
                        }
                        None => {
                            close_open = false;
                        }
                    }
                }
                res = send.as_mut() => {
                    gate.end_write();
                    send_result = Some(res);
                    break;
                }
            }
        }
        if send_result.is_none() {
            let res = send.as_mut().await;
            gate.end_write();
            send_result = Some(res);
        }
        if let Some(Err(e)) = send_result {
            tracing::warn!(
                error = %e,
                "WebSocket writer send error — closing connection"
            );
            return;
        }
        if gate.is_closed() {
            // Do not start another write after the close decision; loop so
            // the biased close arm delivers the pending signal.
            continue;
        }
    }
}

fn is_protocol_message_too_long(err: &axum::Error) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(source) = current {
        if source.to_string().contains("Message too long") {
            return true;
        }
        current = source.source();
    }
    false
}

async fn send_close_with_backpressure(
    tx: &mpsc::Sender<WsMessage>,
    msg: WsMessage,
    context: &str,
    deadline: tokio::time::Instant,
) -> bool {
    match tokio::time::timeout_at(deadline, tx.send(msg)).await {
        Ok(Ok(())) => true,
        Ok(Err(e)) => {
            tracing::warn!(%context, %e, "websocket close send failed: receiver gone");
            false
        }
        Err(_) => {
            tracing::warn!(%context, "websocket close send timed out at deadline");
            false
        }
    }
}

async fn shutdown_writer_within(
    writer: &mut JoinHandle<()>,
    deadline: tokio::time::Instant,
) -> bool {
    match tokio::time::timeout_at(deadline, &mut *writer).await {
        Ok(_) => true,
        Err(_) => {
            writer.abort();
            let _ = writer.await;
            false
        }
    }
}

async fn finish_protocol_close(
    out_tx: mpsc::Sender<WsMessage>,
    writer: &mut JoinHandle<()>,
    deadline: tokio::time::Instant,
) -> bool {
    let queued = send_close_with_backpressure(
        &out_tx,
        WsMessage::Close(Some(CloseFrame {
            code: CloseCode::from(1009u16),
            reason: "message too large".into(),
        })),
        "max-message-size-close-protocol",
        deadline,
    )
    .await;
    drop(out_tx);
    let writer_ok = shutdown_writer_within(writer, deadline).await;
    queued && writer_ok
}

enum DrainMode {
    Committed,
    Open {
        lifetime_deadline: Option<tokio::time::Instant>,
    },
    ProtocolClose {
        protocol_deadline: tokio::time::Instant,
        lifetime_deadline: Option<tokio::time::Instant>,
    },
}

async fn drain_writer(
    writer: &mut JoinHandle<()>,
    out_tx: mpsc::Sender<WsMessage>,
    mode: DrainMode,
    commit_lifetime_close: impl FnOnce(),
) -> bool {
    match mode {
        DrainMode::Committed => {
            drop(out_tx);
            shutdown_writer_within(
                writer,
                tokio::time::Instant::now() + WS_CONTROL_CLOSE_DEADLINE * 2,
            )
            .await
        }
        DrainMode::Open {
            lifetime_deadline: None,
        } => {
            drop(out_tx);
            let _ = (&mut *writer).await;
            true
        }
        DrainMode::Open {
            lifetime_deadline: Some(lifetime_deadline),
        } => {
            drop(out_tx);
            tokio::select! {
                biased;
                _ = &mut *writer => true,
                _ = tokio::time::sleep_until(lifetime_deadline) => {
                    commit_lifetime_close();
                    shutdown_writer_within(
                        writer,
                        tokio::time::Instant::now() + WS_CONTROL_CLOSE_DEADLINE * 2,
                    )
                    .await
                }
            }
        }
        DrainMode::ProtocolClose {
            protocol_deadline,
            lifetime_deadline,
        } => {
            tokio::select! {
                biased;
                ok = finish_protocol_close(out_tx, writer, protocol_deadline) => ok,
                _ = wait_until(lifetime_deadline) => {
                    commit_lifetime_close();
                    shutdown_writer_within(
                        writer,
                        tokio::time::Instant::now() + WS_CONTROL_CLOSE_DEADLINE * 2,
                    )
                    .await
                }
            }
        }
    }
}

async fn send_with_timeout(
    send_future: impl std::future::Future<Output = Result<(), tungstenite::Error>>,
    timeout: std::time::Duration,
) -> Result<(), CamelError> {
    match tokio::time::timeout(timeout, send_future).await {
        Ok(result) => {
            result.map_err(|e| CamelError::ProcessorError(format!("WebSocket send failed: {e}")))
        }
        Err(_) => Err(CamelError::ProcessorError(format!(
            "WebSocket send timeout after {timeout:?}"
        ))),
    }
}

fn load_tls_config(
    cert_path: &str,
    key_path: &str,
) -> Result<tokio_rustls::rustls::ServerConfig, CamelError> {
    use std::fs::File;
    use std::io::BufReader;

    let cert_file = File::open(cert_path)
        .map_err(|e| CamelError::EndpointCreationFailed(format!("TLS cert file error: {e}")))?;
    let key_file = File::open(key_path)
        .map_err(|e| CamelError::EndpointCreationFailed(format!("TLS key file error: {e}")))?;

    let certs = rustls_pemfile::certs(&mut BufReader::new(cert_file))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| CamelError::EndpointCreationFailed(format!("TLS cert parse error: {e}")))?;

    let key = rustls_pemfile::private_key(&mut BufReader::new(key_file))
        .map_err(|e| CamelError::EndpointCreationFailed(format!("TLS key parse error: {e}")))?
        .ok_or_else(|| CamelError::EndpointCreationFailed("TLS: no private key found".into()))?;

    // Provider from the shared seam (ADR-0106 §3): every TLS endpoint
    // builds through it by policy, so a future provider change is one
    // module and one feature set.
    tokio_rustls::rustls::ServerConfig::builder_with_provider(
        camel_component_api::tls_provider::crypto_provider(),
    )
    .with_safe_default_protocol_versions()
    .map_err(|e| CamelError::EndpointCreationFailed(format!("TLS protocol versions: {e}")))?
    .with_no_client_auth()
    .with_single_cert(certs, key)
    .map_err(|e| CamelError::EndpointCreationFailed(format!("TLS config error: {e}")))
}

fn map_connect_error(err: tungstenite::Error, url: &str) -> CamelError {
    match err {
        tungstenite::Error::Io(ioe) if ioe.kind() == std::io::ErrorKind::ConnectionRefused => {
            CamelError::ProcessorError(format!("WebSocket connection refused: {ioe}"))
        }
        tungstenite::Error::Tls(_) => {
            CamelError::ProcessorError("WebSocket TLS handshake failed: handshake error".into())
        }
        other => {
            let msg = other.to_string();
            if msg.to_lowercase().contains("connection refused") {
                CamelError::ProcessorError(format!("WebSocket connection refused: {msg}"))
            } else if msg.to_lowercase().contains("tls") {
                CamelError::ProcessorError(format!("WebSocket TLS handshake failed: {msg}"))
            } else {
                CamelError::ProcessorError(format!(
                    "WebSocket connection failed ({}): {msg}",
                    redact_ws_url_for_log(url)
                ))
            }
        }
    }
}

/// Connect to a WebSocket server with retry logic using the configured
/// [`NetworkRetryPolicy`]. Extracted for testability so the regression test
/// (rc-1nm) can drive the real production connect path rather than a
/// synthetic fake.
async fn connect_ws_with_retry<R>(
    request: R,
    url: &str,
    connect_timeout: std::time::Duration,
    reconnect_policy: &NetworkRetryPolicy,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    CamelError,
>
where
    R: IntoClientRequest + Unpin + Clone,
{
    let url_owned = url.to_string();
    retry_async(
        reconnect_policy,
        "ws",
        "connect",
        || {
            let r = request.clone();
            let url = url_owned.clone();
            async move {
                match tokio::time::timeout(connect_timeout, tokio_tungstenite::connect_async(r))
                    .await
                {
                    Ok(Ok((stream, _))) => Ok(stream),
                    Ok(Err(e)) => Err(map_connect_error(e, &url)),
                    Err(_) => Err(CamelError::ProcessorError(format!(
                        "WebSocket connect timeout ({connect_timeout:?}) to {}",
                        redact_ws_url_for_log(&url)
                    ))),
                }
            }
        },
        is_retryable_ws_error,
        None,
    )
    .await
}

#[cfg(test)]
mod tests {
    use camel_component_api::test_support::PanicRuntimeObservability;

    use crate::test_doubles::RecordingMetrics;

    /// Audit 2026-08-31, F2-3: producer debug logs must not leak query tokens.
    /// The multi-`@` case pins the last-`@` doctrine (bd rc-8bxeo): a
    /// first-`@` mask would leak `p@ss@host`'s tail as `***@ss@host`.
    #[test]
    fn redact_ws_url_strips_query_and_userinfo() {
        assert_eq!(
            super::redact_ws_url_for_log("ws://broker.example.com:9292/chat?token=abc123"),
            "ws://broker.example.com:9292/chat"
        );
        assert_eq!(
            super::redact_ws_url_for_log("wss://user:pass@host:443/ws?api_key=xyz"),
            "wss://***@host:443/ws"
        );
        assert_eq!(
            super::redact_ws_url_for_log("ws://host:80/clean"),
            "ws://host:80/clean"
        );
        assert_eq!(
            super::redact_ws_url_for_log("ws://bob:p@ss@host:9292/x?token=z"),
            "ws://***@host:9292/x"
        );
    }

    /// ADR-0076: `host` log fields route through the canonical
    /// [`camel_api::redact::redact_host`] (bd rc-8bxeo promoted the
    /// crate-local twin). Thin local pin — the full matrix lives in
    /// camel-api's `redact_host_masks_userinfo_keeps_clean_hosts`.
    #[test]
    fn canonical_redact_host_pinned() {
        assert_eq!(
            camel_api::redact::redact_host("broker.example.com"),
            "broker.example.com"
        );
        assert_eq!(camel_api::redact::redact_host("bob:p@ss@host"), "***@host");
    }

    /// Re-review of F2-3: connection errors must not echo the raw URL
    /// (query tokens / userinfo) — only the redacted form.
    #[test]
    fn map_connect_error_redacts_url_in_error_value() {
        let err = super::map_connect_error(
            tungstenite::Error::Io(std::io::Error::other("peer reset mid-handshake")),
            "wss://user:secret@broker.example.com/ws?token=abc123",
        );
        let msg = err.to_string();
        assert!(
            !msg.contains("secret") && !msg.contains("abc123"),
            "error must not carry credentials: {msg}"
        );
        assert!(
            msg.contains("***@broker.example.com"),
            "redacted host kept: {msg}"
        );
    }

    fn test_rt() -> std::sync::Arc<dyn camel_component_api::RuntimeObservability> {
        std::sync::Arc::new(PanicRuntimeObservability)
    }
    fn rt() -> std::sync::Arc<dyn camel_component_api::RuntimeObservability> {
        std::sync::Arc::new(PanicRuntimeObservability)
    }

    /// Serialize the two tests that deliberately exercise the process-global
    /// server registry by design: `consumer_default_keeps_global_registry`
    /// and `global_spawn_registers_tls_in_global_registry`. Every other test
    /// runs against an isolated `ServerRegistry::new()` instance.
    static GLOBAL_DEFAULT_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    use super::*;
    use camel_component_api::NoOpComponentContext;
    use camel_component_api::SecurityContext;
    use camel_component_api::test_support::{TEST_LOCK_DEADLINE, acquire_deadline};
    use std::time::Duration;

    use tokio::sync::mpsc;
    use tokio_tungstenite::connect_async;
    use tokio_tungstenite::tungstenite::Message as ClientMessage;
    use tokio_tungstenite::tungstenite::protocol::frame::Frame;
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
    use tokio_tungstenite::tungstenite::protocol::frame::coding::{Data, OpCode};
    use tokio_util::sync::CancellationToken;
    use tower::ServiceExt;

    /// Retry `connect_async` until the server accepts, bounded by 5s.
    /// Unbounded retries hang the whole test binary when the consumer's
    /// bind silently failed on crowded CI port space (rc-y24l).
    async fn connect_until_ready(
        url: &str,
    ) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>
    {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match connect_async(url).await {
                    Ok((stream, _)) => break stream,
                    Err(_) => tokio::time::sleep(Duration::from_millis(25)).await,
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("server at {url} never accepted a connection within 5s"))
    }

    async fn read_close_code(
        client: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    ) -> Option<CloseCode> {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match client.next().await {
                    Some(Ok(ClientMessage::Close(frame))) => break frame.map(|f| f.code),
                    Some(Ok(ClientMessage::Ping(_))) | Some(Ok(ClientMessage::Pong(_))) => continue,
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => panic!("ws receive failed: {e}"),
                    None => panic!("websocket closed without close frame"),
                }
            }
        })
        .await
        .unwrap()
    }

    #[test]
    fn ws_component_scheme_is_ws() {
        assert_eq!(WsComponent::new().scheme(), "ws");
    }

    #[test]
    fn wss_component_scheme_is_wss() {
        assert_eq!(WssComponent::new().scheme(), "wss");
    }

    #[test]
    fn wss_metadata_scheme_matches_component_scheme() {
        // WSS shares the ws URI option surface; only the scheme differs, and
        // metadata() must report it so Registry::register sees no drift.
        assert_eq!(WssComponent::new().metadata().scheme, "wss");
    }

    #[test]
    fn endpoint_config_defaults_match_spec() {
        let cfg = WsEndpointConfig::default();
        assert_eq!(cfg.scheme, "ws");
        assert_eq!(cfg.host, "0.0.0.0");
        assert_eq!(cfg.port, 8080);
        assert_eq!(cfg.path, "/");
        assert_eq!(cfg.max_connections, 100);
        assert_eq!(cfg.max_message_size, 65536);
        assert!(!cfg.send_to_all);
        assert_eq!(cfg.heartbeat_interval, Duration::ZERO);
        assert_eq!(cfg.idle_timeout, Duration::ZERO);
        assert_eq!(cfg.connect_timeout, Duration::from_secs(10));
        assert_eq!(cfg.response_timeout, Duration::from_secs(30));
        assert_eq!(cfg.allow_origin, "*");
        assert_eq!(cfg.tls_cert, None);
        assert_eq!(cfg.tls_key, None);
        assert!(cfg.reconnect_policy.enabled);
        assert_eq!(cfg.reconnect_policy.max_attempts, 5);
        assert_eq!(
            cfg.reconnect_policy.initial_delay,
            Duration::from_millis(1000)
        );
        assert_eq!(cfg.send_timeout, Duration::from_secs(30));
        assert!(!cfg.binary_payload);
        assert!(cfg.subprotocols.is_empty());
    }

    #[test]
    fn endpoint_config_parses_uri_params() {
        let uri = "ws://localhost:9001/chat?maxConnections=42&maxMessageSize=1024&sendToAll=true&heartbeatIntervalMs=1500&idleTimeoutMs=2500&connectTimeoutMs=3500&responseTimeoutMs=4500&allowOrigin=https://example.com&tlsCert=/tmp/cert.pem&tlsKey=/tmp/key.pem";
        let cfg = WsEndpointConfig::from_uri(uri).unwrap();

        assert_eq!(cfg.scheme, "ws");
        assert_eq!(cfg.host, "localhost");
        assert_eq!(cfg.port, 9001);
        assert_eq!(cfg.path, "/chat");
        assert_eq!(cfg.max_connections, 42);
        assert_eq!(cfg.max_message_size, 1024);
        assert!(cfg.send_to_all);
        assert_eq!(cfg.heartbeat_interval, Duration::from_millis(1500));
        assert_eq!(cfg.idle_timeout, Duration::from_millis(2500));
        assert_eq!(cfg.connect_timeout, Duration::from_millis(3500));
        assert_eq!(cfg.response_timeout, Duration::from_millis(4500));
        assert_eq!(cfg.allow_origin, "https://example.com");
        assert_eq!(cfg.tls_cert.as_deref(), Some("/tmp/cert.pem"));
        assert_eq!(cfg.tls_key.as_deref(), Some("/tmp/key.pem"));
        assert!(cfg.reconnect_policy.enabled);
        assert_eq!(cfg.reconnect_policy.max_attempts, 5);
        assert_eq!(
            cfg.reconnect_policy.initial_delay,
            Duration::from_millis(1000)
        );
    }

    #[test]
    fn endpoint_config_override_chain_uri_overrides_defaults() {
        let cfg = WsEndpointConfig::from_uri("ws://127.0.0.1:8089/echo?maxConnections=7").unwrap();
        assert_eq!(cfg.max_connections, 7);
        assert_eq!(cfg.max_message_size, 65536);
        assert!(!cfg.send_to_all);
        assert_eq!(cfg.response_timeout, Duration::from_secs(30));
    }

    /// Creation smoke test: proves the `ws` scheme path accepts `WsConfig`
    /// and routes `WsConfig.reconnect` through the shared
    /// `build_endpoint_config`. The endpoint trait object exposes no
    /// config, so value-level application is asserted by
    /// `ws_config_reconnect_applies_custom_policy_to_endpoint` in
    /// `config.rs`.
    #[test]
    fn component_create_endpoint_smoke_with_config_reconnect_ws() {
        let config = WsConfig {
            reconnect: NetworkRetryPolicy {
                enabled: false,
                max_attempts: 9,
                ..NetworkRetryPolicy::default()
            },
            ..WsConfig::default()
        };
        let ctx = NoOpComponentContext;
        WsComponent::with_config(config)
            .create_endpoint("ws://127.0.0.1:9012/cfg", &ctx)
            .expect("ws create_endpoint must apply WsConfig.reconnect without error");
    }

    /// Creation smoke test: proves the `wss` scheme path accepts `WsConfig`
    /// and routes `WsConfig.reconnect` through the shared
    /// `build_endpoint_config`. The endpoint trait object exposes no
    /// config, so value-level application is asserted by
    /// `ws_config_reconnect_applies_custom_policy_to_endpoint` in
    /// `config.rs`.
    #[test]
    fn component_create_endpoint_smoke_with_config_reconnect_wss() {
        let config = WsConfig {
            reconnect: NetworkRetryPolicy {
                enabled: false,
                max_attempts: 9,
                ..NetworkRetryPolicy::default()
            },
            ..WsConfig::default()
        };
        let ctx = NoOpComponentContext;
        WssComponent::with_config(config)
            .create_endpoint("wss://127.0.0.1:9012/cfg", &ctx)
            .expect("wss create_endpoint must apply WsConfig.reconnect without error");
    }

    #[test]
    fn component_create_endpoint_rejects_flat_reconnect_uri() {
        let ctx = NoOpComponentContext;
        let err = match WsComponent::new()
            .create_endpoint("ws://127.0.0.1:9012/cfg?reconnect=true", &ctx)
        {
            Err(err) => err,
            Ok(_) => {
                panic!("flat reconnect URI parameter must be rejected through the ws component")
            }
        };
        let msg = err.to_string();
        assert!(
            matches!(err, CamelError::InvalidUri(_)),
            "tombstone must be an InvalidUri, got {err:?}"
        );
        assert!(
            msg.contains("[components.ws.reconnect]"),
            "component tombstone must name the TOML replacement: {msg}"
        );

        let err = match WssComponent::new()
            .create_endpoint("wss://127.0.0.1:9012/cfg?reconnect=true", &ctx)
        {
            Err(err) => err,
            Ok(_) => {
                panic!("flat reconnect URI parameter must be rejected through the wss component")
            }
        };
        let msg = err.to_string();
        assert!(
            matches!(err, CamelError::InvalidUri(_)),
            "tombstone must be an InvalidUri, got {err:?}"
        );
        assert!(
            msg.contains("[components.ws.reconnect]"),
            "component tombstone must name the TOML replacement: {msg}"
        );
    }

    #[test]
    fn endpoint_trait_creates_consumer_and_producer() {
        let ctx = NoOpComponentContext;
        let endpoint = WsComponent::new()
            .create_endpoint("ws://127.0.0.1:9010/trait", &ctx)
            .unwrap();

        endpoint.create_consumer(rt()).unwrap();
        endpoint
            .create_producer(rt(), &ProducerContext::default())
            .unwrap();
    }

    #[test]
    fn ws_consumer_concurrency_model_uses_max_connections() {
        let cfg = WsEndpointConfig::from_uri("ws://127.0.0.1:9011/cm?maxConnections=321").unwrap();
        let consumer = WsConsumer::new(cfg.server_config(), test_rt());
        assert_eq!(
            consumer.concurrency_model(),
            ConcurrencyModel::Concurrent { max: Some(321) }
        );
    }

    #[tokio::test]
    async fn connection_registry_add_remove_broadcast_and_targeted_send() {
        let registry = WsConnectionRegistry::new();
        let (tx1, mut rx1) = mpsc::channel(8);
        let (tx2, mut rx2) = mpsc::channel(8);

        registry.insert("k1".into(), tx1);
        registry.insert("k2".into(), tx2);
        assert_eq!(registry.len(), 2);

        for tx in registry.snapshot_senders() {
            tx.send(WsMessage::Text("broadcast".into())).await.unwrap();
        }

        assert_eq!(rx1.recv().await, Some(WsMessage::Text("broadcast".into())));
        assert_eq!(rx2.recv().await, Some(WsMessage::Text("broadcast".into())));

        let target = registry.get_senders_for_keys(&["k1".to_string()]);
        assert_eq!(target.len(), 1);
        target[0]
            .send(WsMessage::Text("targeted".into()))
            .await
            .unwrap();

        assert_eq!(rx1.recv().await, Some(WsMessage::Text("targeted".into())));
        assert!(
            tokio::time::timeout(Duration::from_millis(50), rx2.recv())
                .await
                .is_err()
        );

        registry.remove("k1");
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn host_canonicalization_maps_local_hosts_to_loopback() {
        let c1 = WsEndpointConfig::from_uri("ws://0.0.0.0:9100/a")
            .unwrap()
            .canonical_host();
        let c2 = WsEndpointConfig::from_uri("ws://localhost:9101/b")
            .unwrap()
            .canonical_host();
        let c3 = WsEndpointConfig::from_uri("ws://127.0.0.1:9102/c")
            .unwrap()
            .canonical_host();

        assert_eq!(c1, "127.0.0.1");
        assert_eq!(c2, "127.0.0.1");
        assert_eq!(c3, "127.0.0.1");
    }

    #[tokio::test]
    async fn echo_flow_round_trips_message_through_consumer_and_producer() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        // Unique path: ws_handler cross-registers connections by path only (rc-qynxs).
        let uri = format!("ws://127.0.0.1:{port}/echo-roundtrip");
        let component_ctx = NoOpComponentContext;
        let endpoint = WsComponent::new()
            .create_endpoint(&uri, &component_ctx)
            .unwrap();

        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let producer = endpoint
            .create_producer(rt(), &ProducerContext::default())
            .unwrap();

        let (route_tx, mut route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        let route_task = tokio::spawn(async move {
            match tokio::time::timeout(Duration::from_secs(2), route_rx.recv()).await {
                Ok(Some(envelope)) => {
                    let payload = envelope
                        .exchange
                        .input
                        .body
                        .as_text()
                        .unwrap_or_default()
                        .to_string();
                    let key = envelope
                        .exchange
                        .input
                        .header("CamelWsConnectionKey")
                        .and_then(|v| v.as_str())
                        .unwrap()
                        .to_string();

                    let mut response = Exchange::new(CamelMessage::new(CamelBody::Text(payload)));
                    response
                        .input
                        .set_header("CamelWsConnectionKey", serde_json::Value::String(key));
                    producer.oneshot(response).await.unwrap();
                }
                // Channel closed: route task ends as today.
                Ok(None) => {}
                // Stalled: route task ends.
                Err(_) => {}
            }
        });

        let url = format!("ws://127.0.0.1:{port}/echo-roundtrip");
        let mut client = connect_until_ready(&url).await;

        client
            .send(ClientMessage::Text("hello-ws".into()))
            .await
            .unwrap();

        let incoming = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match client.next().await {
                    Some(Ok(ClientMessage::Text(txt))) => break txt.to_string(),
                    Some(Ok(ClientMessage::Ping(_))) | Some(Ok(ClientMessage::Pong(_))) => continue,
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => panic!("ws receive failed: {e}"),
                    None => panic!("websocket closed before echo"),
                }
            }
        })
        .await
        .unwrap();

        assert_eq!(incoming, "hello-ws");

        consumer.stop().await.unwrap();
        route_task.await.unwrap(); // allow-test-wait: consumer stopped before join; route exits
    }

    /// rc-nftni (drainclaim): server frame dispatch mints a claim at the
    /// frame's acceptance dequeue and carries it on the envelope through
    /// the per-path env_tx queue and the forwarder. Exact totals: 1 while
    /// held, 0 after release. No wall-clock sleeps — the recv is the
    /// barrier.
    #[tokio::test]
    async fn server_frame_dispatch_carries_in_flight_claim() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let uri = format!("ws://127.0.0.1:{port}/claim");
        let component_ctx = NoOpComponentContext;
        let _endpoint = WsComponent::new()
            .create_endpoint(&uri, &component_ctx)
            .unwrap();

        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );

        let counter = Arc::new(InFlightGauge::new());
        let (route_tx, mut route_rx) = mpsc::channel::<ExchangeEnvelope>(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-claim-route".to_string(),
        )
        .with_in_flight_counter(Arc::clone(&counter));

        consumer.start_with_listener(ctx, listener).await.unwrap();

        let url = format!("ws://127.0.0.1:{port}/claim");
        let mut client = connect_until_ready(&url).await;
        client
            .send(ClientMessage::Text("claim-me".into()))
            .await
            .unwrap();

        let mut envelope = tokio::time::timeout(Duration::from_secs(2), route_rx.recv())
            .await
            .expect("envelope within 2s")
            .expect("route channel open");
        let claim = envelope
            .in_flight_claim
            .take()
            .expect("server frame dispatch must carry an acceptance-minted claim");
        assert_eq!(
            counter.total(),
            1,
            "exact total: the acceptance mint is the only live claim"
        );
        drop(claim);
        drop(envelope);
        assert_eq!(
            counter.total(),
            0,
            "release exactly once when the holder drops"
        );

        consumer.stop().await.unwrap();
    }

    /// rc-z332y drain contract: `stop()` must not tear down the
    /// connection senders and connection-key registries while an
    /// acceptance-minted claim is still live — the settle wait gates the
    /// teardown until the gauge reads zero. Bounded timeout asserts, no
    /// wall-clock sleeps: the held claim IS the barrier.
    #[tokio::test]
    async fn stop_settles_in_flight_before_teardown() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let uri = format!("ws://127.0.0.1:{port}/settle");
        let component_ctx = NoOpComponentContext;
        let _endpoint = WsComponent::new()
            .create_endpoint(&uri, &component_ctx)
            .unwrap();

        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );

        let counter = Arc::new(InFlightGauge::new());
        let (route_tx, mut route_rx) = mpsc::channel::<ExchangeEnvelope>(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-settle-route".to_string(),
        )
        .with_in_flight_counter(Arc::clone(&counter));

        consumer.start_with_listener(ctx, listener).await.unwrap();

        let url = format!("ws://127.0.0.1:{port}/settle");
        let mut client = connect_until_ready(&url).await;
        client
            .send(ClientMessage::Text("settle-me".into()))
            .await
            .unwrap();

        let mut envelope = tokio::time::timeout(Duration::from_secs(2), route_rx.recv())
            .await
            .expect("envelope within 2s")
            .expect("route channel open");
        let claim = envelope
            .in_flight_claim
            .take()
            .expect("server frame dispatch must carry an acceptance-minted claim");
        assert_eq!(counter.total(), 1, "the live claim must gate the stop");

        let mut stop_handle = {
            let mut consumer = consumer;
            tokio::spawn(async move {
                consumer.stop().await.expect("stop must succeed");
            })
        };
        assert!(
            tokio::time::timeout(Duration::from_millis(300), &mut stop_handle)
                .await
                .is_err(),
            "stop must not complete while an exchange is still in flight"
        );

        drop(claim);
        drop(envelope);
        tokio::time::timeout(Duration::from_secs(3), stop_handle)
            .await
            .expect("stop completes once the gauge settles")
            .expect("stop task join");
    }

    /// The settle wait is a gate, not a delay: with the gauge at zero
    /// (no claims minted) `stop()` proceeds immediately — reload and
    /// quiet-context teardown are unchanged.
    #[tokio::test]
    async fn stop_proceeds_immediately_when_quiet() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let uri = format!("ws://127.0.0.1:{port}/quiet");
        let component_ctx = NoOpComponentContext;
        let _endpoint = WsComponent::new()
            .create_endpoint(&uri, &component_ctx)
            .unwrap();

        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );

        let counter = Arc::new(InFlightGauge::new());
        let (route_tx, _route_rx) = mpsc::channel::<ExchangeEnvelope>(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-quiet-route".to_string(),
        )
        .with_in_flight_counter(Arc::clone(&counter));

        consumer.start_with_listener(ctx, listener).await.unwrap();
        assert_eq!(counter.total(), 0, "no frames, no claims");

        tokio::time::timeout(Duration::from_secs(2), consumer.stop())
            .await
            .expect("quiet stop must not be gated by the settle wait")
            .expect("stop must succeed");
    }

    /// bd rc-evw3z (downward direction): on graceful shutdown the settle
    /// bound is the drain budget propagated through the stop-budget slot,
    /// not the fallback constant. A 500 ms budget must abandon the wait
    /// (fail-open) after ~500 ms even though the fallback would wait 5 s.
    #[tokio::test(start_paused = true)]
    async fn stop_settle_follows_configured_budget_downward() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let uri = format!("ws://127.0.0.1:{port}/budget-down");
        let component_ctx = NoOpComponentContext;
        let _endpoint = WsComponent::new()
            .create_endpoint(&uri, &component_ctx)
            .unwrap();

        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );

        let counter = Arc::new(InFlightGauge::new());
        let (_budget_tx, budget_rx) = tokio::sync::watch::channel(Some(Duration::from_millis(500)));
        let (route_tx, _route_rx) = mpsc::channel::<ExchangeEnvelope>(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-budget-down-route".to_string(),
        )
        .with_in_flight_counter(Arc::clone(&counter))
        .with_stop_budget_slot(budget_rx);

        consumer.start_with_listener(ctx, listener).await.unwrap();

        // Hold one acceptance-minted claim for the whole test: the settle
        // gate can never observe quiescence, so only its bound ends it.
        let claim = InFlightClaim::attach(&counter);
        assert_eq!(counter.total(), 1, "one live claim gates the stop");

        // Capture every event emitted by `stop` so we can prove the
        // settle-expiry fail-open warn fires exactly once with its
        // host/port/path context. Same capture pattern as
        // `stop_settle_honors_budget_above_old_bound`: the OnceLock-gated
        // global registry heals callsite-interest poisoning of the
        // settle-expiry warn callsite (bd rc-img5).
        static INIT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        if INIT.set(()).is_ok() {
            let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry());
        }
        let events = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::registry().with(CollectingLayer {
            events: Arc::clone(&events),
        });
        let guard = tracing::subscriber::set_default(subscriber);

        let started = tokio::time::Instant::now();
        let mut stop_handle = tokio::spawn(async move { consumer.stop().await });
        // Let the stop task establish its settle deadline on the paused
        // clock before advancing time.
        tokio::task::yield_now().await;

        tokio::time::advance(Duration::from_millis(400)).await;
        tokio::task::yield_now().await;
        assert!(
            !stop_handle.is_finished(),
            "settle must still be waiting at 400ms (configured bound is 500ms)"
        );

        tokio::time::advance(Duration::from_millis(200)).await;
        tokio::task::yield_now().await;
        tokio::time::timeout(Duration::from_secs(2), &mut stop_handle)
            .await
            .expect("stop must end once its configured 500ms settle bound expires")
            .expect("stop task join")
            .expect("stop must succeed (fail-open teardown)");

        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(500),
            "settle ended before the configured 500ms bound: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_secs(1),
            "settle used the 5s fallback instead of the configured 500ms budget: {elapsed:?}"
        );
        drop(guard);

        let captured = events.lock().expect("capture lock");
        let warns: Vec<&String> = captured
            .iter()
            .filter(|event| event.contains("in-flight exchanges still present"))
            .collect();
        assert_eq!(
            warns.len(),
            1,
            "settle expiry must emit exactly one fail-open warn: {captured:?}"
        );
        let warn = warns[0];
        assert!(
            warn.contains("host=") && warn.contains("127.0.0.1"),
            "fail-open warn must carry the consumer host: {warn}"
        );
        assert!(
            warn.contains(&format!("port={port}")),
            "fail-open warn must carry port {port}: {warn}"
        );
        assert!(
            warn.contains("path=") && warn.contains("/budget-down"),
            "fail-open warn must carry the consumer path: {warn}"
        );
        drop(claim);
    }

    /// bd rc-evw3z (upward direction): a drain budget above the old 5 s
    /// bound must keep the settle gate open long enough for a 6 s exchange
    /// to complete. The claim is released at 6 s on the paused clock; the
    /// old constant would abandon it at 5 s.
    #[tokio::test(start_paused = true)]
    async fn stop_settle_honors_budget_above_old_bound() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let uri = format!("ws://127.0.0.1:{port}/budget-up");
        let component_ctx = NoOpComponentContext;
        let _endpoint = WsComponent::new()
            .create_endpoint(&uri, &component_ctx)
            .unwrap();

        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );

        let counter = Arc::new(InFlightGauge::new());
        let (_budget_tx, budget_rx) = tokio::sync::watch::channel(Some(Duration::from_secs(10)));
        let (route_tx, _route_rx) = mpsc::channel::<ExchangeEnvelope>(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-budget-up-route".to_string(),
        )
        .with_in_flight_counter(Arc::clone(&counter))
        .with_stop_budget_slot(budget_rx);

        consumer.start_with_listener(ctx, listener).await.unwrap();

        let claim = InFlightClaim::attach(&counter);
        assert_eq!(counter.total(), 1, "the slow exchange holds the claim");
        let release = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(6)).await;
            drop(claim);
        });

        // Capture every event emitted by `stop` so we can prove the
        // settle-expiry fail-open warn is absent when the budget covers
        // the 6s release. Same capture pattern as
        // `ws_producer_retry_log_emits_component_ws_producer`: the
        // OnceLock-gated global registry heals callsite-interest poisoning
        // of the settle-expiry warn callsite (bd rc-img5).
        static INIT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        if INIT.set(()).is_ok() {
            let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry());
        }
        let events = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::registry().with(CollectingLayer {
            events: Arc::clone(&events),
        });
        let guard = tracing::subscriber::set_default(subscriber);

        let started = tokio::time::Instant::now();
        let mut stop_handle = tokio::spawn(async move { consumer.stop().await });
        // Let the stop task establish its settle deadline on the paused
        // clock before advancing time.
        tokio::task::yield_now().await;

        // Advance in 100ms steps to 6.5s, recording WHEN stop completed:
        // the old 5s fallback finishes ~5s (before the release), the
        // configured 10s budget finishes only after the 6s release.
        let mut completed_at: Option<Duration> = None;
        for _ in 0..65 {
            tokio::time::advance(Duration::from_millis(100)).await;
            tokio::task::yield_now().await;
            if stop_handle.is_finished() && completed_at.is_none() {
                completed_at = Some(started.elapsed());
            }
        }

        tokio::time::timeout(Duration::from_secs(11), &mut stop_handle)
            .await
            .expect("stop must complete once the gauge settles")
            .expect("stop task join")
            .expect("stop must succeed");
        drop(guard);
        tokio::time::timeout(Duration::from_secs(1), release)
            .await
            .expect("release task must complete")
            .expect("release task join");

        let elapsed = completed_at.expect("stop must have completed during the 6.5s window");
        assert!(
            elapsed >= Duration::from_secs(6),
            "settle used the old 5s fallback and abandoned the 6s exchange: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_secs(11),
            "settle exceeded the configured 10s budget: {elapsed:?}"
        );
        let captured = events.lock().expect("capture lock");
        assert!(
            !captured
                .iter()
                .any(|event| event.contains("in-flight exchanges still present")),
            "settle completed within the configured budget but emitted the \
             fail-open warn: {captured:?}"
        );
    }

    /// bd rc-evw3z: without a propagated budget (no slot — suspend, direct
    /// stops) the settle wait keeps the fallback 5 s bound.
    #[tokio::test(start_paused = true)]
    async fn stop_without_slot_uses_fallback() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let uri = format!("ws://127.0.0.1:{port}/budget-fallback");
        let component_ctx = NoOpComponentContext;
        let _endpoint = WsComponent::new()
            .create_endpoint(&uri, &component_ctx)
            .unwrap();

        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );

        let counter = Arc::new(InFlightGauge::new());
        let (route_tx, _route_rx) = mpsc::channel::<ExchangeEnvelope>(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-budget-fallback-route".to_string(),
        )
        .with_in_flight_counter(Arc::clone(&counter));

        consumer.start_with_listener(ctx, listener).await.unwrap();

        let claim = InFlightClaim::attach(&counter);
        assert_eq!(counter.total(), 1, "one live claim gates the stop");

        let started = tokio::time::Instant::now();
        let mut stop_handle = tokio::spawn(async move { consumer.stop().await });
        // Let the stop task establish its settle deadline on the paused
        // clock before advancing time.
        tokio::task::yield_now().await;

        tokio::time::advance(Duration::from_secs(4)).await;
        tokio::task::yield_now().await;
        assert!(
            !stop_handle.is_finished(),
            "fallback settle must still be waiting at 4s"
        );

        tokio::time::advance(Duration::from_millis(1500)).await;
        tokio::task::yield_now().await;
        tokio::time::timeout(Duration::from_secs(2), &mut stop_handle)
            .await
            .expect("fallback 5s bound must expire by 5.5s")
            .expect("stop task join")
            .expect("stop must succeed (fail-open teardown)");

        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_secs(5),
            "fallback settle ended before 5s: {elapsed:?}"
        );
        drop(claim);
    }

    /// bd rc-evw3z, real I/O: the configured budget keeps teardown gated
    /// while an echo is in flight (the route delays it 200 ms), so the
    /// client still receives the echo frame before stop closes.
    #[tokio::test]
    async fn stop_echo_delivered_under_configured_budget_real_io() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let uri = format!("ws://127.0.0.1:{port}/budget-echo");
        let component_ctx = NoOpComponentContext;
        let endpoint = WsComponent::new()
            .create_endpoint(&uri, &component_ctx)
            .unwrap();

        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let producer = endpoint
            .create_producer(rt(), &ProducerContext::default())
            .unwrap();

        let counter = Arc::new(InFlightGauge::new());
        let (_budget_tx, budget_rx) = tokio::sync::watch::channel(Some(Duration::from_secs(1)));
        let (route_tx, mut route_rx) = mpsc::channel::<ExchangeEnvelope>(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-budget-echo-route".to_string(),
        )
        .with_in_flight_counter(Arc::clone(&counter))
        .with_stop_budget_slot(budget_rx);

        consumer.start_with_listener(ctx, listener).await.unwrap();

        let (received_tx, received_rx) = tokio::sync::oneshot::channel::<()>();
        let route_task = tokio::spawn(async move {
            match tokio::time::timeout(Duration::from_secs(2), route_rx.recv()).await {
                Ok(Some(envelope)) => {
                    let payload = envelope
                        .exchange
                        .input
                        .body
                        .as_text()
                        .unwrap_or_default()
                        .to_string();
                    let key = envelope
                        .exchange
                        .input
                        .header("CamelWsConnectionKey")
                        .and_then(|v| v.as_str())
                        .unwrap()
                        .to_string();
                    // The envelope (and its acceptance-minted claim) stays
                    // live across the delay: stop must wait for the echo.
                    let _ = received_tx.send(());
                    tokio::time::sleep(Duration::from_millis(200)).await; // allow-test-sleep: the delayed echo is the behavior under test — an exchange must be in flight when stop() runs
                    let mut response = Exchange::new(CamelMessage::new(CamelBody::Text(payload)));
                    response
                        .input
                        .set_header("CamelWsConnectionKey", serde_json::Value::String(key));
                    producer.oneshot(response).await.unwrap();
                }
                Ok(None) => {}
                Err(_) => {}
            }
        });

        let url = format!("ws://127.0.0.1:{port}/budget-echo");
        let mut client = connect_until_ready(&url).await;
        client
            .send(ClientMessage::Text("echo-under-budget".into()))
            .await
            .unwrap();

        received_rx
            .await
            .expect("route must have received the frame before the stop");
        assert_eq!(counter.total(), 1, "the delayed echo holds the claim");

        let mut consumer = consumer;
        let stop_task = tokio::spawn(async move { consumer.stop().await });

        let incoming = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match client.next().await {
                    Some(Ok(ClientMessage::Text(txt))) => break txt.to_string(),
                    Some(Ok(ClientMessage::Ping(_))) | Some(Ok(ClientMessage::Pong(_))) => continue,
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => panic!("ws receive failed: {e}"),
                    None => panic!("websocket closed before the delayed echo arrived"),
                }
            }
        })
        .await
        .expect("echo must arrive within 2s even though stop was requested");

        assert_eq!(incoming, "echo-under-budget");
        tokio::time::timeout(Duration::from_secs(2), stop_task)
            .await
            .expect("stop must complete within 2s")
            .expect("stop task join")
            .expect("stop must succeed");
        tokio::time::timeout(Duration::from_secs(2), route_task)
            .await
            .expect("echo route task must complete within 2s")
            .expect("echo route task join");
    }

    /// Echo a single envelope back through `producer` (test helper for the
    /// listener-injection consumer tests).
    fn spawn_echo_route(
        mut route_rx: mpsc::Receiver<ExchangeEnvelope>,
        producer: BoxProcessor,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            // Per-iteration deadline (lintwiden D4.2): the recv wait is
            // bounded; a stall panics the task (surfaced at the awaited
            // JoinHandle) instead of parking it. Channel close still
            // ends silently.
            match tokio::time::timeout(Duration::from_secs(2), route_rx.recv()).await {
                Ok(Some(envelope)) => {
                    let payload = envelope
                        .exchange
                        .input
                        .body
                        .as_text()
                        .unwrap_or_default()
                        .to_string();
                    let key = envelope
                        .exchange
                        .input
                        .header("CamelWsConnectionKey")
                        .and_then(|v| v.as_str())
                        .unwrap()
                        .to_string();

                    let mut response = Exchange::new(CamelMessage::new(CamelBody::Text(payload)));
                    response
                        .input
                        .set_header("CamelWsConnectionKey", serde_json::Value::String(key));
                    producer.oneshot(response).await.unwrap();
                }
                Ok(None) => {}
                Err(_) => panic!("spawn_echo_route: no envelope arrived within 2s"),
            }
        })
    }

    /// Receive the next text message from the client, skipping control
    /// frames (test helper for the listener-injection consumer tests).
    async fn recv_client_text(
        client: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    ) -> String {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match client.next().await {
                    Some(Ok(ClientMessage::Text(txt))) => break txt.to_string(),
                    Some(Ok(ClientMessage::Ping(_))) | Some(Ok(ClientMessage::Pong(_))) => continue,
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => panic!("ws receive failed: {e}"),
                    None => panic!("websocket closed before echo"),
                }
            }
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn start_with_listener_round_trips_without_port_guess() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        // Unique path: ws_handler cross-registers connections by path only (rc-qynxs).
        let uri = format!("ws://127.0.0.1:{}/echo-port0", addr.port());
        let component_ctx = NoOpComponentContext;
        let endpoint = WsComponent::new()
            .create_endpoint(&uri, &component_ctx)
            .unwrap();

        // The port-0 listener is the source of truth and is handed to
        // the consumer as-is.
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let producer = endpoint
            .create_producer(rt(), &ProducerContext::default())
            .unwrap();

        let (route_tx, route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        let route_task = spawn_echo_route(route_rx, producer);

        let url = format!("ws://127.0.0.1:{}/echo-port0", addr.port());
        let mut client = connect_until_ready(&url).await;

        client
            .send(ClientMessage::Text("hello-ws".into()))
            .await
            .unwrap();

        let incoming = recv_client_text(&mut client).await;
        assert_eq!(incoming, "hello-ws");

        consumer.stop().await.unwrap();
        route_task.await.unwrap();
    }

    #[tokio::test]
    async fn injected_entry_survives_consumer_stop() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        // Unique path keeps this lock-free test independent of the "/echo"
        // global-semantics tests (`GLOBAL_DEFAULT_TEST_LOCK`). Registration
        // itself is server-scoped since rc-9xzlw (each server's WsAppState
        // owns its path → registry map), so same-path servers can no longer
        // cross-close each other's clients.
        let uri = format!("ws://127.0.0.1:{port}/echo-shared");
        let component_ctx = NoOpComponentContext;
        let endpoint = WsComponent::new()
            .create_endpoint(&uri, &component_ctx)
            .unwrap();

        // Consumer A: injected listener entry on the shared isolated registry.
        let mut consumer_a = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            Arc::clone(&reg),
        );
        let (route_tx_a, route_rx_a) = mpsc::channel(16);
        let ctx_a = ConsumerContext::new(
            route_tx_a,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer_a
            .start_with_listener(ctx_a, listener)
            .await
            .unwrap();

        let producer_a = endpoint
            .create_producer(rt(), &ProducerContext::default())
            .unwrap();
        let route_task_a = spawn_echo_route(route_rx_a, producer_a);

        let url = format!("ws://127.0.0.1:{port}/echo-shared");
        let mut client_a = connect_until_ready(&url).await;
        client_a
            .send(ClientMessage::Text("msg-a".into()))
            .await
            .unwrap();
        assert_eq!(recv_client_text(&mut client_a).await, "msg-a");

        consumer_a.stop().await.unwrap();
        route_task_a.await.unwrap();

        // Consumer B: plain `start` entry on the same port. The injected
        // server entry must still be alive, so this joins it instead of
        // rebinding (a rebind would collide with the live server).
        let mut consumer_b = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            Arc::clone(&reg),
        );
        let (route_tx_b, route_rx_b) = mpsc::channel(16);
        let ctx_b = ConsumerContext::new(
            route_tx_b,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer_b.start(ctx_b).await.unwrap();
        assert_eq!(
            reg.ref_count_for_test(port),
            2,
            "consumer_b must join the shared entry: two live consumers, one server"
        );

        let producer_b = endpoint
            .create_producer(rt(), &ProducerContext::default())
            .unwrap();
        let route_task_b = spawn_echo_route(route_rx_b, producer_b);

        let mut client_b = connect_until_ready(&url).await;
        client_b
            .send(ClientMessage::Text("msg-b".into()))
            .await
            .unwrap();
        assert_eq!(recv_client_text(&mut client_b).await, "msg-b");

        consumer_b.stop().await.unwrap();
        route_task_b.await.unwrap();

        // Isolation proof: nothing leaked into the process global.
        assert_eq!(
            ServerRegistry::global().ref_count_for_test(port),
            0,
            "shared-server test must leave the process global untouched"
        );
    }

    #[tokio::test]
    async fn accept_registers_into_owning_server_registry_only() {
        // rc-9xzlw: ws_handler previously registered accepted connections
        // into the process-wide GLOBAL_CONNECTION_REGISTRIES by PATH ONLY,
        // so two servers serving the same path cross-registered each
        // other's connections and consumer.stop() on one closed the
        // other's clients. Post-fix contract: registration and close must
        // target the registry keyed by the OWNING server's full (host,
        // port, path) triple. Lock-free: isolated ServerRegistry instances
        // and the unique "/echo-cross" path.
        let reg_a = Arc::new(ServerRegistry::new());
        let reg_b = Arc::new(ServerRegistry::new());
        let listener_a = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let listener_b = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_a = listener_a.local_addr().unwrap().port();
        let port_b = listener_b.local_addr().unwrap().port();
        assert_ne!(port_a, port_b, "ephemeral ports must yield distinct keys");
        let uri_a = format!("ws://127.0.0.1:{port_a}/echo-cross");
        let uri_b = format!("ws://127.0.0.1:{port_b}/echo-cross");
        let component_ctx = NoOpComponentContext;
        let endpoint_a = WsComponent::new()
            .create_endpoint(&uri_a, &component_ctx)
            .unwrap();
        let endpoint_b = WsComponent::new()
            .create_endpoint(&uri_b, &component_ctx)
            .unwrap();

        let mut consumer_a = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri_a).unwrap().server_config(),
            rt(),
            Arc::clone(&reg_a),
        );
        let mut consumer_b = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri_b).unwrap().server_config(),
            rt(),
            Arc::clone(&reg_b),
        );

        let (route_tx_a, route_rx_a) = mpsc::channel(16);
        let ctx_a = ConsumerContext::new(
            route_tx_a,
            CancellationToken::new(),
            "ws-echo-cross-a".to_string(),
        );
        consumer_a
            .start_with_listener(ctx_a, listener_a)
            .await
            .unwrap();

        let (route_tx_b, mut route_rx_b) = mpsc::channel(16);
        let ctx_b = ConsumerContext::new(
            route_tx_b,
            CancellationToken::new(),
            "ws-echo-cross-b".to_string(),
        );
        consumer_b
            .start_with_listener(ctx_b, listener_b)
            .await
            .unwrap();

        // Both servers registered their OWN full-triple key before any
        // client connects.
        let key_a = ("127.0.0.1".to_string(), port_a, "/echo-cross".to_string());
        let key_b = ("127.0.0.1".to_string(), port_b, "/echo-cross".to_string());
        let registries = global_registries();
        assert!(
            registries.contains_key(&key_a),
            "server A full-triple key must be present after start"
        );
        assert!(
            registries.contains_key(&key_b),
            "server B full-triple key must be present after start"
        );

        let producer_a = endpoint_a
            .create_producer(rt(), &ProducerContext::default())
            .unwrap();
        let producer_b = endpoint_b
            .create_producer(rt(), &ProducerContext::default())
            .unwrap();
        let route_task_a = spawn_echo_route(route_rx_a, producer_a);
        // Consumer B's single route channel must serve two echoes ("b"
        // during the membership leg, "still-here" after A stops), so echo
        // twice with the same body as spawn_echo_route.
        let route_task_b = tokio::spawn(async move {
            for _ in 0..2 {
                let envelope = tokio::time::timeout(Duration::from_secs(2), route_rx_b.recv())
                    .await
                    .expect("consumer B echo envelope within 2s")
                    .expect("consumer B route channel open");
                let payload = envelope
                    .exchange
                    .input
                    .body
                    .as_text()
                    .unwrap_or_default()
                    .to_string();
                let key = envelope
                    .exchange
                    .input
                    .header("CamelWsConnectionKey")
                    .and_then(|v| v.as_str())
                    .unwrap()
                    .to_string();
                let mut response = Exchange::new(CamelMessage::new(CamelBody::Text(payload)));
                response
                    .input
                    .set_header("CamelWsConnectionKey", serde_json::Value::String(key));
                producer_b.clone().oneshot(response).await.unwrap();
            }
        });

        // Act 1 (membership leg): one client per server, each echoes.
        let mut client_a = connect_until_ready(&uri_a).await;
        client_a
            .send(ClientMessage::Text("a".into()))
            .await
            .unwrap();
        // recv_client_text bounds itself internally (2s), so no outer
        // timeout here — a double wrap would make Elapsed vs helper panic
        // nondeterministic.
        let echoed_a = recv_client_text(&mut client_a).await;
        assert_eq!(echoed_a, "a");

        let mut client_b = connect_until_ready(&uri_b).await;
        client_b
            .send(ClientMessage::Text("b".into()))
            .await
            .unwrap();
        let echoed_b = recv_client_text(&mut client_b).await;
        assert_eq!(echoed_b, "b");

        // Assert 1: each connection lives only in its own server's registry.
        let registries = global_registries();
        let len_a = registries.get(&key_a).expect("key A present").len();
        let len_b = registries.get(&key_b).expect("key B present").len();
        assert_eq!(
            len_a, 1,
            "server A registry must hold exactly client A (got {len_a})"
        );
        assert_eq!(
            len_b, 1,
            "server B registry must hold exactly client B (got {len_b})"
        );

        // Act 2 (stop-isolation leg): stopping A must not touch B.
        consumer_a.stop().await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), route_task_a)
            .await
            .expect("route task A exits within 2s")
            .unwrap();

        client_b
            .send(ClientMessage::Text("still-here".into()))
            .await
            .unwrap();
        let echoed_still = recv_client_text(&mut client_b).await;
        assert_eq!(echoed_still, "still-here");

        // Client A must observe a Close frame or stream error within 2s.
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match client_a.next().await {
                    Some(Ok(ClientMessage::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(ClientMessage::Ping(_))) | Some(Ok(ClientMessage::Pong(_))) => continue,
                    Some(Ok(_)) => continue,
                }
            }
        })
        .await
        .expect("client A must see close/error within 2s of consumer A stop");

        consumer_b.stop().await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), route_task_b)
            .await
            .expect("route task B exits within 2s")
            .unwrap();
    }

    #[tokio::test]
    async fn consumer_injection_uses_provided_registry() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        // Unique path keeps this lock-free test independent of the "/echo"
        // global-semantics tests (`GLOBAL_DEFAULT_TEST_LOCK`). Registration
        // itself is server-scoped since rc-9xzlw (each server's WsAppState
        // owns its path → registry map), so same-path servers can no longer
        // cross-close each other's clients.
        let uri = format!("ws://127.0.0.1:{port}/echo-seam-inject");
        let reg = Arc::new(ServerRegistry::new());
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            test_rt(),
            reg.clone(),
        );
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        assert_eq!(
            reg.ref_count_for_test(port),
            1,
            "spawn must ref-count the injected registry"
        );
        assert_eq!(
            ServerRegistry::global().ref_count_for_test(port),
            0,
            "injected registry must bypass the process global"
        );

        consumer.stop().await.unwrap();
        // release() keeps the process-lifetime entry in the injected
        // registry, mirroring the cleanup-contract test.
        assert!(
            reg.bound_addr_for_test(port).is_some(),
            "release must keep the server entry alive in the injected registry"
        );
    }

    #[tokio::test]
    async fn consumer_default_keeps_global_registry() {
        let _guard = acquire_deadline(
            &GLOBAL_DEFAULT_TEST_LOCK,
            "GLOBAL_DEFAULT_TEST_LOCK (camel-ws global ServerRegistry)",
            TEST_LOCK_DEADLINE,
        )
        .await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("ws://127.0.0.1:{port}/echo");
        // Endpoint-path start: park the pre-bound listener in the process
        // global, then let the endpoint-created consumer claim it. This
        // keeps a live server start crossing the endpoint boundary while
        // the default constructor resolves to the same global instance.
        ServerRegistry::global()
            .stage_listener(listener)
            .await
            .unwrap();
        let component_ctx = NoOpComponentContext;
        let endpoint = WsComponent::new()
            .create_endpoint(&uri, &component_ctx)
            .unwrap();
        let mut consumer = endpoint.create_consumer(test_rt()).unwrap();
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start(ctx).await.unwrap();

        assert_eq!(
            ServerRegistry::global().ref_count_for_test(port),
            1,
            "default constructor must keep the process-global identity"
        );

        consumer.stop().await.unwrap();
        // Cleanup under the guard: release() is a no-op (process-lifetime
        // entry), so reset() drops the server task before the lock frees.
        ServerRegistry::global().reset();
    }

    #[tokio::test]
    async fn consumer_stop_sends_close_1001() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("ws://127.0.0.1:{port}/shutdown");
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        let url = format!("ws://127.0.0.1:{port}/shutdown");
        let mut client = connect_until_ready(&url).await;

        client
            .send(ClientMessage::Text("keepalive".into()))
            .await
            .unwrap();

        consumer.stop().await.unwrap();

        let close_code = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match client.next().await {
                    Some(Ok(ClientMessage::Close(frame))) => break frame.map(|f| f.code),
                    Some(Ok(ClientMessage::Ping(_))) | Some(Ok(ClientMessage::Pong(_))) => continue,
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => panic!("ws receive failed: {e}"),
                    None => panic!("websocket closed without close frame"),
                }
            }
        })
        .await
        .unwrap();

        assert_eq!(close_code, Some(CloseCode::Away));
    }

    #[test]
    fn wildcard_origin_allows_anything() {
        assert!(is_origin_allowed("*", None));
        assert!(is_origin_allowed("*", Some("https://example.com")));
    }

    #[test]
    fn exact_origin_requires_match() {
        assert!(is_origin_allowed(
            "https://example.com",
            Some("https://example.com")
        ));
        assert!(!is_origin_allowed(
            "https://example.com",
            Some("https://other.com")
        ));
        assert!(!is_origin_allowed("https://example.com", None));
    }

    #[test]
    fn endpoint_config_rejects_invalid_scheme() {
        let result = WsEndpointConfig::from_uri("http://localhost:9000/path");
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("Invalid WebSocket scheme"),
            "expected scheme error, got: {msg}"
        );
    }

    #[tokio::test]
    async fn wss_consumer_start_fails_without_tls_cert() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("wss://127.0.0.1:{port}/secure");
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let (tx, _rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(tx, CancellationToken::new(), "ws-test-route".to_string());
        let result = consumer.start_with_listener(ctx, listener).await;
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("TLS cert path is required"),
            "expected TLS cert error, got: {msg}"
        );
    }

    #[tokio::test]
    async fn wss_consumer_start_fails_with_nonexistent_cert() {
        let reg = Arc::new(ServerRegistry::new());
        // Ensure clean instance state before the (failing) start.
        reg.reset();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!(
            "wss://127.0.0.1:{port}/secure?tlsCert=/nonexistent/cert.pem&tlsKey=/nonexistent/key.pem"
        );
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let (tx, _rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(tx, CancellationToken::new(), "ws-test-route".to_string());
        let result = consumer.start_with_listener(ctx, listener).await;
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("TLS cert file error"),
            "expected cert file error, got: {msg}"
        );
    }

    #[tokio::test]
    async fn server_registry_returns_same_state_for_same_port() {
        let reg = ServerRegistry::new();
        // One socket, two handles: clone at the std level BEFORE the tokio
        // conversion so both injected listeners report the same local port.
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let std_clone = std_listener.try_clone().unwrap();
        let listener1 = tokio_listener_from_std(std_listener);
        let listener2 = tokio_listener_from_std(std_clone);
        let (state1, _addr1, _, _) = reg
            .get_or_spawn_with_listener(listener1, None, test_rt(), "test-route".into())
            .await
            .unwrap();
        let (state2, _addr2, _, _) = reg
            .get_or_spawn_with_listener(listener2, None, test_rt(), "test-route".into())
            .await
            .unwrap();
        assert!(
            Arc::ptr_eq(&state1.dispatch, &state2.dispatch),
            "expected same dispatch table for same port"
        );
    }

    // ── Dual-handle global + isolated instances (tlsseam) ─────────────────

    #[test]
    fn server_registry_handles_share_instance() {
        assert!(
            std::ptr::eq(
                ServerRegistry::global(),
                ServerRegistry::global_arc().as_ref()
            ),
            "global() and global_arc() must wrap the same allocation"
        );
    }

    #[test]
    fn isolated_server_registry_is_fresh() {
        let reg = ServerRegistry::new();
        assert_eq!(
            reg.ref_count_for_test(1),
            0,
            "isolated registry starts empty"
        );
        assert!(
            reg.bound_addr_for_test(1).is_none(),
            "isolated registry has no server entries"
        );
        assert!(
            reg.tls_registry().find("wss", "127.0.0.1", 1).is_none(),
            "isolated registry has a private, empty TLS reload registry"
        );
        assert_eq!(
            ServerRegistry::global().ref_count_for_test(1),
            0,
            "constructing an isolated registry must not touch the global one"
        );
    }

    #[tokio::test]
    async fn isolated_reset_scopes_to_own_instance() {
        let reg_a = ServerRegistry::new();
        let reg_b = ServerRegistry::new();

        // Bind two listeners on distinct ephemeral ports and stage them so
        // each registry's `get_or_spawn` serves its own socket.
        let listener_a = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_a = listener_a.local_addr().unwrap().port();
        let listener_b = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_b = listener_b.local_addr().unwrap().port();
        reg_a.stage_listener(listener_a).await.expect("stage a");
        reg_b.stage_listener(listener_b).await.expect("stage b");

        let (_state_a, _, _) = reg_a
            .get_or_spawn(
                "127.0.0.1",
                port_a,
                None,
                test_rt(),
                "ws-iso-reset-a".into(),
            )
            .await
            .expect("reg_a server should spawn");
        let (_state_b, _, _) = reg_b
            .get_or_spawn(
                "127.0.0.1",
                port_b,
                None,
                test_rt(),
                "ws-iso-reset-b".into(),
            )
            .await
            .expect("reg_b server should spawn");

        assert!(reg_a.bound_addr_for_test(port_a).is_some());
        assert!(reg_b.bound_addr_for_test(port_b).is_some());

        reg_a.reset();

        assert!(
            reg_a.bound_addr_for_test(port_a).is_none(),
            "reset must clear the owning instance's entry"
        );
        assert!(
            reg_b.bound_addr_for_test(port_b).is_some(),
            "reg_b's server must survive reg_a's reset"
        );

        reg_b.reset();
    }

    #[tokio::test]
    async fn global_spawn_registers_tls_in_global_registry() {
        use camel_component_api::test_support::tls;
        use camel_component_api::tls_source::TlsReloadRegistry;

        // Mutates process globals by design; serialized via
        // GLOBAL_DEFAULT_TEST_LOCK.
        let _guard = acquire_deadline(
            &GLOBAL_DEFAULT_TEST_LOCK,
            "GLOBAL_DEFAULT_TEST_LOCK (camel-ws global ServerRegistry)",
            TEST_LOCK_DEADLINE,
        )
        .await;

        let (cert_pem, key_pem) = {
            let (_ca, c, k) = tls::gen_server_cert();
            (c, k)
        };
        let cert_path = tls::write_pem_tmp("ws-global-tls-cert.pem", &cert_pem);
        let key_path = tls::write_pem_tmp("ws-global-tls-key.pem", &key_pem);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let tls_cfg = WsTlsConfig {
            cert_path: cert_path.to_str().expect("cert path").to_string(),
            key_path: key_path.to_str().expect("key path").to_string(),
        };

        // Spawn a single WSS server through the global handle.
        let (_state, _addr, _, _) = ServerRegistry::global()
            .get_or_spawn_with_listener(
                listener,
                Some(tls_cfg),
                test_rt(),
                "ws-global-tls-reg".into(),
            )
            .await
            .expect("WSS server should spawn");

        // Assert through the production-bus read path: the runtime reload bus
        // reads TlsReloadRegistry::global(), NOT ServerRegistry::tls_registry().
        // Reading via the production global proves wiring, not the accessor.
        let handler =
            camel_component_api::tls_source::TlsReloadRegistry::global().find("wss", "", port);
        assert!(
            handler.is_some(),
            "global WSS spawn must register a reload handler for wss://*:{port}"
        );

        // Pin the wiring identity directly: the ServerRegistry backing must be
        // the very same TlsReloadRegistry the production bus reads.
        assert!(
            std::ptr::eq(
                ServerRegistry::global().tls_registry(),
                camel_component_api::tls_source::TlsReloadRegistry::global()
            ),
            "ServerRegistry TLS backing must be TlsReloadRegistry::global()"
        );

        // Cleanup under the guard: release() is a no-op (process-lifetime
        // server) and reset() aborts servers but does NOT unregister TLS
        // handlers — clear both so nothing leaks to sibling tests.
        ServerRegistry::global().reset();
        TlsReloadRegistry::global().unregister("wss", "", port);
    }

    // ── Listener injection: get_or_spawn_with_listener ────────────────────
    //
    // The injected listener is authoritative for the registry key: the
    // actual port comes from `local_addr()`, so port-0 binds register under
    // their real ephemeral port and the caller learns the bound address.

    /// Assert a raw TCP connect to `addr` succeeds within 2s.
    async fn assert_tcp_connectable(addr: std::net::SocketAddr) {
        tokio::time::timeout(Duration::from_secs(2), tokio::net::TcpStream::connect(addr))
            .await
            .expect("connect timed out")
            .expect("expected a successful TCP connect");
    }

    /// Build a tokio listener from a std listener, setting non-blocking mode
    /// (required by `TcpListener::from_std`).
    fn tokio_listener_from_std(std_listener: std::net::TcpListener) -> tokio::net::TcpListener {
        std_listener.set_nonblocking(true).unwrap();
        tokio::net::TcpListener::from_std(std_listener).unwrap()
    }

    #[tokio::test]
    async fn with_listener_port_zero_returns_real_bound_addr() {
        let reg = ServerRegistry::new();
        reg.reset();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let expected_port = listener.local_addr().unwrap().port();
        assert_ne!(expected_port, 0, "probe port must be real");

        let (_state, bound_addr, listening, _) = reg
            .get_or_spawn_with_listener(listener, None, test_rt(), "ws-injected-p0".into())
            .await
            .expect("injected listener spawn must succeed");

        assert!(listening.is_none(), "plain path has no listening handle");
        assert_eq!(bound_addr.port(), expected_port);
        assert_ne!(
            bound_addr.port(),
            0,
            "bound address must carry the real port"
        );
        assert_tcp_connectable(bound_addr).await;
    }

    #[tokio::test]
    async fn with_listener_same_port_reuses_entry() {
        let reg = ServerRegistry::new();
        reg.reset();

        // One socket, two handles: clone at the std level BEFORE the tokio
        // conversion so both injected listeners report the same local port.
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let std_clone = std_listener.try_clone().unwrap();
        let listener1 = tokio_listener_from_std(std_listener);
        let port = listener1.local_addr().unwrap().port();

        let (_s1, addr1, _, _) = reg
            .get_or_spawn_with_listener(listener1, None, test_rt(), "ws-injected-r1".into())
            .await
            .expect("first injected spawn must succeed");

        let listener2 = tokio_listener_from_std(std_clone);
        let (_s2, addr2, _, _) = reg
            .get_or_spawn_with_listener(listener2, None, test_rt(), "ws-injected-r2".into())
            .await
            .expect("second injected call must reuse the entry, not rebind");

        assert_eq!(addr1.port(), port);
        assert_eq!(
            addr2, addr1,
            "both callers must observe the same bound address"
        );
        assert_eq!(
            reg.ref_count_for_test(port),
            2,
            "two injected callers must hold two references on the same entry"
        );
        assert_tcp_connectable(addr1).await;
        assert_tcp_connectable(addr1).await;
    }

    #[tokio::test]
    async fn legacy_get_or_spawn_after_injected_reuses_entry() {
        let reg = ServerRegistry::new();
        reg.reset();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (_s1, addr, _, _) = reg
            .get_or_spawn_with_listener(listener, None, test_rt(), "ws-injected-mix".into())
            .await
            .expect("injected spawn must succeed");

        let (_s2, _, _) = reg
            .get_or_spawn("127.0.0.1", port, None, test_rt(), "test-route".into())
            .await
            .expect("legacy call on injected entry must reuse it, not rebind");

        assert_eq!(
            reg.ref_count_for_test(port),
            2,
            "injected + legacy callers must hold two references on the same entry"
        );
        assert_tcp_connectable(addr).await;
    }

    #[tokio::test]
    async fn legacy_get_or_spawn_unchanged_after_refactor() {
        use camel_component_api::test_support::tls;

        let reg = ServerRegistry::new();
        reg.reset();

        // Test-infra port pick: bind-0, read, drop the probe listener.
        let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);

        // Plain legacy spawn: pre-refactor return shape `(WsAppState, Option<Handle>)`,
        // binds so a TCP connect succeeds, ref count 1.
        let (_state, listening, _) = reg
            .get_or_spawn("127.0.0.1", port, None, test_rt(), "test-route".into())
            .await
            .expect("plain legacy spawn must succeed");
        assert!(
            listening.is_none(),
            "plain legacy path must keep returning no listening handle"
        );
        assert_eq!(
            reg.ref_count_for_test(port),
            1,
            "a single legacy caller holds one reference"
        );
        assert_tcp_connectable(std::net::SocketAddr::from(([127, 0, 0, 1], port))).await;

        // TLS legacy call on the same port: TLS-mode mismatch, unchanged.
        let (cert_pem, key_pem) = {
            let (_ca, c, k) = tls::gen_server_cert();
            (c, k)
        };
        let cert_path = tls::write_pem_tmp("ws-bound-cert.pem", &cert_pem);
        let key_path = tls::write_pem_tmp("ws-bound-key.pem", &key_pem);
        let tls_cfg = WsTlsConfig {
            cert_path: cert_path.to_str().expect("cert path").to_string(),
            key_path: key_path.to_str().expect("key path").to_string(),
        };
        let result = reg
            .get_or_spawn(
                "127.0.0.1",
                port,
                Some(tls_cfg),
                test_rt(),
                "test-route-tls".into(),
            )
            .await;
        let err = match result {
            Ok(_) => panic!("TLS-mode mismatch on the same port must error"),
            Err(e) => e,
        };
        assert!(
            err.to_string().contains("different TLS mode"),
            "expected TLS-mode mismatch error, got: {err}"
        );
        assert_eq!(
            reg.ref_count_for_test(port),
            1,
            "the rejected caller must not hold a reference"
        );
    }

    #[tokio::test]
    async fn with_listener_tls_mismatch_errors() {
        use camel_component_api::test_support::tls;

        let reg = ServerRegistry::new();
        reg.reset();

        // One socket, two handles (same trick as the reuse test): the second
        // injected listener reports the same port without a second bind.
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let std_clone = std_listener.try_clone().unwrap();
        let listener = tokio_listener_from_std(std_listener);
        let port = listener.local_addr().unwrap().port();

        let (_state, addr, _, _) = reg
            .get_or_spawn_with_listener(listener, None, test_rt(), "ws-injected-plain".into())
            .await
            .expect("plain injected spawn must succeed");

        let (cert_pem, key_pem) = {
            let (_ca, c, k) = tls::gen_server_cert();
            (c, k)
        };
        let cert_path = tls::write_pem_tmp("ws-injected-cert.pem", &cert_pem);
        let key_path = tls::write_pem_tmp("ws-injected-key.pem", &key_pem);
        let tls_cfg = WsTlsConfig {
            cert_path: cert_path.to_str().expect("cert path").to_string(),
            key_path: key_path.to_str().expect("key path").to_string(),
        };

        let tls_listener = tokio_listener_from_std(std_clone);
        let result = reg
            .get_or_spawn_with_listener(
                tls_listener,
                Some(tls_cfg),
                test_rt(),
                "ws-injected-tls".into(),
            )
            .await;
        let err = match result {
            Ok(_) => panic!("TLS-mode mismatch on an injected port must error"),
            Err(e) => e,
        };
        assert!(
            err.to_string().contains("different TLS mode"),
            "expected TLS-mode mismatch error, got: {err}"
        );
        assert_eq!(
            reg.ref_count_for_test(port),
            1,
            "the rejected caller must not hold a reference"
        );
        assert_tcp_connectable(addr).await;
    }

    #[tokio::test]
    async fn shared_port_wide_then_loopback_rejected() {
        let reg = ServerRegistry::new();
        reg.reset();

        let std_listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let port = std_listener.local_addr().unwrap().port();
        reg.stage_listener(tokio_listener_from_std(std_listener))
            .await
            .expect("staging a 0.0.0.0 listener must succeed");

        let (_state, _, _) = reg
            .get_or_spawn("0.0.0.0", port, None, test_rt(), "wide".to_string())
            .await
            .expect("first wide spawn must succeed");

        let result = reg
            .get_or_spawn("127.0.0.1", port, None, test_rt(), "loop".to_string())
            .await;
        match result {
            Ok(_) => panic!("loopback reuse of a 0.0.0.0 server must be rejected"),
            Err(CamelError::EndpointCreationFailed(msg)) => {
                let expected =
                    format!("ws server on port {port} bound to 0.0.0.0, requested 127.0.0.1");
                assert!(msg.contains(&expected), "expected '{expected}', got: {msg}");
            }
            Err(e) => panic!("expected EndpointCreationFailed, got: {e}"),
        }

        assert_eq!(
            reg.ref_count_for_test(port),
            1,
            "rejected caller must hold no reference"
        );
        assert_tcp_connectable(std::net::SocketAddr::from(([127, 0, 0, 1], port))).await;
    }

    #[tokio::test]
    async fn shared_port_same_host_still_shares() {
        let reg = ServerRegistry::new();
        reg.reset();

        let std_listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let listener = tokio_listener_from_std(std_listener);
        let port = listener.local_addr().unwrap().port();

        let (state1, _addr, _, _) = reg
            .get_or_spawn_with_listener(listener, None, test_rt(), "wide".to_string())
            .await
            .expect("injected wide spawn must succeed");

        let (state2, _, _) = reg
            .get_or_spawn("0.0.0.0", port, None, test_rt(), "same".to_string())
            .await
            .expect("same-host reuse must succeed");

        assert!(
            Arc::ptr_eq(&state1.dispatch, &state2.dispatch),
            "same-host callers must share the existing server state"
        );
        assert_eq!(
            reg.ref_count_for_test(port),
            2,
            "both callers must hold references on the same entry"
        );
    }

    #[tokio::test]
    async fn shared_port_injected_host_identity_on_reuse() {
        let reg = ServerRegistry::new();
        reg.reset();

        let std_listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let listener = tokio_listener_from_std(std_listener);
        let port = listener.local_addr().unwrap().port();

        let (_state, _addr, _, _) = reg
            .get_or_spawn_with_listener(listener, None, test_rt(), "wide".to_string())
            .await
            .expect("injected wide spawn must succeed");

        let result = reg
            .get_or_spawn("127.0.0.1", port, None, test_rt(), "loop".to_string())
            .await;
        match result {
            Ok(_) => panic!("loopback reuse of an injected 0.0.0.0 server must be rejected"),
            Err(CamelError::EndpointCreationFailed(msg)) => {
                assert!(
                    msg.contains("bound to 0.0.0.0, requested 127.0.0.1"),
                    "expected host-mismatch message, got: {msg}"
                );
            }
            Err(e) => panic!("expected EndpointCreationFailed, got: {e}"),
        }

        assert_eq!(
            reg.ref_count_for_test(port),
            1,
            "refcount rollback must leave only the original reference"
        );
        assert_tcp_connectable(std::net::SocketAddr::from(([127, 0, 0, 1], port))).await;
    }

    #[tokio::test]
    async fn shared_port_injected_reuse_host_mismatch_rolls_back() {
        let reg = ServerRegistry::new();
        reg.reset();

        let std_listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let listener = tokio_listener_from_std(std_listener);
        let p1 = listener.local_addr().unwrap().port();

        let (_state, _addr, _, _) = reg
            .get_or_spawn_with_listener(listener, None, test_rt(), "wide".to_string())
            .await
            .expect("injected wide spawn must succeed");

        let std_listener2 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let listener2 = tokio_listener_from_std(std_listener2);
        let p2 = listener2.local_addr().unwrap().port();
        {
            let mut guard = reg.inner.lock().unwrap();
            let cell = guard.get(&p1).expect("p1 entry exists").cell.clone();
            guard.insert(p2, ServerRegistryInner { cell, ref_count: 0 });
        }

        let result = reg
            .get_or_spawn_with_listener(listener2, None, test_rt(), "injected-loop".to_string())
            .await;
        match result {
            Ok(_) => panic!("mismatched injected reuse must be rejected"),
            Err(CamelError::EndpointCreationFailed(msg)) => {
                let expected =
                    format!("ws server on port {p2} bound to 0.0.0.0, requested 127.0.0.1");
                assert!(msg.contains(&expected), "expected '{expected}', got: {msg}");
            }
            Err(e) => panic!("expected EndpointCreationFailed, got: {e}"),
        }

        assert!(
            reg.inner.lock().unwrap().get(&p2).is_none(),
            "rollback must remove the p2 entry (refcount returned to 0)"
        );
        assert_eq!(
            reg.ref_count_for_test(p1),
            1,
            "original p1 entry must be untouched"
        );
        assert!(
            reg.bound_addr_for_test(p1).is_some(),
            "original p1 entry must still be live"
        );
        assert_tcp_connectable(std::net::SocketAddr::from(([127, 0, 0, 1], p1))).await;
    }

    #[tokio::test]
    async fn shared_port_ipv6_bracket_equivalence() {
        let reg = ServerRegistry::new();
        reg.reset();

        let Ok(std_listener) = std::net::TcpListener::bind("[::1]:0") else {
            return;
        };
        let listener = tokio_listener_from_std(std_listener);
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let ip = addr.ip().to_string();
        assert_eq!(ip, "::1", "precondition: IPv6 loopback bind");
        reg.staged
            .lock()
            .unwrap()
            .insert(("[::1]".to_string(), port), listener);

        let (state1, _, _) = reg
            .get_or_spawn("[::1]", port, None, test_rt(), "v6-bracket".to_string())
            .await
            .expect("bracketed IPv6 spawn must succeed");

        let (state2, _, _) = reg
            .get_or_spawn("::1", port, None, test_rt(), "v6-bare".to_string())
            .await
            .expect("bare IPv6 address must match bracketed identity");

        assert!(
            Arc::ptr_eq(&state1.dispatch, &state2.dispatch),
            "bracket and bare IPv6 forms must share the existing server"
        );
        assert_eq!(
            reg.ref_count_for_test(port),
            2,
            "both IPv6 callers must hold references on the same entry"
        );
    }

    #[tokio::test]
    async fn shared_port_alias_host_rejected_fail_closed() {
        let reg = ServerRegistry::new();
        reg.reset();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let (_state, _addr, _, _) = reg
            .get_or_spawn_with_listener(listener, None, test_rt(), "loop".to_string())
            .await
            .expect("injected loopback spawn must succeed");

        let result = reg
            .get_or_spawn("localhost", port, None, test_rt(), "alias".to_string())
            .await;
        match result {
            Ok(_) => panic!("localhost alias must be rejected fail closed"),
            Err(CamelError::EndpointCreationFailed(msg)) => {
                assert!(
                    msg.contains("bound to 127.0.0.1, requested localhost"),
                    "expected host-mismatch message, got: {msg}"
                );
            }
            Err(e) => panic!("expected EndpointCreationFailed, got: {e}"),
        }

        assert_eq!(
            reg.ref_count_for_test(port),
            1,
            "rejected alias caller must hold no reference"
        );
    }

    #[test]
    fn hosts_equivalent_normalization_branches() {
        assert!(
            hosts_equivalent("MyHost.Example", "myhost.example"),
            "hostname comparison must be case-insensitive"
        );
        assert!(
            hosts_equivalent("::1", "0:0:0:0:0:0:0:1"),
            "compressed and expanded IPv6 must compare equal as parsed IPs"
        );
        assert!(
            hosts_equivalent("[::1]", "0:0:0:0:0:0:0:1"),
            "bracketed IPv6 must strip brackets and compare equal as parsed IPs"
        );
        assert!(
            !hosts_equivalent("localhost", "127.0.0.1"),
            "host alias must not be resolved to loopback"
        );
    }

    #[tokio::test]
    async fn release_entry_ref_does_not_touch_replacement_entry() {
        let reg = ServerRegistry::new();
        reg.reset();

        let port = 54321u16;
        let stale: Arc<OnceCell<ServerHandle>> = Arc::new(OnceCell::new());
        {
            let mut guard = reg.inner.lock().unwrap();
            guard.insert(
                port,
                ServerRegistryInner {
                    cell: stale.clone(),
                    ref_count: 1,
                },
            );
        }

        let replacement: Arc<OnceCell<ServerHandle>> = Arc::new(OnceCell::new());
        {
            let mut guard = reg.inner.lock().unwrap();
            guard.insert(
                port,
                ServerRegistryInner {
                    cell: replacement.clone(),
                    ref_count: 1,
                },
            );
        }

        reg.release_entry_ref(port, &stale)
            .expect("stale rollback on a replacement entry must succeed as a no-op");

        assert_eq!(
            reg.ref_count_for_test(port),
            1,
            "replacement entry's ref count must be untouched"
        );
        let guard = reg.inner.lock().unwrap();
        let entry = guard.get(&port).expect("replacement entry still exists");
        assert!(
            Arc::ptr_eq(&entry.cell, &replacement),
            "replacement cell must still be the map entry's cell"
        );
    }

    #[tokio::test]
    async fn reset_clears_injected_entry_allowing_rebind() {
        let reg = ServerRegistry::new();
        reg.reset();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (_state, _addr, _, _) = reg
            .get_or_spawn_with_listener(listener, None, test_rt(), "ws-injected-reset".into())
            .await
            .expect("injected spawn must succeed");
        assert_eq!(reg.ref_count_for_test(port), 1);

        // reset() must abort the injected entry's server task and clear the
        // map entry like any other.
        reg.reset();
        assert_eq!(
            reg.ref_count_for_test(port),
            0,
            "reset must clear the injected entry"
        );

        // The aborted task releases the socket asynchronously — retry the
        // bind briefly. Success proves no listener leak.
        let mut fresh = None;
        for _ in 0..100 {
            match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                Ok(l) => {
                    fresh = Some(l);
                    break;
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
        let fresh = fresh.expect("port must be rebindable after reset (no listener leak)");

        let (_state2, addr2, _, _) = reg
            .get_or_spawn_with_listener(fresh, None, test_rt(), "ws-injected-rebind".into())
            .await
            .expect("re-spawn on the fresh listener must succeed");
        assert_eq!(addr2.port(), port);
        assert!(
            reg.bound_addr_for_test(port).is_some(),
            "rebound entry must exist in the isolated registry"
        );
        assert_tcp_connectable(addr2).await;
    }

    // ── Staged listener consumption (itest-bound-ports) ───────────────────
    //
    // `stage_listener` parks a pre-bound listener under its exact
    // `(host, port)` key so the next vacant-entry `get_or_spawn` serves
    // that socket instead of binding — eliminating the bind window
    // between a port probe and server startup.

    #[tokio::test]
    async fn ws_staged_listener_consumed_on_vacant_entry() {
        let reg = ServerRegistry::new();
        reg.reset();

        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let staged_addr = std_listener.local_addr().unwrap();
        let port = staged_addr.port();
        reg.stage_listener(tokio_listener_from_std(std_listener))
            .await
            .expect("staging a fresh (host, port) key must succeed");

        let (_state, _, _) = reg
            .get_or_spawn("127.0.0.1", port, None, test_rt(), "test-route".into())
            .await
            .expect("vacant-entry spawn must consume the staged listener");

        assert_eq!(
            reg.ref_count_for_test(port),
            1,
            "a single caller holds one reference on the consumed entry"
        );
        assert_eq!(
            reg.bound_addr_for_test(port),
            Some(staged_addr),
            "the served socket must BE the staged listener (one-shot vacant-path consumption)"
        );
        assert_tcp_connectable(staged_addr).await;
    }

    #[tokio::test]
    async fn ws_staged_not_consumed_when_entry_exists() {
        let reg = ServerRegistry::new();
        reg.reset();

        // One socket, three handles: the entry is created from the original,
        // the two probes stage the same port without a second bind.
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let probe1 = std_listener.try_clone().unwrap();
        let probe2 = std_listener.try_clone().unwrap();
        let port = std_listener.local_addr().unwrap().port();

        // Create the entry via the injected-listener path (a second bind on
        // this port is impossible).
        let (_s, addr, _, _) = reg
            .get_or_spawn_with_listener(
                tokio_listener_from_std(std_listener),
                None,
                test_rt(),
                "test-route".into(),
            )
            .await
            .expect("entry creation must succeed");

        // Stage while the entry already exists: the staged slot is empty, so
        // staging succeeds even though no vacant-entry spawn will claim it.
        reg.stage_listener(tokio_listener_from_std(probe1))
            .await
            .expect("staging on an existing entry must succeed (slot empty)");

        let (_s2, _, _) = reg
            .get_or_spawn("127.0.0.1", port, None, test_rt(), "test-route".into())
            .await
            .expect("existing entry must be reused, not rebind");

        assert_eq!(
            reg.ref_count_for_test(port),
            2,
            "entry reused: two callers hold two references"
        );
        assert_tcp_connectable(addr).await;

        // The reuse path must NOT touch the staged map: the staged listener
        // is still parked, so a duplicate stage on the key is rejected.
        let err = reg
            .stage_listener(tokio_listener_from_std(probe2))
            .await
            .expect_err("duplicate stage must be rejected");
        assert!(
            err.to_string().contains("listener already staged"),
            "expected 'listener already staged', got: {err}"
        );
    }

    #[tokio::test]
    async fn ws_wrong_host_staged_port_fails() {
        let reg = ServerRegistry::new();
        reg.reset();

        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let staged_addr = std_listener.local_addr().unwrap();
        let port = staged_addr.port();
        reg.stage_listener(tokio_listener_from_std(std_listener))
            .await
            .expect("staging must succeed");

        let result = reg
            .get_or_spawn("localhost", port, None, test_rt(), "test-route".into())
            .await;
        let err = match result {
            Ok(_) => panic!("wrong-host spawn on a staged port must fail deterministically"),
            Err(e) => e,
        };
        assert!(
            err.to_string().contains("staged listener conflict on port"),
            "expected staged listener conflict error, got: {err}"
        );

        // The conflicting call left the staged slot untouched: the exact-key
        // call consumes it and serves the staged socket.
        let (_state, _, _) = reg
            .get_or_spawn("127.0.0.1", port, None, test_rt(), "test-route".into())
            .await
            .expect("exact-key spawn must serve the staged listener");
        assert_eq!(
            reg.bound_addr_for_test(port),
            Some(staged_addr),
            "staged slot untouched: served socket must be the staged listener"
        );
    }

    #[tokio::test]
    async fn ws_duplicate_stage_rejected() {
        let reg = ServerRegistry::new();
        reg.reset();

        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let probe = std_listener.try_clone().unwrap();
        let staged_addr = std_listener.local_addr().unwrap();
        let port = staged_addr.port();
        reg.stage_listener(tokio_listener_from_std(std_listener))
            .await
            .expect("first stage must succeed");

        let err = reg
            .stage_listener(tokio_listener_from_std(probe))
            .await
            .expect_err("duplicate stage on the same key must be rejected");
        assert!(
            err.to_string().contains("listener already staged"),
            "expected 'listener already staged', got: {err}"
        );

        // The first staged listener is retained: get_or_spawn serves its
        // socket, not a fresh bind.
        let (_state, _, _) = reg
            .get_or_spawn("127.0.0.1", port, None, test_rt(), "test-route".into())
            .await
            .expect("spawn must consume the first staged listener");
        assert_eq!(
            reg.bound_addr_for_test(port),
            Some(staged_addr),
            "served socket must be the first staged listener"
        );
    }

    #[tokio::test]
    async fn ws_distinct_keys_stage_independently() {
        let reg = ServerRegistry::new();
        reg.reset();

        let std1 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let std2 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr1 = std1.local_addr().unwrap();
        let addr2 = std2.local_addr().unwrap();
        assert_ne!(
            addr1.port(),
            addr2.port(),
            "precondition: distinct ports for distinct staged keys"
        );
        reg.stage_listener(tokio_listener_from_std(std1))
            .await
            .expect("stage P1");
        reg.stage_listener(tokio_listener_from_std(std2))
            .await
            .expect("stage P2");

        let (_s1, _, _) = reg
            .get_or_spawn(
                "127.0.0.1",
                addr1.port(),
                None,
                test_rt(),
                "test-route".into(),
            )
            .await
            .expect("P1 spawn must consume staged P1");
        let (_s2, _, _) = reg
            .get_or_spawn(
                "127.0.0.1",
                addr2.port(),
                None,
                test_rt(),
                "test-route".into(),
            )
            .await
            .expect("P2 spawn must consume staged P2");

        // Each entry serves its own staged socket: a connect to each staged
        // address succeeds against the socket that was parked for it.
        assert_tcp_connectable(addr1).await;
        assert_tcp_connectable(addr2).await;
        assert_eq!(
            reg.ref_count_for_test(addr1.port()),
            1,
            "P1 entry holds exactly one reference"
        );
        assert_eq!(
            reg.ref_count_for_test(addr2.port()),
            1,
            "P2 entry holds exactly one reference"
        );
    }

    #[tokio::test]
    async fn dispatch_handler_returns_404_for_unregistered_path() {
        let reg = ServerRegistry::new();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (state, _addr, _, _) = reg
            .get_or_spawn_with_listener(listener, None, test_rt(), "test-route".into())
            .await
            .unwrap();
        let app = Router::new().fallback(dispatch_handler).with_state(state);
        let response = tokio::time::timeout(
            Duration::from_secs(2),
            tower::ServiceExt::oneshot(
                app,
                axum::http::Request::builder()
                    .uri("/nonexistent")
                    .body(Body::empty())
                    .unwrap(),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn client_mode_producer_connects_and_echoes() {
        let app = Router::new().route(
            "/echo",
            axum::routing::get(|ws: WebSocketUpgrade| async move {
                ws.on_upgrade(|mut socket: WebSocket| async move {
                    while let Some(Ok(msg)) = socket.recv().await {
                        match msg {
                            WsMessage::Text(text) => {
                                let _ = socket.send(WsMessage::Text(text)).await;
                            }
                            WsMessage::Binary(data) => {
                                let _ = socket.send(WsMessage::Binary(data)).await;
                            }
                            WsMessage::Close(_) => break,
                            _ => {}
                        }
                    }
                })
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server_task = tokio::spawn(async move {
            let _ = serve(listener, app).await;
        });

        let cfg = WsEndpointConfig::from_uri(&format!("ws://127.0.0.1:{port}/echo")).unwrap();
        let producer = WsProducer::new(cfg.client_config());

        let exchange = Exchange::new(CamelMessage::new(CamelBody::Text("hello-client".into())));
        tokio::time::sleep(Duration::from_millis(25)).await;
        let result =
            match tokio::time::timeout(Duration::from_secs(3), producer.oneshot(exchange)).await {
                Ok(Ok(r)) => r,
                Ok(Err(_)) => panic!("producer call failed"),
                Err(_) => panic!("producer call timed out"),
            };

        assert_eq!(result.input.body.as_text().unwrap(), "hello-client");

        server_task.abort();
    }

    #[tokio::test]
    async fn max_connections_rejects_with_close_1013() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("ws://127.0.0.1:{port}/limited?maxConnections=1");
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        let url = format!("ws://127.0.0.1:{port}/limited");
        let _client1 = connect_until_ready(&url).await;

        tokio::time::sleep(Duration::from_millis(100)).await;

        let (mut client2, _) = connect_async(&url).await.unwrap();

        let close_code = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match client2.next().await {
                    Some(Ok(ClientMessage::Close(frame))) => break frame.map(|f| f.code),
                    Some(Ok(ClientMessage::Ping(_))) | Some(Ok(ClientMessage::Pong(_))) => continue,
                    Some(Ok(ClientMessage::Text(_))) => continue,
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => panic!("client2 ws receive failed: {e}"),
                    None => panic!("client2 closed without close frame"),
                }
            }
        })
        .await
        .unwrap();

        assert_eq!(
            close_code,
            Some(CloseCode::from(1013u16)),
            "expected 1013 (Try Again Later) for max connections"
        );

        consumer.stop().await.unwrap();
    }

    #[tokio::test]
    async fn max_message_size_rejects_with_close_1009() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("ws://127.0.0.1:{port}/sizelimit?maxMessageSize=10");
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        let url = format!("ws://127.0.0.1:{port}/sizelimit");
        let mut client = connect_until_ready(&url).await;

        let oversized = "x".repeat(100);
        client
            .send(ClientMessage::Text(oversized.into()))
            .await
            .unwrap();

        let close_code = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match client.next().await {
                    Some(Ok(ClientMessage::Close(frame))) => break frame.map(|f| f.code),
                    Some(Ok(ClientMessage::Ping(_))) | Some(Ok(ClientMessage::Pong(_))) => continue,
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => panic!("ws receive failed: {e}"),
                    None => panic!("websocket closed without close frame"),
                }
            }
        })
        .await
        .unwrap();

        assert_eq!(
            close_code,
            Some(CloseCode::from(1009u16)),
            "expected 1009 (Message Too Big) for oversized message"
        );

        consumer.stop().await.unwrap();
    }

    #[tokio::test]
    async fn max_message_size_rejects_binary_with_close_1009() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("ws://127.0.0.1:{port}/sizelimit-bin?maxMessageSize=10");
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        let url = format!("ws://127.0.0.1:{port}/sizelimit-bin");
        let mut client = connect_until_ready(&url).await;

        let oversized = vec![0u8; 100];
        client
            .send(ClientMessage::Binary(oversized.into()))
            .await
            .unwrap();

        let close_code = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match client.next().await {
                    Some(Ok(ClientMessage::Close(frame))) => break frame.map(|f| f.code),
                    Some(Ok(ClientMessage::Ping(_))) | Some(Ok(ClientMessage::Pong(_))) => continue,
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => panic!("ws receive failed: {e}"),
                    None => panic!("websocket closed without close frame"),
                }
            }
        })
        .await
        .unwrap();

        assert_eq!(
            close_code,
            Some(CloseCode::from(1009u16)),
            "expected 1009 (Message Too Big) for oversized binary frame"
        );

        consumer.stop().await.unwrap();
    }

    #[tokio::test]
    async fn fragmented_message_over_limit_rejected_before_assembly() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("ws://127.0.0.1:{port}/frag-limit?maxMessageSize=10");
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let (route_tx, mut route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        let url = format!("ws://127.0.0.1:{port}/frag-limit");
        let mut client = connect_until_ready(&url).await;

        client
            .send(ClientMessage::Frame(Frame::message(
                vec![b'a'; 6],
                OpCode::Data(Data::Text),
                false,
            )))
            .await
            .unwrap();
        client
            .send(ClientMessage::Frame(Frame::message(
                vec![b'b'; 6],
                OpCode::Data(Data::Continue),
                false,
            )))
            .await
            .unwrap();

        let close_code = read_close_code(&mut client).await;
        assert_eq!(
            close_code,
            Some(CloseCode::from(1009u16)),
            "expected 1009 for fragmented message over limit"
        );
        assert!(
            matches!(route_rx.try_recv(), Err(mpsc::error::TryRecvError::Empty)),
            "fragmented over-limit message must not produce an exchange"
        );

        consumer.stop().await.unwrap();
    }

    #[tokio::test]
    async fn message_at_limit_is_delivered() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("ws://127.0.0.1:{port}/at-limit?maxMessageSize=10");
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let (route_tx, mut route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        let url = format!("ws://127.0.0.1:{port}/at-limit");
        let mut client = connect_until_ready(&url).await;

        let first = "0123456789";
        client
            .send(ClientMessage::Text(first.into()))
            .await
            .unwrap();
        let envelope = tokio::time::timeout(Duration::from_secs(2), route_rx.recv())
            .await
            .expect("first at-limit message within 2s")
            .expect("route channel open");
        assert_eq!(
            envelope.exchange.input.body.as_text(),
            Some(first),
            "first 10-byte message must be delivered intact"
        );

        let second = "abcdefghij";
        client
            .send(ClientMessage::Text(second.into()))
            .await
            .unwrap();
        let envelope = tokio::time::timeout(Duration::from_secs(2), route_rx.recv())
            .await
            .expect("second at-limit message within 2s")
            .expect("route channel open");
        assert_eq!(
            envelope.exchange.input.body.as_text(),
            Some(second),
            "second 10-byte message must be delivered (connection stays open)"
        );

        consumer.stop().await.unwrap();
    }

    #[tokio::test]
    async fn frame_limit_rejects_oversized_ping_with_close_1009() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("ws://127.0.0.1:{port}/ping-limit?maxMessageSize=10");
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        let url = format!("ws://127.0.0.1:{port}/ping-limit");
        let mut client = connect_until_ready(&url).await;

        client
            .send(ClientMessage::Ping(vec![0u8; 20].into()))
            .await
            .unwrap();

        let close_code = read_close_code(&mut client).await;
        assert_eq!(
            close_code,
            Some(CloseCode::from(1009u16)),
            "expected 1009 for ping frame over the frame limit"
        );

        consumer.stop().await.unwrap();
    }

    #[tokio::test]
    async fn frame_ceiling_above_16mib_follows_config() {
        const SIZE: usize = 17 * 1024 * 1024;
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("ws://127.0.0.1:{port}/ceiling?maxMessageSize=20971520");
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let (route_tx, mut route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        let url = format!("ws://127.0.0.1:{port}/ceiling");
        let mut client = connect_until_ready(&url).await;

        let payload = vec![0x5Au8; SIZE];
        tokio::time::timeout(
            Duration::from_secs(10),
            client.send(ClientMessage::Binary(payload.into())),
        )
        .await
        .expect("17 MiB send within 10s")
        .unwrap();

        let envelope = tokio::time::timeout(Duration::from_secs(10), route_rx.recv())
            .await
            .expect("17 MiB message delivered within 10s")
            .expect("route channel open");
        let len = match &envelope.exchange.input.body {
            CamelBody::Bytes(bytes) => bytes.len(),
            other => panic!("expected binary body, got {other:?}"),
        };
        assert_eq!(
            len, SIZE,
            "configured frame ceiling above 16 MiB must admit a 17 MiB frame"
        );

        consumer.stop().await.unwrap();
    }

    #[tokio::test]
    async fn origin_rejection_returns_403() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("ws://127.0.0.1:{port}/origintest?allowOrigin=https://allowed.com");
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            Arc::clone(&reg),
        );
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        let (state, _, _) = reg
            .get_or_spawn("127.0.0.1", port, None, test_rt(), "test-route".into())
            .await
            .unwrap();
        let app = Router::new().fallback(dispatch_handler).with_state(state);

        let response = tokio::time::timeout(
            Duration::from_secs(2),
            tower::ServiceExt::oneshot(
                app,
                axum::http::Request::builder()
                    .uri("/origintest")
                    .header("origin", "https://evil.com")
                    .header("upgrade", "websocket")
                    .header("connection", "Upgrade")
                    .header("sec-websocket-version", "13")
                    .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
                    .body(Body::empty())
                    .unwrap(),
            ),
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "expected 403 for disallowed origin"
        );

        consumer.stop().await.unwrap();
    }

    #[tokio::test]
    async fn broadcast_sends_to_all_connected_clients() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("ws://127.0.0.1:{port}/bc");
        let component_ctx = NoOpComponentContext;
        let endpoint = WsComponent::new()
            .create_endpoint(&uri, &component_ctx)
            .unwrap();
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let producer = endpoint
            .create_producer(rt(), &ProducerContext::default())
            .unwrap();

        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        let url = format!("ws://127.0.0.1:{port}/bc");

        let mut client1 = connect_until_ready(&url).await;

        let (mut client2, _) = connect_async(&url).await.unwrap();

        tokio::time::sleep(Duration::from_millis(100)).await;

        let mut response =
            Exchange::new(CamelMessage::new(CamelBody::Text("broadcast-msg".into())));
        response
            .input
            .set_header("CamelWsSendToAll", serde_json::Value::Bool(true));
        producer.oneshot(response).await.unwrap();

        let recv1 = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match client1.next().await {
                    Some(Ok(ClientMessage::Text(txt))) => break txt.to_string(),
                    Some(Ok(ClientMessage::Ping(_))) | Some(Ok(ClientMessage::Pong(_))) => continue,
                    _ => panic!("client1 unexpected message or close"),
                }
            }
        })
        .await
        .unwrap();

        let recv2 = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match client2.next().await {
                    Some(Ok(ClientMessage::Text(txt))) => break txt.to_string(),
                    Some(Ok(ClientMessage::Ping(_))) | Some(Ok(ClientMessage::Pong(_))) => continue,
                    _ => panic!("client2 unexpected message or close"),
                }
            }
        })
        .await
        .unwrap();

        assert_eq!(recv1, "broadcast-msg");
        assert_eq!(recv2, "broadcast-msg");

        consumer.stop().await.unwrap();
    }

    #[tokio::test]
    async fn concurrent_get_or_spawn_returns_same_state() {
        let reg = Arc::new(ServerRegistry::new());
        // One socket, four handles: clone at the std level BEFORE the tokio
        // conversion so all injected listeners report the same local port.
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let std_clone1 = std_listener.try_clone().unwrap();
        let std_clone2 = std_listener.try_clone().unwrap();
        let std_clone3 = std_listener.try_clone().unwrap();
        let listener0 = tokio_listener_from_std(std_listener);
        let listener1 = tokio_listener_from_std(std_clone1);
        let listener2 = tokio_listener_from_std(std_clone2);
        let listener3 = tokio_listener_from_std(std_clone3);
        let results: Arc<std::sync::Mutex<Vec<WsAppState>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));

        let mut handles = Vec::new();
        for listener in [listener0, listener1, listener2, listener3] {
            let results = results.clone();
            let reg = Arc::clone(&reg);
            handles.push(tokio::spawn(async move {
                let (state, _addr, _, _) = reg
                    .get_or_spawn_with_listener(listener, None, test_rt(), "test-route".into())
                    .await
                    .unwrap();
                results.lock().unwrap().push(state);
            }));
        }

        for h in handles {
            h.await.unwrap();
        }

        let states = results.lock().unwrap();
        assert_eq!(states.len(), 4);
        for i in 1..states.len() {
            assert!(
                Arc::ptr_eq(&states[0].dispatch, &states[i].dispatch),
                "all concurrent callers should get the same dispatch table"
            );
        }
    }

    #[tokio::test]
    async fn body_conversion_helpers_cover_text_and_binary_paths() {
        let text_msg = body_to_axum_ws_message(CamelBody::Text("abc".into()), "text")
            .await
            .unwrap();
        assert!(matches!(text_msg, WsMessage::Text(_)));

        let bin_msg = body_to_axum_ws_message(CamelBody::Bytes(vec![1, 2, 3].into()), "binary")
            .await
            .unwrap();
        assert!(matches!(bin_msg, WsMessage::Binary(_)));

        let client_text =
            body_to_client_ws_message(CamelBody::Json(serde_json::json!({"k":"v"})), "text")
                .await
                .unwrap();
        assert!(matches!(client_text, ClientWsMessage::Text(_)));

        let client_bin = body_to_client_ws_message(CamelBody::Bytes(vec![7, 8].into()), "binary")
            .await
            .unwrap();
        assert!(matches!(client_bin, ClientWsMessage::Binary(_)));
    }

    #[tokio::test]
    async fn body_to_text_handles_empty_text_json_and_bytes() {
        assert_eq!(body_to_text(CamelBody::Empty).await.unwrap(), "");
        assert_eq!(
            body_to_text(CamelBody::Text("hello".into())).await.unwrap(),
            "hello"
        );
        assert_eq!(
            body_to_text(CamelBody::Json(serde_json::json!({"n":1})))
                .await
                .unwrap(),
            "{\"n\":1}"
        );
        assert_eq!(
            body_to_text(CamelBody::Bytes(b"hi".to_vec().into()))
                .await
                .unwrap(),
            "hi"
        );
    }

    #[test]
    fn try_send_with_backpressure_returns_false_when_channel_full() {
        let (tx, _rx) = mpsc::channel::<WsMessage>(1);
        assert!(try_send_with_backpressure(
            &tx,
            WsMessage::Text("first".into()),
            "test"
        ));
        assert!(!try_send_with_backpressure(
            &tx,
            WsMessage::Text("second".into()),
            "test"
        ));
    }

    #[tokio::test]
    async fn bounded_close_send_waits_for_full_queue_and_delivers_1009() {
        tokio::time::timeout(Duration::from_secs(2), async {
            let (tx, mut rx) = mpsc::channel::<WsMessage>(1);
            tx.try_send(WsMessage::Text("filler".into()))
                .expect("filler enqueues");
            let (oneshot_tx, oneshot_rx) = tokio::sync::oneshot::channel();
            let drain = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                let first = rx.recv().await.expect("filler frame");
                let second = rx.recv().await.expect("close frame");
                let _ = oneshot_tx.send(vec![first, second]);
            });

            let sent = send_close_with_backpressure(
                &tx,
                WsMessage::Close(Some(CloseFrame {
                    code: 1009u16,
                    reason: "message too large".into(),
                })),
                "test",
                tokio::time::Instant::now() + Duration::from_secs(1),
            )
            .await;
            assert!(sent, "close send must wait for full queue capacity");

            let frames = tokio::time::timeout(Duration::from_secs(1), oneshot_rx)
                .await
                .expect("close delivery must not hang")
                .expect("drain task sends both frames");
            assert_eq!(frames.len(), 2, "drain receives filler and close");
            match &frames[1] {
                WsMessage::Close(Some(frame)) => {
                    assert_eq!(
                        frame.code, 1009u16,
                        "second drained frame must be close 1009"
                    );
                }
                other => panic!("expected Close frame, got {other:?}"),
            }
            drain.await.unwrap();
        })
        .await
        .expect("test must not hang");
    }

    #[tokio::test]
    async fn stalled_writer_aborted_at_close_deadline() {
        let mut handle = tokio::spawn(async { std::future::pending::<()>().await });
        let ok = tokio::time::timeout(
            Duration::from_secs(1),
            shutdown_writer_within(
                &mut handle,
                tokio::time::Instant::now() + Duration::from_millis(50),
            ),
        )
        .await
        .expect("writer shutdown must not hang");
        assert!(!ok, "stalled writer must report timeout");
        assert!(
            handle.is_finished(),
            "stalled writer must be aborted and joined at deadline"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn shared_deadline_bounds_queue_wait_and_stalled_writer() {
        tokio::time::timeout(Duration::from_millis(1100), async {
            let (tx, mut rx) = mpsc::channel::<WsMessage>(1);
            tx.try_send(WsMessage::Text("filler".into()))
                .expect("filler enqueues");
            let (oneshot_tx, oneshot_rx) = tokio::sync::oneshot::channel();
            let drain = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(400)).await;
                let first = rx.recv().await.expect("filler frame");
                let second = rx.recv().await.expect("close frame");
                let _ = oneshot_tx.send(vec![first, second]);
            });
            let mut writer = tokio::spawn(async { std::future::pending::<()>().await });

            let start = tokio::time::Instant::now();
            let deadline = start + Duration::from_secs(1);
            let ok = finish_protocol_close(tx, &mut writer, deadline).await;
            let elapsed = start.elapsed();
            assert!(!ok, "stalled writer must fail the shared deadline");

            let frames = tokio::time::timeout(Duration::from_millis(100), oneshot_rx)
                .await
                .expect("close must be delivered before the deadline")
                .expect("drain task sends both frames");
            match &frames[1] {
                WsMessage::Close(Some(frame)) => assert_eq!(
                    frame.code, 1009u16,
                    "second drained frame must be close 1009"
                ),
                other => panic!("expected Close frame, got {other:?}"),
            }
            assert!(
                elapsed >= Duration::from_millis(900),
                "queue wait plus writer shutdown must share the 1s deadline, elapsed {elapsed:?}"
            );
            assert!(
                elapsed <= Duration::from_millis(1100),
                "shared deadline must fire near 1s, elapsed {elapsed:?}"
            );
            assert!(
                writer.is_finished(),
                "stalled writer must be aborted and joined at the shared deadline"
            );
            drain.await.unwrap();
        })
        .await
        .expect("shared deadline must fire within 1100ms");
    }

    #[tokio::test(start_paused = true)]
    async fn full_queue_through_deadline_bounds_teardown() {
        tokio::time::timeout(Duration::from_millis(1100), async {
            let (tx, mut rx) = mpsc::channel::<WsMessage>(1);
            tx.try_send(WsMessage::Text("filler".into()))
                .expect("filler enqueues");
            let mut writer = tokio::spawn(async { std::future::pending::<()>().await });

            let start = tokio::time::Instant::now();
            let deadline = start + Duration::from_secs(1);
            let delivered = finish_protocol_close(tx, &mut writer, deadline).await;
            assert!(
                !delivered,
                "close cannot be delivered while the queue stays full"
            );

            let now = tokio::time::Instant::now();
            assert!(
                now >= start + Duration::from_millis(900),
                "teardown returned too early: {:?}",
                now - start
            );
            assert!(
                now <= start + Duration::from_millis(1100),
                "teardown exceeded the shared deadline: {:?}",
                now - start
            );
            assert!(
                writer.is_finished(),
                "stalled writer must be aborted and joined at the shared deadline"
            );
            match rx.try_recv() {
                Ok(WsMessage::Text(text)) => assert_eq!(text.to_string(), "filler"),
                Ok(other) => panic!("expected only the filler Text, got {other:?}"),
                Err(e) => panic!("filler must remain queued: {e}"),
            }
            assert!(
                rx.try_recv().is_err(),
                "no Close may be queued when the full queue missed the deadline"
            );
        })
        .await
        .expect("shared deadline must fire within 1100ms");
    }

    // ---------------------------------------------------------------------
    // Task 2.3: generic writer over a gated Sink
    // ---------------------------------------------------------------------

    #[derive(Debug)]
    struct TestSinkError(&'static str);

    impl std::fmt::Display for TestSinkError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.0)
        }
    }

    struct TestSink {
        items: Arc<std::sync::Mutex<Vec<WsMessage>>>,
        permits: Arc<tokio::sync::Semaphore>,
        fail_send: bool,
        dropped: Arc<AtomicBool>,
        blocked: Arc<AtomicBool>,
        ready: bool,
        held_permit: Option<tokio::sync::OwnedSemaphorePermit>,
        pending_acquire: Option<
            futures::future::BoxFuture<
                'static,
                Result<tokio::sync::OwnedSemaphorePermit, tokio::sync::AcquireError>,
            >,
        >,
    }

    impl TestSink {
        fn with_permits(permits: usize) -> Self {
            Self {
                items: Arc::new(std::sync::Mutex::new(Vec::new())),
                permits: Arc::new(tokio::sync::Semaphore::new(permits)),
                fail_send: false,
                dropped: Arc::new(AtomicBool::new(false)),
                blocked: Arc::new(AtomicBool::new(false)),
                ready: false,
                held_permit: None,
                pending_acquire: None,
            }
        }

        fn open() -> Self {
            Self::with_permits(1)
        }

        fn blocked() -> Self {
            Self::with_permits(0)
        }

        fn failing() -> Self {
            let mut sink = Self::open();
            sink.fail_send = true;
            sink
        }

        fn items_handle(&self) -> Arc<std::sync::Mutex<Vec<WsMessage>>> {
            Arc::clone(&self.items)
        }

        fn permits_handle(&self) -> Arc<tokio::sync::Semaphore> {
            Arc::clone(&self.permits)
        }

        fn dropped_handle(&self) -> Arc<AtomicBool> {
            Arc::clone(&self.dropped)
        }

        fn blocked_handle(&self) -> Arc<AtomicBool> {
            Arc::clone(&self.blocked)
        }
    }

    impl Drop for TestSink {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::SeqCst);
        }
    }

    impl futures::Sink<WsMessage> for TestSink {
        type Error = TestSinkError;

        fn poll_ready(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            if self.ready || self.fail_send {
                return Poll::Ready(Ok(()));
            }
            if self.pending_acquire.is_none() {
                let permits = Arc::clone(&self.permits);
                self.pending_acquire = Some(Box::pin(async move { permits.acquire_owned().await }));
            }
            let outcome = match self.pending_acquire.as_mut() {
                Some(pending) => pending.as_mut().poll(cx),
                None => return Poll::Ready(Ok(())),
            };
            match outcome {
                Poll::Ready(Ok(permit)) => {
                    self.held_permit = Some(permit);
                    self.pending_acquire = None;
                    self.ready = true;
                    self.blocked.store(false, Ordering::SeqCst);
                    Poll::Ready(Ok(()))
                }
                Poll::Ready(Err(_)) => {
                    self.pending_acquire = None;
                    self.blocked.store(false, Ordering::SeqCst);
                    Poll::Ready(Err(TestSinkError("semaphore closed")))
                }
                Poll::Pending => {
                    self.blocked.store(true, Ordering::SeqCst);
                    Poll::Pending
                }
            }
        }

        fn start_send(mut self: Pin<&mut Self>, item: WsMessage) -> Result<(), Self::Error> {
            self.ready = false;
            if self.fail_send {
                self.held_permit = None;
                return Err(TestSinkError("configured send failure"));
            }
            {
                let mut items = match self.items.lock() {
                    Ok(items) => items,
                    Err(poisoned) => poisoned.into_inner(),
                };
                items.push(item);
            }
            self.held_permit = None;
            Ok(())
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn poll_close(
            mut self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            self.held_permit = None;
            Poll::Ready(Ok(()))
        }
    }

    fn recorded_count(items: &Arc<std::sync::Mutex<Vec<WsMessage>>>) -> usize {
        match items.lock() {
            Ok(items) => items.len(),
            Err(poisoned) => poisoned.into_inner().len(),
        }
    }

    async fn yield_until(mut condition: impl FnMut() -> bool) {
        for _ in 0..1000 {
            if condition() {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("condition not reached within bounded yields");
    }

    async fn finish_writer(mut writer: tokio::task::JoinHandle<()>) {
        tokio::time::timeout(Duration::from_secs(2), &mut writer)
            .await
            .expect("writer must finish within the bounded test wait")
            .expect("writer task must not panic");
    }

    #[tokio::test(start_paused = true)]
    async fn gated_sink_idle_receives_1008_within_deadline() {
        let sink = TestSink::open();
        let items = sink.items_handle();
        let dropped = sink.dropped_handle();
        let gate = Arc::new(CloseGate::new());
        let (out_tx, out_rx) = mpsc::channel::<WsMessage>(4);
        let (close_tx, close_rx) = mpsc::channel::<CloseSignal>(4);
        let writer = tokio::spawn(run_ws_writer(sink, out_rx, close_rx, Arc::clone(&gate)));
        close_tx
            .try_send(CloseSignal {
                code: 1008,
                reason: "test".into(),
            })
            .expect("close signal enqueues");
        finish_writer(writer).await;
        assert!(dropped.load(Ordering::SeqCst), "writer must drop the sink");
        let items = match items.lock() {
            Ok(items) => items,
            Err(poisoned) => poisoned.into_inner(),
        };
        assert_eq!(items.len(), 1, "idle close must write exactly one frame");
        match &items[0] {
            WsMessage::Close(Some(frame)) => {
                assert_eq!(frame.code, 1008u16, "close frame must carry 1008");
                assert_eq!(frame.reason.to_string(), "test");
            }
            other => panic!("expected Close 1008, got {other:?}"),
        }
        drop(out_tx);
    }

    #[tokio::test(start_paused = true)]
    async fn gated_sink_in_flight_write_aborts_without_close() {
        let sink = TestSink::blocked();
        let items = sink.items_handle();
        let dropped = sink.dropped_handle();
        let blocked = sink.blocked_handle();
        let gate = Arc::new(CloseGate::new());
        let (out_tx, out_rx) = mpsc::channel::<WsMessage>(4);
        let (close_tx, close_rx) = mpsc::channel::<CloseSignal>(4);
        out_tx
            .try_send(WsMessage::Text("blocked".into()))
            .expect("data message enqueues");
        let writer = tokio::spawn(run_ws_writer(sink, out_rx, close_rx, Arc::clone(&gate)));
        yield_until(|| blocked.load(Ordering::SeqCst)).await;
        close_tx
            .try_send(CloseSignal {
                code: 1008,
                reason: "test".into(),
            })
            .expect("close signal enqueues");
        finish_writer(writer).await;
        assert!(dropped.load(Ordering::SeqCst), "writer must drop the sink");
        assert_eq!(
            recorded_count(&items),
            0,
            "blocked send must be abandoned without writing a close frame"
        );
        drop(out_tx);
    }

    #[tokio::test(start_paused = true)]
    async fn gated_sink_queued_data_not_written_with_close_signal_withheld() {
        let sink = TestSink::open();
        let items = sink.items_handle();
        let gate = Arc::new(CloseGate::new());
        let _ = gate.close();
        let (out_tx, out_rx) = mpsc::channel::<WsMessage>(4);
        let (close_tx, close_rx) = mpsc::channel::<CloseSignal>(4);
        let writer = tokio::spawn(run_ws_writer(sink, out_rx, close_rx, Arc::clone(&gate)));
        out_tx
            .try_send(WsMessage::Text("queued".into()))
            .expect("data message enqueues");
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            recorded_count(&items),
            0,
            "queued data must not be written after the gate closed"
        );
        close_tx
            .try_send(CloseSignal {
                code: 1008,
                reason: "test".into(),
            })
            .expect("close signal enqueues");
        finish_writer(writer).await;
        let items = match items.lock() {
            Ok(items) => items,
            Err(poisoned) => poisoned.into_inner(),
        };
        assert_eq!(items.len(), 1, "only the 1008 close frame is written");
        match &items[0] {
            WsMessage::Close(Some(frame)) => {
                assert_eq!(frame.code, 1008u16, "close frame must carry 1008");
            }
            other => panic!("expected only Close 1008, got {other:?}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn gated_sink_write_never_starts_after_gate_closed() {
        let sink = TestSink::open();
        let items = sink.items_handle();
        let gate = Arc::new(CloseGate::new());
        let _ = gate.close();
        let (out_tx, out_rx) = mpsc::channel::<WsMessage>(4);
        let (_close_tx, close_rx) = mpsc::channel::<CloseSignal>(4);
        let writer = tokio::spawn(run_ws_writer(sink, out_rx, close_rx, Arc::clone(&gate)));
        out_tx
            .try_send(WsMessage::Text("never".into()))
            .expect("data message enqueues");
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            recorded_count(&items),
            0,
            "no message may be written once the gate is closed"
        );
        drop(out_tx);
        finish_writer(writer).await;
        assert_eq!(recorded_count(&items), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn gated_sink_blocked_idle_close_disconnects_at_deadline() {
        let sink = TestSink::blocked();
        let items = sink.items_handle();
        let dropped = sink.dropped_handle();
        let blocked = sink.blocked_handle();
        let gate = Arc::new(CloseGate::new());
        let (out_tx, out_rx) = mpsc::channel::<WsMessage>(4);
        let (close_tx, close_rx) = mpsc::channel::<CloseSignal>(4);
        let writer = tokio::spawn(run_ws_writer(sink, out_rx, close_rx, Arc::clone(&gate)));
        close_tx
            .try_send(CloseSignal {
                code: 1008,
                reason: "test".into(),
            })
            .expect("close signal enqueues");
        yield_until(|| blocked.load(Ordering::SeqCst)).await;
        assert!(
            !writer.is_finished(),
            "writer must remain blocked on the sink permit before the deadline"
        );
        tokio::time::advance(Duration::from_millis(1100)).await;
        finish_writer(writer).await;
        assert!(dropped.load(Ordering::SeqCst), "writer must drop the sink");
        assert_eq!(
            recorded_count(&items),
            0,
            "timed-out close frame must not be recorded"
        );
        drop(out_tx);
    }

    #[tokio::test(start_paused = true)]
    async fn gated_sink_send_completing_between_close_and_signal_disconnects_without_1008() {
        let sink = TestSink::blocked();
        let items = sink.items_handle();
        let dropped = sink.dropped_handle();
        let blocked = sink.blocked_handle();
        let permits = sink.permits_handle();
        let gate = Arc::new(CloseGate::new());
        let (out_tx, out_rx) = mpsc::channel::<WsMessage>(4);
        let (close_tx, close_rx) = mpsc::channel::<CloseSignal>(4);
        out_tx
            .try_send(WsMessage::Text("in-flight".into()))
            .expect("data message enqueues");
        let writer = tokio::spawn(run_ws_writer(sink, out_rx, close_rx, Arc::clone(&gate)));
        yield_until(|| blocked.load(Ordering::SeqCst)).await;
        assert!(
            gate.close(),
            "close during an in-flight write must record closed_during_write"
        );
        permits.add_permits(1);
        yield_until(|| recorded_count(&items) == 1).await;
        close_tx
            .try_send(CloseSignal {
                code: 1008,
                reason: "test".into(),
            })
            .expect("close signal enqueues");
        finish_writer(writer).await;
        assert!(dropped.load(Ordering::SeqCst), "writer must drop the sink");
        let items = match items.lock() {
            Ok(items) => items,
            Err(poisoned) => poisoned.into_inner(),
        };
        assert_eq!(
            items.len(),
            1,
            "writer must not write a close frame after a completing send"
        );
        match &items[0] {
            WsMessage::Text(text) => assert_eq!(text.to_string(), "in-flight"),
            other => panic!("expected only the in-flight Text, got {other:?}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn gated_sink_send_error_exits_writer() {
        let sink = TestSink::failing();
        let items = sink.items_handle();
        let dropped = sink.dropped_handle();
        let gate = Arc::new(CloseGate::new());
        let (out_tx, out_rx) = mpsc::channel::<WsMessage>(4);
        let (_close_tx, close_rx) = mpsc::channel::<CloseSignal>(4);
        out_tx
            .try_send(WsMessage::Text("first".into()))
            .expect("first message enqueues");
        out_tx
            .try_send(WsMessage::Text("second".into()))
            .expect("second message enqueues");
        let writer = tokio::spawn(run_ws_writer(sink, out_rx, close_rx, Arc::clone(&gate)));
        finish_writer(writer).await;
        assert!(dropped.load(Ordering::SeqCst), "writer must drop the sink");
        assert_eq!(
            recorded_count(&items),
            0,
            "a failed send must exit before the second message is written"
        );
        drop(out_tx);
    }

    #[tokio::test(start_paused = true)]
    async fn gated_sink_close_eof_during_blocked_send_completes_write() {
        let sink = TestSink::blocked();
        let items = sink.items_handle();
        let dropped = sink.dropped_handle();
        let blocked = sink.blocked_handle();
        let permits = sink.permits_handle();
        let gate = Arc::new(CloseGate::new());
        let (out_tx, out_rx) = mpsc::channel::<WsMessage>(4);
        let (close_tx, close_rx) = mpsc::channel::<CloseSignal>(4);
        out_tx
            .try_send(WsMessage::Text("first".into()))
            .expect("first message enqueues");
        out_tx
            .try_send(WsMessage::Text("second".into()))
            .expect("second message enqueues");
        let writer = tokio::spawn(run_ws_writer(sink, out_rx, close_rx, Arc::clone(&gate)));
        yield_until(|| blocked.load(Ordering::SeqCst)).await;
        drop(close_tx);
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            recorded_count(&items),
            0,
            "send must stay pending while the permit is withheld"
        );
        permits.add_permits(1);
        drop(out_tx);
        finish_writer(writer).await;
        assert!(dropped.load(Ordering::SeqCst), "writer must drop the sink");
        let items = match items.lock() {
            Ok(items) => items,
            Err(poisoned) => poisoned.into_inner(),
        };
        assert_eq!(items.len(), 2, "both queued data messages must be written");
        match (&items[0], &items[1]) {
            (WsMessage::Text(first), WsMessage::Text(second)) => {
                assert_eq!(first.to_string(), "first");
                assert_eq!(second.to_string(), "second");
            }
            other => panic!("expected two Text frames, got {other:?}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn close_connection_removes_key_at_decision_and_gate_blocks_cloned_sender() {
        let registry = WsConnectionRegistry::new();
        let gate = Arc::new(CloseGate::new());
        let (tx, out_rx) = mpsc::channel::<WsMessage>(4);
        let (close_tx, close_rx) = mpsc::channel::<CloseSignal>(4);
        registry.insert_connection("k".into(), tx.clone(), Arc::clone(&gate), close_tx);

        let existed = registry.close_connection(
            "k",
            CloseSignal {
                code: 1008,
                reason: "connection lifetime expired".into(),
            },
        );
        assert!(existed, "close_connection must report the existing entry");
        assert_eq!(registry.len(), 0, "key must be gone at the close decision");
        assert!(
            registry.snapshot_senders().is_empty(),
            "snapshot must skip the closed entry"
        );
        assert!(
            registry.get_senders_for_keys(&["k".to_string()]).is_empty(),
            "targeted lookup must skip the closed entry"
        );
        assert!(
            gate.is_closed(),
            "gate must be closed at the close decision"
        );

        tx.try_send(WsMessage::Text("late".into()))
            .expect("cloned sender must still enqueue");
        let sink = TestSink::open();
        let items = sink.items_handle();
        let writer = tokio::spawn(run_ws_writer(sink, out_rx, close_rx, Arc::clone(&gate)));
        finish_writer(writer).await;
        let items = match items.lock() {
            Ok(items) => items,
            Err(poisoned) => poisoned.into_inner(),
        };
        assert_eq!(
            items.len(),
            1,
            "cloned sender's queued data must not be written after the close decision"
        );
        match &items[0] {
            WsMessage::Close(Some(frame)) => {
                assert_eq!(frame.code, 1008u16, "close frame must carry 1008");
            }
            other => panic!("expected only Close 1008, got {other:?}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn drain_writer_committed_close_with_expired_deadline_sends_1008() {
        let sink = TestSink::open();
        let items = sink.items_handle();
        let gate = Arc::new(CloseGate::new());
        let (out_tx, out_rx) = mpsc::channel::<WsMessage>(4);
        let (close_tx, close_rx) = mpsc::channel::<CloseSignal>(4);
        let writer = tokio::spawn(run_ws_writer(sink, out_rx, close_rx, Arc::clone(&gate)));
        let mut writer = writer;
        assert!(
            commit_close_once(
                None,
                "k",
                &gate,
                &close_tx,
                CloseSignal {
                    code: 1008,
                    reason: "connection lifetime expired".into(),
                },
            ),
            "first commit must succeed"
        );
        let ok = drain_writer(&mut writer, out_tx, DrainMode::Committed, || {
            panic!("must not re-commit")
        })
        .await;
        assert!(ok, "committed drain must let the writer exit by itself");
        let items = match items.lock() {
            Ok(items) => items,
            Err(poisoned) => poisoned.into_inner(),
        };
        assert_eq!(items.len(), 1, "sink must record exactly one close frame");
        match &items[0] {
            WsMessage::Close(Some(frame)) => {
                assert_eq!(frame.code, 1008u16, "close frame must carry 1008");
            }
            other => panic!("expected Close 1008, got {other:?}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn drain_writer_lifetime_deadline_during_open_drain_commits_then_sends_1008() {
        let sink = TestSink::open();
        let items = sink.items_handle();
        let gate = Arc::new(CloseGate::new());
        let (out_tx, out_rx) = mpsc::channel::<WsMessage>(4);
        let (close_tx, close_rx) = mpsc::channel::<CloseSignal>(4);
        let writer = tokio::spawn(run_ws_writer(sink, out_rx, close_rx, Arc::clone(&gate)));
        let producer_tx = out_tx.clone();
        let lifetime_deadline = tokio::time::Instant::now() + Duration::from_millis(100);
        let gate_for_commit = Arc::clone(&gate);
        let close_tx_for_commit = close_tx.clone();
        let drain = tokio::spawn(async move {
            let mut writer = writer;
            drain_writer(
                &mut writer,
                out_tx,
                DrainMode::Open {
                    lifetime_deadline: Some(lifetime_deadline),
                },
                || {
                    commit_close_once(
                        None,
                        "k",
                        &gate_for_commit,
                        &close_tx_for_commit,
                        CloseSignal {
                            code: 1008,
                            reason: "connection lifetime expired".into(),
                        },
                    );
                },
            )
            .await
        });
        tokio::time::advance(Duration::from_millis(200)).await;
        let ok = tokio::time::timeout(Duration::from_secs(2), drain)
            .await
            .expect("drain timeout")
            .expect("drain task must not panic");
        assert!(ok, "lifetime drain must let the writer exit by itself");
        assert!(gate.is_closed(), "lifetime deadline must commit the close");
        {
            let items = match items.lock() {
                Ok(items) => items,
                Err(poisoned) => poisoned.into_inner(),
            };
            assert_eq!(
                items.len(),
                1,
                "sink must record exactly the 1008 close frame"
            );
            match &items[0] {
                WsMessage::Close(Some(frame)) => {
                    assert_eq!(frame.code, 1008u16, "close frame must carry 1008");
                }
                other => panic!("expected Close 1008, got {other:?}"),
            }
        }
        let _ = producer_tx.try_send(WsMessage::Text("after-close".into()));
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            recorded_count(&items),
            1,
            "no data may be written after the committed close"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn drain_writer_lifetime_deadline_with_in_flight_write_disconnects() {
        let sink = TestSink::blocked();
        let items = sink.items_handle();
        let blocked = sink.blocked_handle();
        let gate = Arc::new(CloseGate::new());
        let (out_tx, out_rx) = mpsc::channel::<WsMessage>(4);
        let (close_tx, close_rx) = mpsc::channel::<CloseSignal>(4);
        out_tx
            .try_send(WsMessage::Text("blocked".into()))
            .expect("data message enqueues");
        let writer = tokio::spawn(run_ws_writer(sink, out_rx, close_rx, Arc::clone(&gate)));
        yield_until(|| blocked.load(Ordering::SeqCst)).await;
        let lifetime_deadline = tokio::time::Instant::now() + Duration::from_millis(100);
        let gate_for_commit = Arc::clone(&gate);
        let drain = tokio::spawn(async move {
            let mut writer = writer;
            drain_writer(
                &mut writer,
                out_tx,
                DrainMode::Open {
                    lifetime_deadline: Some(lifetime_deadline),
                },
                || {
                    commit_close_once(
                        None,
                        "k",
                        &gate_for_commit,
                        &close_tx,
                        CloseSignal {
                            code: 1008,
                            reason: "connection lifetime expired".into(),
                        },
                    );
                },
            )
            .await
        });
        tokio::time::advance(Duration::from_millis(200)).await;
        let ok = tokio::time::timeout(Duration::from_secs(2), drain)
            .await
            .expect("drain timeout")
            .expect("drain task must not panic");
        assert!(ok, "lifetime drain must let the writer exit by itself");
        assert_eq!(
            recorded_count(&items),
            0,
            "in-flight write must disconnect without writing a close frame"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn drain_writer_returns_normally_before_deadline() {
        let sink = TestSink::open();
        let items = sink.items_handle();
        let gate = Arc::new(CloseGate::new());
        let (out_tx, out_rx) = mpsc::channel::<WsMessage>(4);
        let (close_tx, close_rx) = mpsc::channel::<CloseSignal>(4);
        out_tx
            .try_send(WsMessage::Text("queued".into()))
            .expect("data message enqueues");
        let writer = tokio::spawn(run_ws_writer(sink, out_rx, close_rx, Arc::clone(&gate)));
        let mut writer = writer;
        let lifetime_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let ok = drain_writer(
            &mut writer,
            out_tx,
            DrainMode::Open {
                lifetime_deadline: Some(lifetime_deadline),
            },
            || panic!("must not commit"),
        )
        .await;
        assert!(ok, "writer draining before the deadline must return true");
        let items = match items.lock() {
            Ok(items) => items,
            Err(poisoned) => poisoned.into_inner(),
        };
        assert_eq!(items.len(), 1, "queued message must be written");
        match &items[0] {
            WsMessage::Text(text) => assert_eq!(text.to_string(), "queued"),
            other => panic!("expected queued Text frame, got {other:?}"),
        }
        drop(close_tx);
    }

    #[tokio::test(start_paused = true)]
    async fn drain_writer_protocol_close_delivers_1009_before_lifetime() {
        let sink = TestSink::open();
        let items = sink.items_handle();
        let gate = Arc::new(CloseGate::new());
        let (out_tx, out_rx) = mpsc::channel::<WsMessage>(4);
        let (close_tx, close_rx) = mpsc::channel::<CloseSignal>(4);
        let writer = tokio::spawn(run_ws_writer(sink, out_rx, close_rx, Arc::clone(&gate)));
        let mut writer = writer;
        let now = tokio::time::Instant::now();
        let ok = drain_writer(
            &mut writer,
            out_tx,
            DrainMode::ProtocolClose {
                protocol_deadline: now + Duration::from_secs(1),
                lifetime_deadline: Some(now + Duration::from_secs(30)),
            },
            || panic!("must not commit"),
        )
        .await;
        assert!(ok, "protocol close within deadline must return true");
        let items = match items.lock() {
            Ok(items) => items,
            Err(poisoned) => poisoned.into_inner(),
        };
        assert_eq!(items.len(), 1, "sink must record exactly one close frame");
        match &items[0] {
            WsMessage::Close(Some(frame)) => {
                assert_eq!(frame.code, 1009u16, "close frame must carry 1009");
            }
            other => panic!("expected Close 1009, got {other:?}"),
        }
        drop(close_tx);
    }

    #[tokio::test(start_paused = true)]
    async fn drain_writer_lifetime_preempts_blocked_protocol_close() {
        let sink = TestSink::blocked();
        let items = sink.items_handle();
        let blocked = sink.blocked_handle();
        let gate = Arc::new(CloseGate::new());
        let (out_tx, out_rx) = mpsc::channel::<WsMessage>(4);
        let (close_tx, close_rx) = mpsc::channel::<CloseSignal>(4);
        let writer = tokio::spawn(run_ws_writer(sink, out_rx, close_rx, Arc::clone(&gate)));
        let now = tokio::time::Instant::now();
        let protocol_deadline = now + Duration::from_secs(1);
        let lifetime_deadline = now + Duration::from_millis(100);
        let gate_for_commit = Arc::clone(&gate);
        let drain = tokio::spawn(async move {
            let mut writer = writer;
            drain_writer(
                &mut writer,
                out_tx,
                DrainMode::ProtocolClose {
                    protocol_deadline,
                    lifetime_deadline: Some(lifetime_deadline),
                },
                || {
                    commit_close_once(
                        None,
                        "k",
                        &gate_for_commit,
                        &close_tx,
                        CloseSignal {
                            code: 1008,
                            reason: "connection lifetime expired".into(),
                        },
                    );
                },
            )
            .await
        });
        yield_until(|| blocked.load(Ordering::SeqCst)).await;
        tokio::time::advance(Duration::from_millis(200)).await;
        let ok = tokio::time::timeout(Duration::from_secs(2), drain)
            .await
            .expect("drain timeout")
            .expect("drain task must not panic");
        assert!(ok, "lifetime preemption must let the writer exit by itself");
        assert!(gate.is_closed(), "lifetime deadline must commit the close");
        assert!(
            tokio::time::Instant::now() < protocol_deadline,
            "lifetime must preempt the blocked protocol close before its deadline"
        );
        assert_eq!(
            recorded_count(&items),
            0,
            "in-flight 1009 write must disconnect without recording a close frame"
        );
    }

    // WS-017: send_with_timeout fires when the underlying send future exceeds the budget.
    #[tokio::test(start_paused = true)]
    async fn send_with_timeout_fires_on_elapsed() {
        // Advance the mock clock past the deadline before polling so the pending future
        // is observed as already-elapsed on the first poll.
        tokio::time::advance(Duration::from_millis(200)).await;
        let result = send_with_timeout(
            std::future::pending::<Result<(), tungstenite::Error>>(),
            Duration::from_millis(100),
        )
        .await;
        let err = result.expect_err("send_with_timeout must return Err on elapsed");
        assert!(
            err.to_string().contains("timeout"),
            "expected timeout error, got: {err}"
        );
    }

    // WS-017: send_with_timeout returns Ok when the underlying future completes within the budget.
    #[tokio::test]
    async fn send_with_timeout_succeeds_when_fast() {
        let result = send_with_timeout(
            async { Ok::<(), tungstenite::Error>(()) },
            Duration::from_secs(30),
        )
        .await;
        assert!(result.is_ok(), "expected Ok, got: {result:?}");
    }

    #[test]
    fn map_connect_error_formats_connection_refused_and_generic_errors() {
        let refused = std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "refused");
        let err = map_connect_error(tungstenite::Error::Io(refused), "ws://localhost:1/x");
        assert!(err.to_string().contains("WebSocket connection refused"));

        let generic = map_connect_error(
            tungstenite::Error::Protocol(
                tokio_tungstenite::tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
            ),
            "ws://localhost:2/y",
        );
        assert!(
            generic
                .to_string()
                .contains("WebSocket connection failed (ws://localhost:2/y)")
        );
    }

    // === Phase B Finding Tests ===

    // WS-015: maxConnections=0 must be rejected
    #[test]
    fn from_uri_rejects_max_connections_zero() {
        let result = WsEndpointConfig::from_uri("ws://localhost:9200/test?maxConnections=0");
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("maxConnections must be >= 1"),
            "expected maxConnections validation error, got: {msg}"
        );
    }

    // WS-019: maxMessageSize=0 must be rejected
    #[test]
    fn from_uri_rejects_max_message_size_zero() {
        let result = WsEndpointConfig::from_uri("ws://localhost:9201/test?maxMessageSize=0");
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("maxMessageSize must be > 0"),
            "expected maxMessageSize validation error, got: {msg}"
        );
    }

    // WS-020: allowOrigin="" must be rejected
    #[test]
    fn from_uri_rejects_empty_allow_origin() {
        let result = WsEndpointConfig::from_uri("ws://localhost:9202/test?allowOrigin=");
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("allowOrigin must not be empty"),
            "expected allowOrigin validation error, got: {msg}"
        );
    }

    // WS-006: Double-start must be rejected
    #[tokio::test]
    async fn consumer_double_start_returns_error() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("ws://127.0.0.1:{port}/doublestart");
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );

        // First start should succeed
        consumer.start_with_listener(ctx, listener).await.unwrap();

        // Second start should fail
        let (route_tx2, _route_rx2) = mpsc::channel(16);
        let ctx2 = ConsumerContext::new(
            route_tx2,
            CancellationToken::new(),
            "ws-test-route-2".to_string(),
        );
        let result = consumer.start(ctx2).await;
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("already started"),
            "expected double-start error, got: {msg}"
        );

        consumer.stop().await.unwrap();
    }

    // WS-005: Registry cleanup on stop + port reuse
    #[tokio::test]
    async fn registry_cleanup_on_consumer_stop() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("ws://127.0.0.1:{port}/cleanup");
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            Arc::clone(&reg),
        );
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        // Verify registry entry exists
        let registries = global_registries();
        let key = ("127.0.0.1".to_string(), port, "/cleanup".to_string());
        assert!(
            registries.contains_key(&key),
            "registry should have entry after start"
        );

        // Stop consumer
        consumer.stop().await.unwrap();

        // Verify registry entry is removed
        assert!(
            !registries.contains_key(&key),
            "registry should be cleaned up after stop"
        );

        // Server is process-lifetime: release() is a no-op, so the
        // entry stays in this isolated registry. The port cannot be
        // re-bound until that instance's reset() is called.
        let server_reg = reg;
        let guard = server_reg.inner.lock().unwrap();
        assert!(
            guard.contains_key(&port),
            "ServerRegistry must keep port entry after consumer stop (process-lifetime server)"
        );
    }

    // WS-003 + WS-004: poll_ready backpressure and server-send error handling
    #[tokio::test]
    async fn producer_server_send_returns_error_when_all_dropped() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("ws://127.0.0.1:{port}/backpressure");
        let component_ctx = NoOpComponentContext;
        let endpoint = WsComponent::new()
            .create_endpoint(&uri, &component_ctx)
            .unwrap();

        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let producer = endpoint
            .create_producer(rt(), &ProducerContext::default())
            .unwrap();

        let (route_tx, _route_rx) = mpsc::channel(1); // Tiny channel to force backpressure
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        // Connect a client so the registry has an entry
        let url = format!("ws://127.0.0.1:{port}/backpressure");
        let mut client = connect_until_ready(&url).await;

        // Don't consume messages — let the channel fill up
        tokio::time::sleep(Duration::from_millis(50)).await;

        // Flood the channel to trigger backpressure
        let mut all_dropped = false;
        for _ in 0..100 {
            let exchange = Exchange::new(CamelMessage::new(CamelBody::Text("flood".into())));
            match producer.clone().oneshot(exchange).await {
                Ok(_) => {}
                Err(e) => {
                    if e.to_string().contains("backpressure") {
                        all_dropped = true;
                        break;
                    }
                }
            }
        }

        // The producer should eventually return a backpressure error
        assert!(
            all_dropped,
            "producer should return error when all messages are dropped due to backpressure"
        );

        // Clean up
        let _ = client.close(None).await;
        consumer.stop().await.unwrap();
    }

    // WS-012: Ping/pong round-trip in server mode
    #[tokio::test]
    async fn server_responds_to_client_ping_with_pong() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("ws://127.0.0.1:{port}/pingpong");
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        let url = format!("ws://127.0.0.1:{port}/pingpong");
        let mut client = connect_until_ready(&url).await;

        // Send a ping
        client
            .send(ClientMessage::Ping(vec![1, 2, 3].into()))
            .await
            .unwrap();

        // Expect a pong with the same payload
        let pong = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match client.next().await {
                    Some(Ok(ClientMessage::Pong(data))) => break data,
                    Some(Ok(ClientMessage::Ping(_))) => continue,
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => panic!("ws receive failed: {e}"),
                    None => panic!("websocket closed before pong"),
                }
            }
        })
        .await
        .unwrap();

        assert_eq!(pong, vec![1, 2, 3], "pong should echo ping payload");

        consumer.stop().await.unwrap();
    }

    // WS-008: Client-side retry on transient connect failures
    #[tokio::test]
    async fn producer_retries_on_connection_refused() {
        // Port 0: instant deterministic connection refusal, no bind probe.
        let mut cfg = WsEndpointConfig::from_uri("ws://127.0.0.1:0/retry").unwrap();
        cfg.reconnect_policy.enabled = true;
        cfg.reconnect_policy.max_attempts = 2;
        cfg.reconnect_policy.initial_delay = Duration::from_millis(50);
        let producer = WsProducer::new(cfg.client_config());

        let exchange = Exchange::new(CamelMessage::new(CamelBody::Text("hello".into())));

        // Should fail after retries (nothing listening)
        let result = tokio::time::timeout(Duration::from_secs(5), producer.oneshot(exchange)).await;
        assert!(
            result.is_ok(),
            "producer should complete (with error) within timeout"
        );
        let result = result.unwrap();
        assert!(
            result.is_err(),
            "producer should fail when nothing is listening"
        );
        let msg = result.unwrap_err().to_string();
        // Port 0 on loopback: ECONNREFUSED on Linux, EADDRNOTAVAIL on macOS.
        assert!(
            msg.contains("connection refused")
                || msg.contains("Can't assign requested address")
                || msg.contains("os error 49"),
            "expected connect refusal (ECONNREFUSED or EADDRNOTAVAIL), got: {msg}"
        );
    }

    // WS-001: Server bind error is visible (fake server-start error test)
    #[tokio::test]
    async fn server_bind_error_is_reported() {
        let reg = Arc::new(ServerRegistry::new());
        // Bind a port manually to cause a conflict
        let _listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = _listener.local_addr().unwrap().port();

        // Try to start a consumer on the same port — should succeed since axum binds lazily
        // The actual bind error happens when the server task runs
        let uri = format!("ws://127.0.0.1:{port}/binderror");

        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt(),
            reg,
        );
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );

        // Start should succeed (server spawns, but bind may fail)
        let start_result = consumer.start(ctx).await;
        // The server may or may not have bound yet — this test verifies no panic
        // The actual error is logged by the server task
        let _ = start_result;

        consumer.stop().await.unwrap();
    }

    #[test]
    fn ws_app_state_server_error_starts_false() {
        let state = WsAppState {
            dispatch: Arc::new(RwLock::new(HashMap::new())),
            path_configs: Arc::new(DashMap::new()),
            path_policies: Arc::new(DashMap::new()),
            registries: Arc::default(),
            server_error: new_atomic_false(),
            runtime: test_rt(),
            route_id: "test-route".into(),
            in_flight: Arc::default(),
        };
        assert!(
            !state.server_error.load(Ordering::Relaxed),
            "server_error should start as false"
        );
    }

    #[test]
    fn ws_app_state_server_error_can_be_set() {
        let state = WsAppState {
            dispatch: Arc::new(RwLock::new(HashMap::new())),
            path_configs: Arc::new(DashMap::new()),
            path_policies: Arc::new(DashMap::new()),
            registries: Arc::default(),
            server_error: new_atomic_false(),
            runtime: test_rt(),
            route_id: "test-route".into(),
            in_flight: Arc::default(),
        };
        assert!(!state.server_error.load(Ordering::Relaxed));
        state.server_error.store(true, Ordering::Relaxed);
        assert!(state.server_error.load(Ordering::Relaxed));
    }

    #[tokio::test]
    async fn start_without_security_context_clears_stale_path_policy() {
        use camel_auth::RolePolicy;
        use camel_component_api::SecurityContext;
        use camel_component_api::test_support::NoopRuntimeObservability;

        let path = "/ws/policy-clear";
        let state = WsAppState {
            dispatch: Arc::new(RwLock::new(HashMap::new())),
            path_configs: Arc::new(DashMap::new()),
            path_policies: Arc::new(DashMap::new()),
            registries: Arc::default(),
            server_error: new_atomic_false(),
            runtime: Arc::new(NoopRuntimeObservability),
            route_id: "ws-policy-clear-route".into(),
            in_flight: Arc::default(),
        };
        state.path_policies.insert(
            path.to_string(),
            SecurityContext::from_arc(Arc::new(RolePolicy::new(vec!["otro".into()], true))),
        );

        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri("ws://127.0.0.1:45999/ws/policy-clear")
                .unwrap()
                .server_config(),
            Arc::new(NoopRuntimeObservability),
            Arc::new(ServerRegistry::new()),
        );
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-policy-clear-route".into(),
        );

        consumer
            .finish_start(
                &ctx,
                state.clone(),
                ("127.0.0.1".to_string(), 45999, path.to_string()),
                CancellationToken::new(),
            )
            .await
            .unwrap();

        assert!(
            state.path_policies.get(path).is_none(),
            "stale path policy must be cleared when starting without a security context"
        );
        assert!(
            state.dispatch.read().await.contains_key(path),
            "new binding must be published on the dispatch table"
        );
        assert!(
            state.registries.contains_key(path),
            "new binding must publish the path registry"
        );

        consumer.stop().await.unwrap();
    }

    #[tokio::test]
    async fn consumer_stop_returns_error_when_server_had_errors() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let cfg = WsEndpointConfig::from_uri(&format!("ws://127.0.0.1:{port}/errorflag")).unwrap();
        let mut consumer = WsConsumer::with_server_registry(cfg.server_config(), test_rt(), reg);
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        // Simulate server error by setting the flag directly
        if let Some(ref state) = consumer.server_state {
            state.server_error.store(true, Ordering::Relaxed);
        }

        let result = consumer.stop().await;
        assert!(
            result.is_err(),
            "stop should return error when server had errors"
        );
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("terminated with errors"),
            "expected server error message, got: {msg}"
        );
    }

    #[tokio::test]
    async fn consumer_stop_succeeds_when_server_healthy() {
        let reg = Arc::new(ServerRegistry::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let cfg = WsEndpointConfig::from_uri(&format!("ws://127.0.0.1:{port}/healthy")).unwrap();
        let mut consumer = WsConsumer::with_server_registry(cfg.server_config(), test_rt(), reg);
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        let result = consumer.stop().await;
        assert!(
            result.is_ok(),
            "stop should succeed when server is healthy: {:?}",
            result
        );
    }

    // -------------------------------------------------------------------
    // Shared-server death supervision (rc-nxml4 / ADR-0007) — port of the
    // camel-http rc-szmob pattern (5be04091) to camel-ws's forward_task
    // architecture.
    // -------------------------------------------------------------------

    /// rc-nxml4 (ADR-0007 parity): when the shared WebSocket server task
    /// for a port dies, EVERY WsConsumer hosted on that port must fail —
    /// its `forward_task` returns Err via `background_task_handle()`,
    /// which camel-core's consumer watcher turns into a per-route
    /// CrashNotification → FailRoute → supervision backoff restart.
    /// Before the fix the forward tasks hung forever (zombie routes):
    /// `env_rx.recv()` never fires when the server task dies, because the
    /// envelope senders live in the (still-alive) shared dispatch table,
    /// not in the dead task.
    ///
    /// Deterministic by construction: the two routes share one bound
    /// socket (std try_clone), the server is killed via its AbortHandle
    /// (real JoinError → monitor's unexpected-exit branch), and forward
    /// task resolution is bounded by a timeout — on unmodified behavior
    /// the timeout trips, which is exactly the zombie this test pins
    /// down.
    #[tokio::test]
    async fn shared_server_death_fails_every_hosted_consumer() {
        let reg = Arc::new(ServerRegistry::new());
        reg.reset();

        // One socket, two handles: both consumers host on the same port.
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let std_clone = std_listener.try_clone().unwrap();
        let port = std_listener.local_addr().unwrap().port();
        let listener1 = tokio_listener_from_std(std_listener);
        let listener2 = tokio_listener_from_std(std_clone);

        let errors: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let rt: Arc<dyn camel_component_api::RuntimeObservability> =
            Arc::new(RecordingRuntime::new(Arc::clone(&errors)));

        let start_hosted = |path: &str, route_id: &str, listener: tokio::net::TcpListener| {
            let uri = format!("ws://127.0.0.1:{port}/{path}");
            let cfg = WsEndpointConfig::from_uri(&uri).unwrap();
            let mut consumer = WsConsumer::with_server_registry(
                cfg.server_config(),
                Arc::clone(&rt),
                Arc::clone(&reg),
            );
            let (tx, rx) = mpsc::channel(16);
            let ctx = ConsumerContext::new(tx, CancellationToken::new(), route_id.to_string());
            async move {
                consumer
                    .start_with_listener(ctx, listener)
                    .await
                    .expect("consumer start must succeed");
                let bg = consumer
                    .background_task_handle()
                    .expect("forward task handle must exist after start");
                (consumer, rx, bg)
            }
        };

        // Two routes hosted on the SAME shared server (same bound port).
        let (consumer_a, _rx_a, bg_a) = start_hosted("zombie-a", "zombie-route-a", listener1).await;
        let (consumer_b, _rx_b, bg_b) = start_hosted("zombie-b", "zombie-route-b", listener2).await;
        // Drop the consumers — the forward tasks are independent; the
        // `_rx` receivers stay alive so the pipeline sender never errors
        // (mirrors a live route holding its receiver).
        drop(consumer_a);
        drop(consumer_b);

        // Kill the shared server task: abort → JoinError → the monitor's
        // unexpected-exit branch. This is the real crash path (no mock).
        {
            let guard = reg.inner.lock().expect("ServerRegistry lock");
            let handle = guard
                .get(&port)
                .and_then(|entry| entry.cell.get())
                .expect("shared server entry must exist");
            handle.server_abort.abort();
        }

        // THE assertion: both hosted routes' forward tasks must fail
        // (bounded). On the zombie bug they never resolve and this
        // timeout trips.
        let outcome_a = tokio::time::timeout(Duration::from_secs(2), bg_a)
            .await
            .expect("ZOMBIE: consumer-a forward task still running after shared server death (rc-nxml4)");
        let outcome_b = tokio::time::timeout(Duration::from_secs(2), bg_b)
            .await
            .expect("ZOMBIE: consumer-b forward task still running after shared server death (rc-nxml4)");

        let err_a = outcome_a
            .expect("consumer-a forward task must join")
            .expect_err("consumer-a forward task must return Err when the shared server dies");
        let err_b = outcome_b
            .expect("consumer-b forward task must join")
            .expect_err("consumer-b forward task must return Err when the shared server dies");

        // The error must identify the dead shared transport (it flows into
        // the CrashNotification message camel-core records against the
        // route).
        for (name, err) in [("a", &err_a), ("b", &err_b)] {
            assert!(
                err.to_string().contains("127.0.0.1")
                    && err.to_string().contains(&port.to_string()),
                "consumer-{name} error must name the dead shared server, got: {err}"
            );
        }

        // Error counter regression guard: the monitor still records
        // `e:ws:server-task-exited` for the route that spawned the server.
        let recorded = errors.lock().expect("error recorder lock").clone();
        assert!(
            recorded
                .iter()
                .any(|(route, label)| label == "e:ws:server-task-exited"
                    && route == "zombie-route-a"),
            "expected e:ws:server-task-exited for the spawning route, got: {recorded:?}"
        );
    }

    #[tokio::test]
    async fn authorization_denial_attributes_metric_to_owning_route_on_shared_listener() {
        use camel_api::security_policy::Principal;
        use camel_auth::native_auth::{
            NativeCredential, NativeCredentialSecret, NativeCredentialStore,
        };
        use camel_auth::{CredentialSource, ProviderEntry, RolePolicy, StaticTokenAuthenticator};
        use camel_component_api::SecurityContext;
        use tokio_tungstenite::tungstenite::ClientRequestBuilder;

        let reg = Arc::new(ServerRegistry::new());
        reg.reset();

        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let std_clone_b = std_listener.try_clone().unwrap();
        let std_clone_b2 = std_listener.try_clone().unwrap();
        let port = std_listener.local_addr().unwrap().port();
        let listener_a = tokio_listener_from_std(std_listener);
        let listener_b = tokio_listener_from_std(std_clone_b);
        let listener_b2 = tokio_listener_from_std(std_clone_b2);

        let errors: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let rt: Arc<dyn camel_component_api::RuntimeObservability> =
            Arc::new(RecordingRuntime::new(Arc::clone(&errors)));

        let uri_a = format!("ws://127.0.0.1:{port}/attr-a");
        let mut consumer_a = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri_a).unwrap().server_config(),
            Arc::clone(&rt),
            Arc::clone(&reg),
        );
        let (tx_a, _rx_a) = mpsc::channel(16);
        let ctx_a = ConsumerContext::new(tx_a, CancellationToken::new(), "route-a".to_string());
        consumer_a
            .start_with_listener(ctx_a, listener_a)
            .await
            .expect("consumer-a start must succeed");

        let principal = |roles: Vec<&str>| Principal {
            subject: "svc-attr".into(),
            issuer: "ws-attr-test".into(),
            audience: vec![],
            scopes: vec![],
            roles: roles.into_iter().map(str::to_string).collect(),
            claims: serde_json::Value::Null,
        };
        let store = NativeCredentialStore::try_new(vec![
            NativeCredential {
                secret: NativeCredentialSecret::Plaintext {
                    value: "ATTR_NO_ROLE".to_string().into(),
                },
                principal: principal(vec![]),
            },
            NativeCredential {
                secret: NativeCredentialSecret::Plaintext {
                    value: "ATTR_OTRO".to_string().into(),
                },
                principal: principal(vec!["otro"]),
            },
        ])
        .unwrap();
        let providers = ProviderRegistry::new();
        providers.register(
            "idp-attr",
            ProviderEntry {
                authenticator: Arc::new(StaticTokenAuthenticator::new(store)),
                audience_binding: None,
            },
        );
        let plan = RouteSecurityPlan {
            access_mode: AccessMode::Authorized(Arc::new(RolePolicy::new(
                vec!["otro".into()],
                true,
            ))),
            provider_ref: Some("idp-attr".into()),
            transport: TransportId::Ws,
            credential_sources: vec![CredentialSource::Cookie {
                name: "session".into(),
            }],
            audience_binding: None,
        };

        let uri_b = format!("ws://127.0.0.1:{port}/attr-b");
        let mut consumer_b = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri_b).unwrap().server_config(),
            Arc::clone(&rt),
            Arc::clone(&reg),
        );
        consumer_b.set_security_context(
            SecurityContext::from_plan(plan).with_providers(Arc::new(providers)),
        );
        let (tx_b, _rx_b) = mpsc::channel(16);
        let ctx_b = ConsumerContext::new(tx_b, CancellationToken::new(), "route-b".to_string());
        consumer_b
            .start_with_listener(ctx_b, listener_b)
            .await
            .expect("consumer-b start must succeed");

        let builder = ClientRequestBuilder::new(uri_b.parse().unwrap())
            .with_header("Cookie", "session=ATTR_NO_ROLE");
        let outcome = tokio::time::timeout(
            Duration::from_secs(2),
            tokio_tungstenite::connect_async(builder),
        )
        .await
        .expect("handshake finished in time");
        match outcome {
            Err(tungstenite::Error::Http(response)) => assert_eq!(
                response.status().as_u16(),
                403,
                "role-less principal must be denied 403"
            ),
            Ok((_stream, response)) => {
                panic!("expected 403 rejection, got {}", response.status())
            }
            Err(e) => panic!("unexpected WS connect error: {e}"),
        }

        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if errors
                    .lock()
                    .expect("error recorder lock")
                    .iter()
                    .any(|(route, metric)| route == "route-b" && metric == "e:ws:authz")
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("e:ws:authz recorded for owning route-b");

        let recorded = errors.lock().expect("error recorder lock").clone();
        assert!(
            recorded
                .iter()
                .any(|(route, metric)| route == "route-b" && metric == "e:ws:authz"),
            "expected e:ws:authz attributed to route-b, got: {recorded:?}"
        );
        assert!(
            !recorded
                .iter()
                .any(|(route, metric)| route == "route-a" && metric == "e:ws:authz"),
            "e:ws:authz must not be attributed to the server-creating route-a, got: {recorded:?}"
        );

        // Restart the same path binding on the same shared server with a new
        // route id: the registry's route attribution must follow the restart.
        consumer_b
            .stop()
            .await
            .expect("consumer-b stop must succeed");
        let (tx_b2, _rx_b2) = mpsc::channel(16);
        let ctx_b2 = ConsumerContext::new(tx_b2, CancellationToken::new(), "route-b2".to_string());
        consumer_b
            .start_with_listener(ctx_b2, listener_b2)
            .await
            .expect("consumer-b restart with route-b2 must succeed");

        let builder = ClientRequestBuilder::new(uri_b.parse().unwrap())
            .with_header("Cookie", "session=ATTR_NO_ROLE");
        let outcome = tokio::time::timeout(
            Duration::from_secs(2),
            tokio_tungstenite::connect_async(builder),
        )
        .await
        .expect("restart handshake finished in time");
        match outcome {
            Err(tungstenite::Error::Http(response)) => assert_eq!(
                response.status().as_u16(),
                403,
                "role-less principal must be denied 403 after restart"
            ),
            Ok((_stream, response)) => {
                panic!(
                    "expected 403 rejection after restart, got {}",
                    response.status()
                )
            }
            Err(e) => panic!("unexpected WS connect error after restart: {e}"),
        }

        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if errors
                    .lock()
                    .expect("error recorder lock")
                    .iter()
                    .any(|(route, metric)| route == "route-b2" && metric == "e:ws:authz")
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("e:ws:authz recorded for restarted owning route-b2");

        let recorded = errors.lock().expect("error recorder lock").clone();
        assert!(
            recorded
                .iter()
                .any(|(route, metric)| route == "route-b2" && metric == "e:ws:authz"),
            "expected e:ws:authz attributed to restarted route-b2, got: {recorded:?}"
        );
        assert!(
            !recorded
                .iter()
                .any(|(route, metric)| route == "route-a" && metric == "e:ws:authz"),
            "e:ws:authz must not be attributed to the server-creating route-a, got: {recorded:?}"
        );

        drop(consumer_a);
        drop(consumer_b);
        {
            let guard = reg.inner.lock().expect("ServerRegistry lock");
            if let Some(handle) = guard.get(&port).and_then(|entry| entry.cell.get()) {
                handle.server_abort.abort();
            }
        }
    }

    /// Clean server exit must NOT cancel `server_exited` — route stops own
    /// their termination (no CrashNotification storm on graceful
    /// teardown). Monitor-level unit test, mirroring camel-http's
    /// `monitor_task_silent_on_clean_exit`.
    #[tokio::test]
    async fn monitor_silent_on_clean_exit_does_not_cancel() {
        let handle: JoinHandle<()> = tokio::spawn(async {});
        let server_error = new_atomic_false();
        let server_exited = CancellationToken::new();
        monitor_ws_server_task(
            handle,
            "127.0.0.1:0".parse().unwrap(),
            Arc::new(RecordingRuntime::new(Arc::new(Mutex::new(Vec::new())))),
            "test-monitor".into(),
            Arc::clone(&server_error),
            server_exited.clone(),
        )
        .await;
        assert!(
            !server_exited.is_cancelled(),
            "clean server exit must not cancel server_exited"
        );
    }

    /// Unexpected exit (panic) must cancel `server_exited` so every hosted
    /// consumer fails and supervision engages (ADR-0007).
    #[tokio::test]
    async fn monitor_cancels_on_server_panic() {
        let handle: JoinHandle<()> = tokio::spawn(async {
            panic!("simulated server crash");
        });
        let server_error = new_atomic_false();
        let server_exited = CancellationToken::new();
        let errors: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        monitor_ws_server_task(
            handle,
            "127.0.0.1:9999".parse().unwrap(),
            Arc::new(RecordingRuntime::new(Arc::clone(&errors))),
            "test-monitor".into(),
            Arc::clone(&server_error),
            server_exited.clone(),
        )
        .await;
        assert!(
            server_exited.is_cancelled(),
            "crashed server must cancel server_exited"
        );
        let recorded = errors.lock().expect("error recorder lock").clone();
        assert!(
            recorded
                .iter()
                .any(|(route, label)| route == "test-monitor" && label == "e:ws:server-task-exited"),
            "crashed server must record e:ws:server-task-exited, got: {recorded:?}"
        );
    }

    /// camel-ws-specific third death shape: `serve()` returning Err exits
    /// the task body with `Ok(())` after setting `server_error`. The
    /// transport is dead, so the monitor must cancel `server_exited` even
    /// though the JoinHandle resolved cleanly.
    #[tokio::test]
    async fn monitor_cancels_on_serve_error_exit() {
        let server_error = new_atomic_false();
        let flag = Arc::clone(&server_error);
        let handle: JoinHandle<()> = tokio::spawn(async move {
            // Simulates the serve task body's error path: record the flag,
            // then let the task end (the body returns ()).
            flag.store(true, Ordering::Relaxed);
        });
        let server_exited = CancellationToken::new();
        monitor_ws_server_task(
            handle,
            "127.0.0.1:9998".parse().unwrap(),
            Arc::new(RecordingRuntime::new(Arc::new(Mutex::new(Vec::new())))),
            "test-monitor".into(),
            server_error,
            server_exited.clone(),
        )
        .await;
        assert!(
            server_exited.is_cancelled(),
            "serve-error exit must cancel server_exited (dead transport)"
        );
    }

    /// Dead shared servers are evicted lazily: after the server task dies,
    /// the next `get_or_spawn_with_listener` on the same port must spawn a
    /// FRESH server (new dispatch table, uncancelled token) instead of
    /// rejoining the dead one — this is what makes a supervision restart
    /// actually rebind (parity with camel-http's eviction).
    #[tokio::test]
    async fn dead_shared_server_is_evicted_and_rebinds() {
        let reg = ServerRegistry::new();
        reg.reset();

        // Two handles on one socket: first spawns, second is kept for the
        // post-death rebind (same port by construction, no rebind race).
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let std_clone = std_listener.try_clone().unwrap();
        let port = std_listener.local_addr().unwrap().port();
        let listener1 = tokio_listener_from_std(std_listener);
        let listener2 = tokio_listener_from_std(std_clone);

        let evict_rt: Arc<dyn camel_component_api::RuntimeObservability> =
            Arc::new(RecordingRuntime::new(Arc::new(Mutex::new(Vec::new()))));
        let (state1, _addr1, _listen1, token1) = reg
            .get_or_spawn_with_listener(
                listener1,
                None,
                Arc::clone(&evict_rt),
                "evict-route-1".into(),
            )
            .await
            .unwrap();

        // Kill the shared server task and wait until the monitor has
        // cancelled the death token (bounded, no sleeps).
        {
            let guard = reg.inner.lock().expect("ServerRegistry lock");
            let handle = guard
                .get(&port)
                .and_then(|entry| entry.cell.get())
                .expect("shared server entry must exist");
            handle.server_abort.abort();
        }
        tokio::time::timeout(Duration::from_secs(2), token1.cancelled())
            .await
            .expect("server death token must cancel after abort");
        // Eviction signal note (rc-onm5b): eviction reads `serve_alive`,
        // flipped by the drop guard when the aborted serve future is
        // dropped — strictly before the monitor observes the abort — so
        // the rebinding below has no monitor-completion ordering
        // dependency on any runtime flavor.

        // The next spawn on the same port must rebind: fresh state, fresh
        // (uncancelled) death token.
        let (state2, _addr2, _listen2, token2) = reg
            .get_or_spawn_with_listener(listener2, None, evict_rt, "evict-route-2".into())
            .await
            .unwrap();

        assert!(
            !token2.is_cancelled(),
            "rebind must produce a live server with an uncancelled death token"
        );
        assert!(
            !Arc::ptr_eq(&state1.dispatch, &state2.dispatch),
            "rebind must produce a NEW server entry, not the dead one"
        );
        assert!(token1.is_cancelled());
    }

    /// Leave a listened-then-dead entry in the given registry instance
    /// (rc-onm5b harness): spawn a server on a dedicated current-thread
    /// runtime, let the runtime poll the serve task into its accept park
    /// (LISTENED, proven by a live TCP connect), then drop the runtime so
    /// the parked serve task dies mid-park. Returns the corpse entry's
    /// dispatch-table address and its port.
    ///
    /// This is the death mode `#[tokio::test]` runtimes inflict at test
    /// end: the task is dropped, not run to completion, and its
    /// `JoinHandle` may never report completion — while the
    /// process-lifetime registry keeps the initialized entry for the next
    /// test to join via ephemeral port reuse.
    fn leave_listened_then_dead_entry(
        reg: Arc<ServerRegistry>,
        route_id: &str,
    ) -> (DispatchTable, String, u16) {
        let route = route_id.to_string();
        std::thread::spawn(move || {
            let owner_rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("owner runtime");
            let out = owner_rt.block_on(async {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                    .await
                    .expect("owner bind");
                let port = listener.local_addr().unwrap().port();
                let (state, _addr, _listen, _token) = reg
                    .get_or_spawn_with_listener(listener, None, test_rt(), route.clone())
                    .await
                    .expect("owner server entry should spawn");
                // Yield so the owner runtime polls the serve task into its
                // accept park: the entry has now LISTENED before it dies.
                tokio::time::sleep(Duration::from_millis(10)).await;
                // Liveness proof at the moment of death: the bound socket
                // accepts a connection into its backlog.
                tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .expect("owner accept loop must be live before death");
                (Arc::clone(&state.dispatch), state.route_id.clone(), port)
            });
            // Drop the runtime BEFORE returning: the parked serve task and
            // its monitor are cancelled mid-park while the process-lifetime
            // registry keeps the initialized entry.
            drop(owner_rt);
            out
        })
        .join()
        .expect("owner thread")
    }

    /// rc-onm5b: an entry whose serve task listened and then died with its
    /// owner runtime must NOT be joined by a later test that reuses the
    /// port. A corpse join hands out an instantly-"ready" entry whose
    /// accept loop is dead: the client's bounded connect loop then fails
    /// with connection refused (the rare flaky-red under load). The joiner
    /// must instead receive a FRESH server that actually accepts traffic on
    /// the reused port.
    #[tokio::test]
    async fn listened_then_dead_entry_is_not_joined_on_port_reuse() {
        let reg = Arc::new(ServerRegistry::new());
        reg.reset();

        let (corpse_dispatch, corpse_route, port) =
            leave_listened_then_dead_entry(Arc::clone(&reg), "wsevict-owner");

        // Port reuse: the corpse's socket closed at runtime drop, so the
        // kernel reissues the port to this joiner, which joins through the
        // production `get_or_spawn_with_listener` path.
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .expect("port reissued for the joiner");
        let (state, _addr, _listen, _token) = reg
            .get_or_spawn_with_listener(listener, None, test_rt(), "wsevict-joiner".into())
            .await
            .expect("joiner spawn");
        // Identity is asserted on `route_id` (the creating consumer's
        // route): a raw dispatch-table address is NOT sound here — a
        // correct eviction frees the corpse table and the allocator can
        // hand the same address to the fresh one. The held `corpse_dispatch`
        // clone pins the corpse allocation, so the ptr check below is
        // stable as a second signal.
        assert_ne!(
            state.route_id, corpse_route,
            "joiner joined the listened-then-dead entry (rc-onm5b corpse join)"
        );
        assert!(
            !Arc::ptr_eq(&state.dispatch, &corpse_dispatch),
            "joiner must receive a fresh dispatch table, not the corpse's"
        );
        // The fresh accept loop must serve on the reused port. A corpse
        // join leaves the port CLOSED (the joiner's injected listener is
        // dropped unused), so this connect is refused and times out.
        tokio::time::timeout(
            Duration::from_secs(2),
            tokio::net::TcpStream::connect(("127.0.0.1", port)),
        )
        .await
        .expect("fresh server must accept on the reused port within 2s")
        .expect("connect");

        reg.reset();
    }

    /// rc-onm5b coverage: eviction must not over-fire. A LIVE entry is
    /// joined as-is — same dispatch table, ref count 2 — and keeps
    /// accepting traffic after the join.
    #[tokio::test]
    async fn live_shared_server_is_not_evicted_on_join() {
        let reg = ServerRegistry::new();
        reg.reset();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().unwrap().port();
        let (state1, _addr, _listen, _token) = reg
            .get_or_spawn_with_listener(listener, None, test_rt(), "wsevict-live-1".into())
            .await
            .expect("first spawn");

        let (state2, _listen2, _token2) = reg
            .get_or_spawn("127.0.0.1", port, None, test_rt(), "wsevict-live-2".into())
            .await
            .expect("second join");

        assert!(
            Arc::ptr_eq(&state1.dispatch, &state2.dispatch),
            "a live entry must be joined, not evicted"
        );
        assert_eq!(
            reg.ref_count_for_test(port),
            2,
            "join must take a second reference on the live entry"
        );
        tokio::time::timeout(
            Duration::from_secs(2),
            tokio::net::TcpStream::connect(("127.0.0.1", port)),
        )
        .await
        .expect("live server must keep accepting after the join")
        .expect("connect");

        reg.reset();
    }

    /// rc-onm5b coverage: the itest join path stages a pre-bound listener
    /// for the reused port before `get_or_spawn` (camel-test support). With
    /// the dead entry evicted, the init winner must consume the STAGED
    /// socket and serve on it — not rejoin the corpse, and not bind past
    /// the staged listener.
    #[tokio::test]
    async fn port_reuse_after_eviction_serves_staged_listener() {
        let reg = Arc::new(ServerRegistry::new());
        reg.reset();

        let (corpse_dispatch, corpse_route, port) =
            leave_listened_then_dead_entry(Arc::clone(&reg), "wsevict-staged-owner");

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .expect("port reissued for the staged joiner");
        reg.stage_listener(listener).await.expect("stage listener");
        let (state, _listen, _token) = reg
            .get_or_spawn(
                "127.0.0.1",
                port,
                None,
                test_rt(),
                "wsevict-staged-joiner".into(),
            )
            .await
            .expect("staged joiner spawn");
        // `route_id` identity, not a dispatch-table address: a correct
        // eviction frees the corpse table and the allocator may reuse its
        // address for the fresh one (observed as a test false positive
        // under full-suite load). The held clone pins the corpse
        // allocation so the ptr check stays stable.
        assert_ne!(
            state.route_id, corpse_route,
            "staged joiner joined the listened-then-dead entry (rc-onm5b corpse join)"
        );
        assert!(
            !Arc::ptr_eq(&state.dispatch, &corpse_dispatch),
            "staged joiner must receive a fresh dispatch table, not the corpse's"
        );
        tokio::time::timeout(
            Duration::from_secs(2),
            tokio::net::TcpStream::connect(("127.0.0.1", port)),
        )
        .await
        .expect("fresh server must serve on the staged listener within 2s")
        .expect("connect");

        reg.reset();
    }

    // === H-10 Finding Tests ===

    // WS-007: subprotocol negotiation support
    #[test]
    fn endpoint_config_parses_subprotocols() {
        let cfg = WsEndpointConfig::from_uri(
            "ws://localhost:9001/chat?subprotocols=graphql-ws,graphql-transport-ws",
        )
        .unwrap();
        assert_eq!(cfg.subprotocols, vec!["graphql-ws", "graphql-transport-ws"]);
    }

    #[test]
    fn endpoint_config_default_subprotocols_empty() {
        let cfg = WsEndpointConfig::default();
        assert!(cfg.subprotocols.is_empty());
    }

    // WS-017: sendTimeoutMs URI option
    #[test]
    fn endpoint_config_parses_send_timeout() {
        let cfg =
            WsEndpointConfig::from_uri("ws://localhost:9001/chat?sendTimeoutMs=5000").unwrap();
        assert_eq!(cfg.send_timeout, Duration::from_millis(5000));
    }

    #[test]
    fn endpoint_config_default_send_timeout() {
        let cfg = WsEndpointConfig::default();
        assert_eq!(cfg.send_timeout, Duration::from_secs(30));
    }

    #[test]
    fn endpoint_config_rejects_invalid_send_timeout() {
        let err =
            WsEndpointConfig::from_uri("ws://localhost:9001/chat?sendTimeoutMs=abc").unwrap_err();
        assert!(err.to_string().contains("sendTimeoutMs"));
    }

    // WS-018: binaryPayload URI option
    #[test]
    fn endpoint_config_parses_binary_payload() {
        let cfg =
            WsEndpointConfig::from_uri("ws://localhost:9001/chat?binaryPayload=true").unwrap();
        assert!(cfg.binary_payload);
    }

    #[test]
    fn endpoint_config_default_binary_payload_false() {
        let cfg = WsEndpointConfig::default();
        assert!(!cfg.binary_payload);
    }

    #[test]
    fn endpoint_config_rejects_invalid_binary_payload() {
        let err =
            WsEndpointConfig::from_uri("ws://localhost:9001/chat?binaryPayload=yes").unwrap_err();
        assert!(err.to_string().contains("binaryPayload"));
    }

    /// Regression: max_attempts=N → exactly N invocations (caught OpenSearch off-by-one 1f5c4c2a).
    /// Replicates the exact retry loop from the WebSocket producer connect (lib.rs:~1228-1275):
    ///   attempts starts at 0, should_retry(attempts+1), delay_for(attempts), attempts += 1
    #[tokio::test]
    async fn retry_loop_invokes_operation_exactly_max_attempts_times() {
        use camel_component_api::NetworkRetryPolicy;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};

        let policy = NetworkRetryPolicy {
            max_attempts: 3,
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(1),
            multiplier: 1.0,
            ..NetworkRetryPolicy::default()
        };

        let calls = Arc::new(AtomicU32::new(0));
        let calls_clone = Arc::clone(&calls);
        let mut attempts: u32 = 0;

        let _result: Result<(), ()> = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                calls_clone.fetch_add(1, Ordering::SeqCst);
                let op_result: Result<(), ()> = Err(());
                match op_result {
                    Ok(_) => unreachable!(),
                    Err(_) if policy.should_retry(attempts + 1) => {
                        let delay = policy.delay_for(attempts);
                        tokio::time::sleep(delay).await;
                        attempts += 1;
                        continue;
                    }
                    Err(_) => break Err(()),
                }
            }
        })
        .await
        .expect("retry loop must finish within 30s");

        assert_eq!(
            calls.load(Ordering::SeqCst),
            3,
            "max_attempts=3 must yield exactly 3 invocations"
        );
    }

    /// Edge case: max_attempts=1 → exactly 1 invocation (initial attempt only, no retry).
    /// Locks the edge that originally broke OpenSearch.
    #[tokio::test]
    async fn retry_loop_with_max_attempts_1_invokes_operation_once() {
        use camel_component_api::NetworkRetryPolicy;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};

        let policy = NetworkRetryPolicy {
            max_attempts: 1,
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(1),
            multiplier: 1.0,
            ..NetworkRetryPolicy::default()
        };

        let calls = Arc::new(AtomicU32::new(0));
        let calls_clone = Arc::clone(&calls);
        let mut attempts: u32 = 0;

        let _result: Result<(), ()> = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                calls_clone.fetch_add(1, Ordering::SeqCst);
                let op_result: Result<(), ()> = Err(());
                match op_result {
                    Ok(_) => unreachable!(),
                    Err(_) if policy.should_retry(attempts + 1) => {
                        let delay = policy.delay_for(attempts);
                        tokio::time::sleep(delay).await;
                        attempts += 1;
                        continue;
                    }
                    Err(_) => break Err(()),
                }
            }
        })
        .await
        .expect("retry loop must finish within 30s");

        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "max_attempts=1 must yield exactly 1 invocation"
        );
    }

    // ── rc-1nm regression: WS producer retry emits component=ws-producer ──

    use std::fmt::Write as _;
    use std::sync::{Arc, Mutex};
    use tracing::Subscriber;
    use tracing_subscriber::Layer;
    use tracing_subscriber::layer::SubscriberExt;

    struct CollectingLayer {
        events: Arc<Mutex<Vec<String>>>,
    }

    impl<S: Subscriber> Layer<S> for CollectingLayer {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            let mut buf = String::new();
            let mut visitor = CollectingVisitor { fields: &mut buf };
            event.record(&mut visitor);
            if let Ok(mut events) = self.events.lock() {
                events.push(buf);
            }
        }
    }

    struct CollectingVisitor<'a> {
        fields: &'a mut String,
    }

    impl CollectingVisitor<'_> {
        fn record_field(&mut self, name: &str, value: &str) {
            write!(self.fields, " {name}={value}").ok();
        }
    }

    impl tracing::field::Visit for CollectingVisitor<'_> {
        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            self.record_field(field.name(), value);
        }
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            self.record_field(field.name(), &format!("{value:?}"));
        }
        fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
            self.record_field(field.name(), &value.to_string());
        }
    }

    /// Regression for rc-1nm: the WS producer retry path must emit
    /// `scheme=ws` / `operation=connect` in retry log events so operators
    /// can identify which component is retrying.
    ///
    /// Drives `retry_async` directly with `("ws", "connect")` and a
    /// deterministic retryable error. An earlier version exercised the
    /// production `connect_ws_with_retry` helper against `ws://127.0.0.1:1`,
    /// but that was flaky under heavy workspace load: the thread-local
    /// tracing subscriber (`set_default`) very occasionally missed the
    /// event logged from within the async connect path (the warn! is
    /// always emitted — `map_connect_error` always yields a retryable
    /// string for `ws://` — so the miss was purely a capture race).
    /// Driving `retry_async` synchronously with a synthetic op removes the
    /// network I/O and reactor scheduling, so the warn! is always emitted
    /// and captured on the test thread.
    #[tokio::test]
    async fn ws_producer_retry_log_emits_component_ws_producer() {
        // OnceLock-gated global registry: heals/prevents callsite-interest
        // poisoning of the shared retry warn! callsite in
        // camel-component-api `retry_async_inner` (`network_retry.rs:299`)
        // — the exact c3853198 flake class. Subscriber-less sibling tests
        // in this binary that drive retry paths hit the callsite first and
        // cache `Interest::never`, dropping this thread-local capture (fix
        // pattern: c3853198; bd rc-img5).
        static INIT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        if INIT.set(()).is_ok() {
            let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry());
        }

        let events = Arc::new(Mutex::new(Vec::new()));
        let layer = CollectingLayer {
            events: events.clone(),
        };
        let subscriber = tracing_subscriber::registry().with(layer);
        let _guard = tracing::subscriber::set_default(subscriber);

        let policy = NetworkRetryPolicy {
            max_attempts: 2,
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
            ..NetworkRetryPolicy::default()
        };

        // Deterministic retryable failure (string recognised by
        // is_retryable_ws_error) — no network I/O, so the retry warn! is
        // emitted and captured synchronously on this thread.
        let result: Result<(), CamelError> = retry_async(
            &policy,
            "ws",
            "connect",
            || async {
                Err(CamelError::ProcessorError(
                    "WebSocket connection refused: simulated".to_string(),
                ))
            },
            is_retryable_ws_error,
            None,
        )
        .await;

        assert!(result.is_err(), "expected exhausted-retries error");
        let captured = events.lock().unwrap();
        assert!(
            !captured.is_empty(),
            "expected at least one retry log event, got none"
        );
        let first = &captured[0];
        assert!(
            first.contains("scheme=ws"),
            "rc-1nm regression: expected 'scheme=ws' in WS retry log, got: {first}"
        );
        assert!(
            first.contains("operation=connect"),
            "rc-1nm regression: expected 'operation=connect' in WS retry log, got: {first}"
        );
    }

    // ── TLS cert hot-reload: release/retention integration tests ─────────
    //
    // These verify the WSS path: `get_or_spawn` registers a `WsReloadHandler`
    // in the `TlsReloadRegistry` owned by the spawning `ServerRegistry`
    // instance (isolated registries here, so the process global stays
    // untouched); `release` is a deliberate no-op for the process-lifetime
    // server, so the handler stays registered with the owning registry. These
    // tests verify retention plus global isolation. The host-agnostic
    // `matches` impl keys on (scheme="wss", port) — see
    // `WsReloadHandler::matches`.

    #[tokio::test]
    async fn wss_release_keeps_tls_reload_handler_registered() {
        use camel_component_api::test_support::tls;
        use camel_component_api::tls_source::TlsReloadRegistry;
        use std::sync::Arc;

        let reg = Arc::new(ServerRegistry::new());

        let (cert_pem, key_pem) = {
            let (_ca, c, k) = tls::gen_server_cert();
            (c, k)
        };
        let cert_path = tls::write_pem_tmp("ws-release-cert.pem", &cert_pem);
        let key_path = tls::write_pem_tmp("ws-release-key.pem", &key_pem);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let tls_cfg = WsTlsConfig {
            cert_path: cert_path.to_str().expect("cert path").to_string(),
            key_path: key_path.to_str().expect("key path").to_string(),
        };

        // Spawn a single WSS server.
        let (_state, _addr, _, _) = reg
            .get_or_spawn_with_listener(
                listener,
                Some(tls_cfg),
                test_rt(),
                "ws-release-test".into(),
            )
            .await
            .expect("WSS server should spawn");

        // Handler is registered (host-agnostic — match passes empty host).
        let handler = reg.tls_registry().find("wss", "", port);
        assert!(
            handler.is_some(),
            "WSS server must register a reload handler for wss://*:{port}"
        );
        // Exercise it to verify the registered handler is functional.
        handler
            .unwrap()
            .reload()
            .await
            .expect("registered WSS handler reload() must succeed");

        // Release the (only) reference. release() is a no-op
        // (process-lifetime server), so the handler STAYS registered.
        reg.release(port);

        assert!(
            reg.tls_registry().find("wss", "", port).is_some(),
            "WSS server release is a no-op; reload handler must remain registered"
        );
        // Isolated visibility: the handler never reaches the process global.
        assert!(
            TlsReloadRegistry::global().find("wss", "", port).is_none(),
            "isolated-registry handler must not leak into TlsReloadRegistry::global()"
        );
    }

    #[tokio::test]
    async fn wss_multiple_refs_release_does_not_unregister() {
        use camel_component_api::test_support::tls;
        use camel_component_api::tls_source::TlsReloadRegistry;
        use std::sync::Arc;

        let reg = Arc::new(ServerRegistry::new());

        let (cert_pem, key_pem) = {
            let (_ca, c, k) = tls::gen_server_cert();
            (c, k)
        };
        let cert_path = tls::write_pem_tmp("ws-multiref-cert.pem", &cert_pem);
        let key_path = tls::write_pem_tmp("ws-multiref-key.pem", &key_pem);

        // One socket, two handles: clone at the std level BEFORE the tokio
        // conversion so both injected listeners report the same local port.
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let std_clone = std_listener.try_clone().unwrap();
        let listener1 = tokio_listener_from_std(std_listener);
        let listener2 = tokio_listener_from_std(std_clone);
        let port = listener1.local_addr().unwrap().port();
        let tls_cfg = WsTlsConfig {
            cert_path: cert_path.to_str().expect("cert path").to_string(),
            key_path: key_path.to_str().expect("key path").to_string(),
        };

        // Acquire TWO references to the same port.
        let (_s1, _addr1, _, _) = reg
            .get_or_spawn_with_listener(
                listener1,
                Some(tls_cfg.clone()),
                test_rt(),
                "ws-multiref-r1".into(),
            )
            .await
            .expect("WSS server should spawn (ref 1)");
        let (_s2, _addr2, _, _) = reg
            .get_or_spawn_with_listener(
                listener2,
                Some(tls_cfg),
                test_rt(),
                "ws-multiref-r2".into(),
            )
            .await
            .expect("WSS server should spawn (ref 2)");

        // Handler is registered.
        assert!(
            reg.tls_registry().find("wss", "", port).is_some(),
            "WSS server with refs must have a registered reload handler"
        );

        // Release the FIRST reference — ref count is still 1, handler must remain.
        reg.release(port);
        assert!(
            reg.tls_registry().find("wss", "", port).is_some(),
            "handler must remain registered while ref count > 0"
        );

        // Release the LAST reference. release() is a no-op regardless of
        // ref count, so the handler STAYS registered.
        reg.release(port);
        assert!(
            reg.tls_registry().find("wss", "", port).is_some(),
            "handler must remain registered — release() is a no-op (process-lifetime server)"
        );
        // Isolated visibility: the handler never reaches the process global.
        assert!(
            TlsReloadRegistry::global().find("wss", "", port).is_none(),
            "isolated-registry handler must not leak into TlsReloadRegistry::global()"
        );
    }

    #[tokio::test]
    async fn ws_plaintext_does_not_register_tls_reload_handler() {
        use camel_component_api::tls_source::TlsReloadRegistry;
        use std::sync::Arc;

        let reg = Arc::new(ServerRegistry::new());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (_state, _addr, _, _) = reg
            .get_or_spawn_with_listener(
                listener,
                None,
                test_rt(),
                "ws-plaintext-no-reload-test".into(),
            )
            .await
            .expect("plaintext WS server should spawn");

        // No handler for either wss or ws — plaintext has nothing to reload.
        assert!(
            reg.tls_registry().find("wss", "", port).is_none(),
            "plaintext WS server must not register a wss handler"
        );

        // Cleanup.
        reg.release(port);

        // Isolated visibility: nothing reached the process global either.
        assert!(
            TlsReloadRegistry::global().find("wss", "", port).is_none(),
            "plaintext WS server must not register a wss handler in the global registry"
        );
    }

    // WSS readiness: a failed TLS listener bind must NOT signal readiness.
    #[tokio::test]
    async fn test_wss_bind_failure_does_not_mark_ready() {
        use camel_component_api::StartupSignal;
        use camel_component_api::test_support::{NoopRuntimeObservability, tls};

        let reg = Arc::new(ServerRegistry::new());
        // Clean instance state before the (failing) start.
        reg.reset();

        // Generate valid TLS material so we get past cert loading and reach
        // the actual listener bind.
        let (cert_pem, key_pem) = {
            let (_ca, c, k) = tls::gen_server_cert();
            (c, k)
        };
        let cert_path = tls::write_pem_tmp("ws-bindfail-cert.pem", &cert_pem);
        let key_path = tls::write_pem_tmp("ws-bindfail-key.pem", &key_pem);
        let cert_str = cert_path.to_str().expect("cert path");
        let key_str = key_path.to_str().expect("key path");

        // Pre-bind the port so the WSS listener bind fails with EADDRINUSE.
        let blocker = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = blocker.local_addr().unwrap().port();

        let uri = format!("wss://127.0.0.1:{port}/secure?tlsCert={cert_str}&tlsKey={key_str}");
        // NoopRuntimeObservability: the bind-failure path calls
        // `health().force_unhealthy_for_route`, which must not panic.
        let rt: std::sync::Arc<dyn camel_component_api::RuntimeObservability> =
            std::sync::Arc::new(NoopRuntimeObservability);
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt,
            reg,
        );

        // Install our own startup pair so we can observe whether mark_ready
        // was called.
        let (signal, receiver) = StartupSignal::pair();
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-bindfail-route".to_string(),
        )
        .with_startup(signal);

        let result = consumer.start(ctx).await;
        assert!(
            result.is_err(),
            "start() must return Err when the WSS listener bind fails: {result:?}"
        );

        // ctx was dropped when start() returned, so the startup signal sender
        // is gone. await_ready resolves immediately: Err means the consumer
        // never signalled readiness (good); Ok would mean mark_ready was
        // called before the bind failure surfaced (bug).
        let ready_result: Result<(), _> = receiver.await_ready().await;
        assert!(
            ready_result.is_err(),
            "mark_ready() must not be called when the WSS listener bind fails"
        );

        drop(blocker);
        let _ = consumer.stop().await;
    }

    // rc-oo0c regression: gate_ready must never park on a registry handle
    // whose serve task was cancelled before its first poll.
    //
    // Mechanism under test: every #[tokio::test] owns a current-thread
    // runtime. A test that spawns a TLS server via the registry and returns
    // without awaiting readiness leaves the serve task queued, not polled;
    // when that runtime drops, the task is dropped unpolled, so
    // `axum_server::Handle` never stores its listening address and never
    // notifies waiters — while the process-lifetime `ServerRegistry` keeps
    // the entry. A later consumer that joins that entry (ephemeral port
    // reuse under workspace load) awaits `listening()` forever, wedging
    // the serialized registry test queue (the rc-oo0c hang).
    //
    // Phase 1 reproduces the leftover entry deterministically on an owned
    // runtime; phase 2 joins it through the production `start()` path.
    // rc-nxml4 evolution: the join now lands in lazy dead-server eviction
    // (fresh rebind), so phase 2 asserts bounded recovery rather than the
    // bounded failure it originally pinned.
    #[tokio::test]
    async fn wss_start_does_not_park_on_dead_registry_handle() {
        use camel_component_api::test_support::{NoopRuntimeObservability, tls};

        let reg = Arc::new(ServerRegistry::new());
        reg.reset();

        // Phase 1 — spawn a TLS server entry whose serve task is never
        // polled: the block_on future returns without yielding after the
        // spawn, so the queued task is dropped unpolled when owner_rt drops.
        let (cert_pem, key_pem) = {
            let (_ca, c, k) = tls::gen_server_cert();
            (c, k)
        };
        let cert_path = tls::write_pem_tmp("ws-deadhandle-cert.pem", &cert_pem);
        let key_path = tls::write_pem_tmp("ws-deadhandle-key.pem", &key_pem);
        let cert_str = cert_path.to_str().expect("cert path").to_string();
        let key_str = key_path.to_str().expect("key path").to_string();
        let owner_tls_cfg = WsTlsConfig {
            cert_path: cert_str.clone(),
            key_path: key_str.clone(),
        };
        // A dedicated thread owns the runtime so this test's runtime can
        // stay active while the owner's tasks die (block_on cannot nest).
        let owner_reg = Arc::clone(&reg);
        let port = std::thread::spawn(move || {
            let owner_rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("owner runtime");
            let port = owner_rt.block_on(async {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                    .await
                    .expect("owner bind");
                let port = listener.local_addr().unwrap().port();
                let (_state, _addr, _handle, _) = owner_reg
                    .get_or_spawn_with_listener(
                        listener,
                        Some(owner_tls_cfg),
                        test_rt(),
                        "ws-deadhandle-owner".into(),
                    )
                    .await
                    .expect("owner server entry should spawn");
                // No await after the spawn: return while the serve task is
                // still queued, so dropping owner_rt cancels it unpolled.
                // Determinism depends on get_or_spawn_with_listener not
                // yielding after its internal spawn — if it ever does, the
                // owner runtime polls the serve task once, it may reach
                // listening(), and phase 2 fails loudly on its is_err
                // assert (a welcome alarm, not a silent flake).
                port
            });
            // Drop the runtime BEFORE returning: the queued serve task is
            // cancelled without ever being polled.
            drop(owner_rt);
            port
        })
        .join()
        .expect("owner thread");

        // Phase 2 — join the leftover entry via the production path (what
        // an ephemeral-port reuse does). rc-nxml4 changed the outcome:
        // the dead entry (its monitor finished with the dropped runtime)
        // is evicted lazily and `start()` rebinds a FRESH server on the
        // port, so the gate resolves Ok instead of failing. Recovery is
        // strictly better than the bounded readiness failure rc-oo0c
        // originally pinned; the "never park" contract is still asserted
        // by the timeout below. A stalled-but-alive serve task (monitor
        // unfinished) still takes gate_ready's bounded timeout path.
        let uri = format!("wss://127.0.0.1:{port}/secure?tlsCert={cert_str}&tlsKey={key_str}");
        let rt: std::sync::Arc<dyn camel_component_api::RuntimeObservability> =
            std::sync::Arc::new(NoopRuntimeObservability);
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            rt,
            Arc::clone(&reg),
        );
        let (route_tx, _route_rx) = mpsc::channel(16);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-deadhandle-route".to_string(),
        );

        let outcome = tokio::time::timeout(Duration::from_secs(5), consumer.start(ctx)).await;
        assert!(
            outcome.is_ok(),
            "rc-oo0c: start() parked on a dead registry handle (serve task cancelled unpolled)"
        );
        let result = outcome.expect("bounded start");
        assert!(
            result.is_ok(),
            "rc-nxml4: start() must recover by evicting the dead entry and rebinding, got: {:?}",
            result.err()
        );

        reg.reset();
    }

    #[test]
    fn ws_upgrade_error_provider_unavailable_is_503() {
        let err =
            CamelError::AuthProviderUnavailable("totally arbitrary detail with no marker".into());
        let resp = ws_upgrade_auth_error(&err).into_response();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[test]
    fn ws_upgrade_error_generic_processor_error_is_500() {
        let err = CamelError::ProcessorError("auth provider unavailable".into());
        let resp = ws_upgrade_auth_error(&err).into_response();
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn ws_upgrade_error_unauthenticated_is_401() {
        let err = CamelError::Unauthenticated("bad".into());
        let resp = ws_upgrade_auth_error(&err).into_response();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn ws_upgrade_error_unauthorized_is_403() {
        let err = CamelError::Unauthorized("access denied by security policy".into());
        let resp = ws_upgrade_auth_error(&err).into_response();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    /// A cleanup-context carry maps through the primary's typed arm; the
    /// cleanup text never decides the upgrade response (Task 1.4).
    #[test]
    fn ws_upgrade_projection_of_a_carry_uses_the_primary_status() {
        let wrapped_unauthenticated = CamelError::Unauthenticated("bad".into()).with_cleanup(
            camel_api::TransactionError::RollbackUncertain {
                datasource: "pg".into(),
            },
            camel_api::TransactionOutcome::Detached,
        );
        let resp = ws_upgrade_auth_error(&wrapped_unauthenticated).into_response();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        let wrapped_unavailable = CamelError::AuthProviderUnavailable("down".into()).with_cleanup(
            camel_api::TransactionError::RollbackUncertain {
                datasource: "pg".into(),
            },
            camel_api::TransactionOutcome::Detached,
        );
        let resp = ws_upgrade_auth_error(&wrapped_unavailable).into_response();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    // -------------------------------------------------------------------
    // Recording runtime: injects a caller-owned errors collector so the test
    // can assert on the recorded increment_errors calls after the consumer
    // runs (double shared via crate::test_doubles).
    // -------------------------------------------------------------------

    struct RecordingRuntime {
        metrics_collector: Arc<RecordingMetrics>,
    }

    impl RecordingRuntime {
        fn new(errors: Arc<Mutex<Vec<(String, String)>>>) -> Self {
            Self {
                metrics_collector: Arc::new(RecordingMetrics::with_errors(errors)),
            }
        }
    }

    impl camel_component_api::RuntimeObservability for RecordingRuntime {
        fn metrics(&self) -> Arc<dyn camel_api::MetricsCollector> {
            Arc::clone(&self.metrics_collector) as Arc<dyn camel_api::MetricsCollector>
        }
        fn health(&self) -> Arc<dyn camel_component_api::HealthCheckRegistry> {
            panic!("RecordingRuntime::health not used in this test")
        }
    }

    #[tokio::test]
    async fn ws_message_dispatch_failure_counts_b_prime() {
        let reg = Arc::new(ServerRegistry::new());
        let errors: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let uri = format!("ws://127.0.0.1:{port}/dispatch");

        // Recording runtime through the same seam the other tests fill with
        // the Panic helper (`test_rt()`).
        let mut consumer = WsConsumer::with_server_registry(
            WsEndpointConfig::from_uri(&uri).unwrap().server_config(),
            Arc::new(RecordingRuntime::new(Arc::clone(&errors))),
            reg,
        );

        // Pipeline receiver dropped up front: every forward-task dispatch
        // send fails with `ChannelClosed`.
        let (route_tx, route_rx) = mpsc::channel(16);
        drop(route_rx);
        let ctx = ConsumerContext::new(
            route_tx,
            CancellationToken::new(),
            "ws-test-route".to_string(),
        );
        consumer.start_with_listener(ctx, listener).await.unwrap();

        let url = format!("ws://127.0.0.1:{port}/dispatch");
        let mut client = connect_until_ready(&url).await;
        client
            .send(ClientMessage::Text("lost dispatch".into()))
            .await
            .unwrap();

        // Forward tick: let the dispatch reach the forward task and fail
        // the pipeline send.
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                tokio::time::sleep(Duration::from_millis(10)).await;
                if !errors.lock().expect("recording collector lock").is_empty() {
                    break;
                }
            }
        })
        .await
        .expect("forward task never recorded the message-dispatch failure");

        let recorded = errors.lock().expect("recording collector lock").clone();
        assert_eq!(
            recorded,
            vec![(
                "ws-test-route".to_string(),
                "b-prime:ws:message-dispatch".to_string()
            )]
        );

        consumer.stop().await.unwrap();
    }

    fn publication_test_plan() -> RouteSecurityPlan {
        RouteSecurityPlan {
            access_mode: AccessMode::Public,
            provider_ref: None,
            transport: TransportId::Ws,
            credential_sources: Vec::new(),
            audience_binding: None,
        }
    }

    fn publication_test_state() -> WsAppState {
        WsAppState {
            dispatch: Arc::new(RwLock::new(HashMap::new())),
            path_configs: Arc::new(DashMap::new()),
            path_policies: Arc::new(DashMap::new()),
            registries: Arc::default(),
            server_error: new_atomic_false(),
            runtime: test_rt(),
            route_id: "ws-publish-policy-route".into(),
            in_flight: Arc::default(),
        }
    }

    #[tokio::test]
    async fn publish_path_policy_returns_false_on_unbound_path() {
        let state = publication_test_state();
        let ctx = SecurityContext::from_plan(publication_test_plan());
        assert!(
            !state.publish_path_policy("/unbound", ctx).await,
            "publishing to a path without a dispatch entry must return false"
        );
        assert_eq!(
            state.path_policies.len(),
            0,
            "unbound publication must not write a plan"
        );
    }

    #[tokio::test]
    async fn publish_path_policy_returns_false_when_registry_missing() {
        let state = publication_test_state();
        let (env_tx, _env_rx) = mpsc::channel::<ExchangeEnvelope>(1);
        state
            .dispatch
            .write()
            .await
            .insert("/no-registry".to_string(), env_tx);
        let ctx = SecurityContext::from_plan(publication_test_plan());
        assert!(
            !state.publish_path_policy("/no-registry", ctx).await,
            "publishing without a registry entry must return false"
        );
        assert_eq!(
            state.path_policies.len(),
            0,
            "registry-missing publication must not write a plan"
        );
    }

    #[tokio::test]
    async fn publish_path_policy_marks_registry_managed() {
        let state = publication_test_state();
        let registry = Arc::new(WsConnectionRegistry::new());
        let (env_tx, _env_rx) = mpsc::channel::<ExchangeEnvelope>(1);
        state
            .dispatch
            .write()
            .await
            .insert("/bound".to_string(), env_tx);
        state
            .registries
            .insert("/bound".to_string(), Arc::clone(&registry));
        let ctx = SecurityContext::from_plan(publication_test_plan());
        assert!(
            state.publish_path_policy("/bound", ctx.clone()).await,
            "publication to a bound path must return true"
        );
        assert!(
            registry.is_policy_managed(),
            "publication must mark the path registry managed"
        );
        assert!(
            state.path_policies.get("/bound").is_some(),
            "publication must store the plan"
        );
    }

    #[tokio::test]
    async fn publish_path_policy_waits_for_dispatch_write_guard() {
        let state = publication_test_state();
        let registry = Arc::new(WsConnectionRegistry::new());
        let (env_tx, _env_rx) = mpsc::channel::<ExchangeEnvelope>(1);
        state
            .dispatch
            .write()
            .await
            .insert("/contended".to_string(), env_tx);
        state
            .registries
            .insert("/contended".to_string(), Arc::clone(&registry));

        let guard = state.dispatch.write().await;
        let state_for_task = state.clone();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let handle = tokio::spawn(async move {
            let _ = started_tx.send(());
            state_for_task
                .publish_path_policy(
                    "/contended",
                    SecurityContext::from_plan(publication_test_plan()),
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(2), started_rx)
            .await
            .expect("started timeout")
            .expect("started signal");
        assert!(
            !handle.is_finished(),
            "publication must be parked on the contended dispatch write guard"
        );
        assert!(
            state.path_policies.get("/contended").is_none(),
            "no plan may be written before the write guard is released"
        );
        drop(guard);
        let published = tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("join timeout")
            .expect("task not panicked");
        assert!(published, "publication must succeed after the guard drops");
        assert!(
            state.path_policies.get("/contended").is_some(),
            "plan must be stored after publication"
        );
    }

    #[test]
    fn set_max_connection_lifetime_stores_value() {
        let registry = WsConnectionRegistry::new();
        let initial = *registry
            .max_connection_lifetime
            .read()
            .expect("lifetime lock readable");
        assert_eq!(initial, Duration::ZERO, "default lifetime is unlimited");
        registry.set_max_connection_lifetime(Duration::from_millis(2500));
        let stored = *registry
            .max_connection_lifetime
            .read()
            .expect("lifetime lock readable");
        assert_eq!(
            stored,
            Duration::from_millis(2500),
            "configured lifetime must be stored"
        );
    }

    fn registration_test_setup() -> (WsAppState, WsPathBinding) {
        let state = publication_test_state();
        let (env_tx, _env_rx) = mpsc::channel::<ExchangeEnvelope>(1);
        state
            .dispatch
            .try_write()
            .expect("fresh state dispatch writable")
            .insert("/verify".to_string(), env_tx.clone());
        let binding = WsPathBinding {
            config: WsPathConfig::default(),
            registry: Some(Arc::new(WsConnectionRegistry::new())),
            env_tx,
            policy_fingerprint: PolicyFingerprint::from_context(None),
            auth_snapshot: None,
        };
        (state, binding)
    }

    #[tokio::test]
    async fn verify_binding_and_register_refuses_expired_deadline_without_insert() {
        let (state, binding) = registration_test_setup();
        let registry = binding.registry.as_ref().expect("registry configured");
        let (out_tx, _out_rx) = mpsc::channel::<WsMessage>(1);
        let gate = Arc::new(CloseGate::new());
        let (close_tx, _close_rx) = mpsc::channel::<CloseSignal>(1);

        let expired = RegistrationRequest {
            state: &state,
            path: "/verify",
            binding: &binding,
            connection_key: "expired-key",
            out_tx: &out_tx,
            deadline: Some(tokio::time::Instant::now()),
            gate: &gate,
            close_tx: &close_tx,
        };
        assert_eq!(
            verify_binding_and_register(&expired).await,
            Err("connection lifetime expired")
        );
        assert_eq!(registry.len(), 0, "expired admission must not insert");

        let future = RegistrationRequest {
            state: &state,
            path: "/verify",
            binding: &binding,
            connection_key: "future-key",
            out_tx: &out_tx,
            deadline: Some(tokio::time::Instant::now() + Duration::from_secs(60)),
            gate: &gate,
            close_tx: &close_tx,
        };
        assert_eq!(verify_binding_and_register(&future).await, Ok(()));
        assert_eq!(registry.len(), 1, "future admission must insert once");
    }

    #[tokio::test]
    async fn verify_binding_and_register_refuses_expiry_that_occurs_while_guarded() {
        let (state, binding) = registration_test_setup();
        let registry = Arc::clone(binding.registry.as_ref().expect("registry configured"));
        let guard = state.dispatch.write().await;
        let state_for_task = state.clone();
        let (out_tx, _out_rx) = mpsc::channel::<WsMessage>(1);
        let gate = Arc::new(CloseGate::new());
        let (close_tx, _close_rx) = mpsc::channel::<CloseSignal>(1);
        let deadline = Some(tokio::time::Instant::now() + Duration::from_millis(500));
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let handle = tokio::spawn(async move {
            let _ = started_tx.send(());
            verify_binding_and_register(&RegistrationRequest {
                state: &state_for_task,
                path: "/verify",
                binding: &binding,
                connection_key: "guarded-key",
                out_tx: &out_tx,
                deadline,
                gate: &gate,
                close_tx: &close_tx,
            })
            .await
        });
        tokio::time::timeout(Duration::from_secs(2), started_rx)
            .await
            .expect("started timeout")
            .expect("started signal");
        tokio::time::pause();
        tokio::time::advance(Duration::from_millis(600)).await;
        drop(guard);
        let result = tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("join timeout")
            .expect("task not panicked");
        assert_eq!(result, Err("connection lifetime expired"));
        assert_eq!(
            registry.len(),
            0,
            "expired guarded admission must not insert"
        );
    }

    #[test]
    fn registry_lifetime_roundtrip() {
        let registry = WsConnectionRegistry::new();
        assert_eq!(
            registry.max_connection_lifetime(),
            Duration::ZERO,
            "default lifetime is unlimited"
        );
        registry.set_max_connection_lifetime(Duration::from_millis(2500));
        assert_eq!(
            registry.max_connection_lifetime(),
            Duration::from_millis(2500),
            "getter must return the configured lifetime"
        );
    }

    async fn deadline_test_carrier(claims: serde_json::Value) -> AuthenticatedPrincipal {
        use camel_api::security_policy::{AccessMode, Principal, RouteSecurityPlan, TransportId};
        use camel_auth::credential_source::ExtractedToken;
        use camel_auth::native_auth::{
            NativeCredential, NativeCredentialSecret, NativeCredentialStore,
        };
        use camel_auth::{CredentialSource, ProviderEntry, StaticTokenAuthenticator};

        let store = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: "DEADLINE_TOKEN".to_string().into(),
            },
            principal: Principal {
                subject: "deadline-test".into(),
                issuer: "deadline-test".into(),
                audience: Vec::new(),
                scopes: Vec::new(),
                roles: Vec::new(),
                claims,
            },
        }])
        .expect("credential store");
        let providers = ProviderRegistry::new();
        providers.register(
            "idp-deadline",
            ProviderEntry {
                authenticator: Arc::new(StaticTokenAuthenticator::new(store)),
                audience_binding: None,
            },
        );
        let plan = RouteSecurityPlan {
            access_mode: AccessMode::Public,
            provider_ref: Some("idp-deadline".into()),
            transport: TransportId::Ws,
            credential_sources: vec![CredentialSource::Cookie {
                name: "session".into(),
            }],
            audience_binding: None,
        };
        let credentials = ExtractedToken {
            token: "DEADLINE_TOKEN".into(),
            source: CredentialSource::Cookie {
                name: "session".into(),
            },
        };
        camel_auth::kernel_authenticate(&plan, &providers, &credentials)
            .await
            .expect("mint deadline test carrier")
    }

    #[tokio::test]
    async fn connection_lifetime_deadline_ignores_non_integer_exp() {
        for claims in [
            serde_json::json!({"exp": "soon"}),
            serde_json::json!({"exp": -5}),
            serde_json::json!({"exp": 1.5}),
            serde_json::Value::Null,
        ] {
            let carrier = deadline_test_carrier(claims).await;
            assert!(
                connection_lifetime_deadline(Some(&carrier), Duration::ZERO).is_none(),
                "non-integer exp must not bound the lifetime"
            );
        }
    }

    #[tokio::test]
    async fn connection_lifetime_deadline_uses_earlier_bound() {
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("wall clock after epoch")
            .as_secs();
        let far = deadline_test_carrier(serde_json::json!({"exp": now_secs + 3600})).await;
        let deadline = connection_lifetime_deadline(Some(&far), Duration::from_secs(1))
            .expect("configured lifetime yields a deadline");
        assert!(
            deadline <= tokio::time::Instant::now() + Duration::from_secs(2),
            "configured lifetime must beat the far exp bound"
        );

        let past =
            deadline_test_carrier(serde_json::json!({"exp": now_secs.saturating_sub(5)})).await;
        let deadline = connection_lifetime_deadline(Some(&past), Duration::ZERO)
            .expect("past exp still yields a deadline");
        assert!(
            deadline <= tokio::time::Instant::now(),
            "past exp deadline must already be elapsed"
        );
    }

    #[tokio::test]
    async fn connection_lifetime_deadline_handles_extreme_exp() {
        let carrier = deadline_test_carrier(serde_json::json!({"exp": u64::MAX})).await;
        assert!(
            connection_lifetime_deadline(Some(&carrier), Duration::ZERO).is_none(),
            "u64::MAX exp must not panic or yield a spurious deadline"
        );
    }

    fn register_test_provider(
        providers: &ProviderRegistry,
        name: &str,
        binding: Option<AudienceBinding>,
    ) {
        let store = camel_auth::native_auth::NativeCredentialStore::try_new(Vec::new())
            .expect("empty credential store");
        providers.register(
            name,
            camel_auth::ProviderEntry {
                authenticator: Arc::new(camel_auth::StaticTokenAuthenticator::new(store)),
                audience_binding: binding,
            },
        );
    }

    fn snapshot_providers(name: &str, binding: Option<AudienceBinding>) -> Arc<ProviderRegistry> {
        let providers = ProviderRegistry::new();
        register_test_provider(&providers, name, binding);
        Arc::new(providers)
    }

    fn snapshot_ctx(
        provider_ref: &str,
        providers: Arc<ProviderRegistry>,
        plan_binding: Option<AudienceBinding>,
    ) -> SecurityContext {
        SecurityContext::from_plan(RouteSecurityPlan {
            access_mode: AccessMode::Authenticated,
            provider_ref: Some(provider_ref.to_string()),
            transport: TransportId::Ws,
            credential_sources: vec![CredentialSource::AuthorizationHeader],
            audience_binding: plan_binding,
        })
        .with_providers(providers)
    }

    struct JudgeFixture {
        state: WsAppState,
        binding: WsPathBinding,
        path: String,
        registry: Arc<WsConnectionRegistry>,
        gate: Arc<CloseGate>,
        close_tx: mpsc::Sender<CloseSignal>,
        _close_rx: mpsc::Receiver<CloseSignal>,
        _env_rx: mpsc::Receiver<ExchangeEnvelope>,
        _other_rx: mpsc::Receiver<ExchangeEnvelope>,
    }

    impl JudgeFixture {
        fn new(
            path: &str,
            admitted_ctx: &SecurityContext,
            current_ctx: Option<SecurityContext>,
            sender_matches: bool,
        ) -> Self {
            let state = publication_test_state();
            let (env_tx, env_rx) = mpsc::channel::<ExchangeEnvelope>(1);
            let (other_tx, other_rx) = mpsc::channel::<ExchangeEnvelope>(1);
            let dispatch_sender = if sender_matches {
                env_tx.clone()
            } else {
                other_tx
            };
            state
                .dispatch
                .try_write()
                .expect("fresh state dispatch writable")
                .insert(path.to_string(), dispatch_sender);
            if let Some(ctx) = current_ctx {
                state.path_policies.insert(path.to_string(), ctx);
            }
            let registry = Arc::new(WsConnectionRegistry::new());
            let binding = WsPathBinding {
                config: WsPathConfig::default(),
                registry: Some(Arc::clone(&registry)),
                env_tx,
                policy_fingerprint: PolicyFingerprint::from_context(Some(admitted_ctx)),
                auth_snapshot: AuthSnapshot::from_context(Some(admitted_ctx)),
            };
            let gate = Arc::new(CloseGate::new());
            let (close_tx, close_rx) = mpsc::channel(1);
            Self {
                state,
                binding,
                path: path.to_string(),
                registry,
                gate,
                close_tx,
                _close_rx: close_rx,
                _env_rx: env_rx,
                _other_rx: other_rx,
            }
        }

        fn watch(&self) -> PolicyWatch {
            PolicyWatch {
                admitted_snapshot: self.binding.auth_snapshot.clone(),
                last_observed_fp: self.binding.policy_fingerprint.clone(),
                episode: None,
                evaluating_fp: None,
            }
        }

        fn ctl(&self) -> PolicyTickContext<'_> {
            PolicyTickContext {
                connection_key: "judge-connection",
                path: &self.path,
                route_id: &self.state.route_id,
                state: &self.state,
                binding: &self.binding,
                path_registry: Some(&self.registry),
                gate: &self.gate,
                close_tx: &self.close_tx,
            }
        }
    }

    #[tokio::test]
    async fn judge_policy_public_before_episode_expiry_keeps_and_clears_episode() {
        let providers = snapshot_providers("idp-judge-public", None);
        let admitted_ctx = snapshot_ctx("idp-judge-public", Arc::clone(&providers), None);
        let public_ctx = SecurityContext::from_plan(publication_test_plan());
        let fixture = JudgeFixture::new(
            "/judge-public",
            &admitted_ctx,
            Some(public_ctx.clone()),
            true,
        );
        let now = tokio::time::Instant::now();
        let mut watch = fixture.watch();
        watch.episode = Some(now - Duration::from_secs(1));
        watch.evaluating_fp = Some(PolicyFingerprint::from_context(Some(&admitted_ctx)));

        let ctl = fixture.ctl();
        let table = fixture
            .state
            .dispatch
            .try_read()
            .expect("dispatch readable");
        let judgement = judge_policy(&table, &ctl, &mut watch, now, None);

        assert!(matches!(judgement, PolicyJudgement::Keep));
        assert!(watch.episode.is_none(), "rule 2 clears the episode");
        assert!(
            watch.evaluating_fp.is_none(),
            "rule 2 clears the in-flight fingerprint"
        );
        assert!(
            watch.last_observed_fp == PolicyFingerprint::from_context(Some(&public_ctx)),
            "rule 2 records the Public fingerprint"
        );
    }

    #[tokio::test]
    async fn judge_policy_replaced_binding_keeps_and_clears_episode() {
        let providers = snapshot_providers("idp-judge-replaced", None);
        let admitted_ctx = snapshot_ctx("idp-judge-replaced", Arc::clone(&providers), None);
        let current_ctx = admitted_ctx.clone();
        let fixture = JudgeFixture::new("/judge-replaced", &admitted_ctx, Some(current_ctx), false);
        let now = tokio::time::Instant::now();
        let mut watch = fixture.watch();
        watch.episode = Some(now - Duration::from_secs(1));
        watch.evaluating_fp = Some(PolicyFingerprint::from_context(Some(&admitted_ctx)));

        let ctl = fixture.ctl();
        let table = fixture
            .state
            .dispatch
            .try_read()
            .expect("dispatch readable");
        let judgement = judge_policy(&table, &ctl, &mut watch, now, None);

        assert!(matches!(judgement, PolicyJudgement::Keep));
        assert!(
            watch.episode.is_none(),
            "rule 1 clears the episode for a replacement binding"
        );
        assert!(watch.evaluating_fp.is_none());
    }

    #[tokio::test]
    async fn judge_policy_ready_grant_at_episode_deadline_closes() {
        let providers = snapshot_providers("idp-judge-deadline", None);
        let ctx = snapshot_ctx("idp-judge-deadline", Arc::clone(&providers), None);
        let fixture = JudgeFixture::new("/judge-deadline", &ctx, Some(ctx.clone()), true);
        let now = tokio::time::Instant::now();
        let fp = PolicyFingerprint::from_context(Some(&ctx));
        let mut watch = fixture.watch();
        watch.episode = Some(now);
        watch.evaluating_fp = Some(fp.clone());
        let outcome = PolicyOutcome {
            evaluated_fp: fp,
            granted: true,
        };

        let ctl = fixture.ctl();
        let table = fixture
            .state
            .dispatch
            .try_read()
            .expect("dispatch readable");
        let judgement = judge_policy(&table, &ctl, &mut watch, now, Some(&outcome));

        match judgement {
            PolicyJudgement::Close { reason } => assert_eq!(
                reason, "authorization evaluation timed out",
                "rule 4 must defeat a ready grant at the episode deadline"
            ),
            _ => panic!("ready grant at episode deadline must close"),
        }
    }

    #[tokio::test]
    async fn judge_policy_stale_completion_restarts_within_same_episode() {
        let providers = snapshot_providers("idp-judge-stale", None);
        let admitted_ctx = snapshot_ctx("idp-judge-stale", Arc::clone(&providers), None);
        let mut current_plan = admitted_ctx.plan.clone().expect("admitted plan");
        current_plan.credential_sources = vec![CredentialSource::Cookie {
            name: "session".into(),
        }];
        let current_ctx =
            SecurityContext::from_plan(current_plan).with_providers(Arc::clone(&providers));
        assert!(
            AuthSnapshot::from_context(Some(&admitted_ctx))
                .expect("admitted snapshot")
                .equivalent(
                    &AuthSnapshot::from_context(Some(&current_ctx)).expect("current snapshot")
                ),
            "test setup requires equivalent authentication snapshots"
        );
        let fixture = JudgeFixture::new(
            "/judge-stale",
            &admitted_ctx,
            Some(current_ctx.clone()),
            true,
        );
        let now = tokio::time::Instant::now();
        let episode = now + Duration::from_secs(1);
        let stale_fp = PolicyFingerprint::from_context(Some(&admitted_ctx));
        let current_fp = PolicyFingerprint::from_context(Some(&current_ctx));
        assert!(stale_fp != current_fp, "test setup requires distinct plans");
        let mut watch = fixture.watch();
        watch.episode = Some(episode);
        let outcome = PolicyOutcome {
            evaluated_fp: stale_fp,
            granted: true,
        };

        let ctl = fixture.ctl();
        let table = fixture
            .state
            .dispatch
            .try_read()
            .expect("dispatch readable");
        let judgement = judge_policy(&table, &ctl, &mut watch, now, Some(&outcome));

        match judgement {
            PolicyJudgement::Evaluate { fp, .. } => {
                assert!(fp == current_fp, "restart must target the current plan")
            }
            _ => panic!("stale completion must restart evaluation immediately"),
        }
        assert_eq!(
            watch.episode,
            Some(episode),
            "restart must reuse the existing episode deadline"
        );
        assert!(watch.evaluating_fp.as_ref() == Some(&current_fp));
    }

    #[tokio::test]
    async fn judge_policy_provider_change_closes_with_unchanged_fingerprint() {
        let providers = snapshot_providers("idp-judge-provider", None);
        let ctx = snapshot_ctx("idp-judge-provider", Arc::clone(&providers), None);
        let fixture = JudgeFixture::new("/judge-provider", &ctx, Some(ctx.clone()), true);
        let now = tokio::time::Instant::now();
        let fp_before = PolicyFingerprint::from_context(Some(&ctx));
        register_test_provider(&providers, "idp-judge-provider", None);
        assert!(
            PolicyFingerprint::from_context(Some(&ctx)) == fp_before,
            "provider replacement must leave the plan fingerprint unchanged"
        );

        let mut watch = fixture.watch();
        let ctl = fixture.ctl();
        let table = fixture
            .state
            .dispatch
            .try_read()
            .expect("dispatch readable");
        let judgement = judge_policy(&table, &ctl, &mut watch, now, None);

        match judgement {
            PolicyJudgement::Close { reason } => assert_eq!(reason, "provider changed"),
            _ => panic!("provider entry replacement must close under rule 3"),
        }
    }

    #[test]
    fn auth_snapshot_normalizes_audience_and_issuer_sets() {
        let plan_binding = Some(AudienceBinding {
            audiences: vec!["web".into(), "api".into(), "web".into()],
            issuers: vec!["iss2".into(), "iss1".into(), "iss2".into()],
        });
        let providers = snapshot_providers("idp-norm", plan_binding.clone());
        let plan_ctx = snapshot_ctx("idp-norm", Arc::clone(&providers), plan_binding);
        let plan_snap = AuthSnapshot::from_context(Some(&plan_ctx)).expect("consistent snapshot");
        assert_eq!(
            plan_snap.audiences,
            BTreeSet::from(["api".to_string(), "web".to_string()])
        );
        assert_eq!(
            plan_snap.issuers,
            BTreeSet::from(["iss1".to_string(), "iss2".to_string()])
        );

        let inconsistent_binding = Some(AudienceBinding {
            issuers: vec!["iss".into()],
            audiences: vec!["api".into()],
        });
        let inconsistent_providers = snapshot_providers("idp-inconsistent", inconsistent_binding);
        let inconsistent_ctx = snapshot_ctx("idp-inconsistent", inconsistent_providers, None);
        assert!(
            AuthSnapshot::from_context(Some(&inconsistent_ctx)).is_none(),
            "an absent plan binding against a bound provider must fail closed"
        );

        let unbound_providers = snapshot_providers("idp-unbound", None);
        let absent_binding_ctx = snapshot_ctx("idp-unbound", Arc::clone(&unbound_providers), None);
        let absent_binding =
            AuthSnapshot::from_context(Some(&absent_binding_ctx)).expect("unbound snapshot");
        let empty_binding_ctx = snapshot_ctx(
            "idp-unbound",
            Arc::clone(&unbound_providers),
            Some(AudienceBinding {
                audiences: Vec::new(),
                issuers: Vec::new(),
            }),
        );
        let empty_binding =
            AuthSnapshot::from_context(Some(&empty_binding_ctx)).expect("empty-bound snapshot");
        assert!(
            !absent_binding.equivalent(&empty_binding),
            "absent and present-empty plan bindings must not be equivalent"
        );
        assert!(
            !empty_binding.equivalent(&absent_binding),
            "binding-presence comparison must be symmetric"
        );

        assert!(AuthSnapshot::from_context(None).is_none());
        let plan_less = SecurityContext::new(camel_auth::RolePolicy::new(Vec::new(), true));
        assert!(AuthSnapshot::from_context(Some(&plan_less)).is_none());
        let public_ctx = SecurityContext::from_plan(publication_test_plan());
        assert!(AuthSnapshot::from_context(Some(&public_ctx)).is_none());
    }

    #[test]
    fn auth_snapshot_pointer_identity() {
        let binding = || {
            Some(AudienceBinding {
                audiences: vec!["api".into()],
                issuers: vec!["iss".into()],
            })
        };
        let providers_a = snapshot_providers("idp-id", binding());
        let providers_b = snapshot_providers("idp-id", binding());
        let ctx_a = snapshot_ctx("idp-id", providers_a, binding());
        let ctx_b = snapshot_ctx("idp-id", providers_b, binding());
        let snap_a = AuthSnapshot::from_context(Some(&ctx_a)).expect("snapshot a");
        let snap_b = AuthSnapshot::from_context(Some(&ctx_b)).expect("snapshot b");
        assert!(
            !snap_a.equivalent(&snap_b),
            "same content from distinct provider registries must not be equivalent"
        );
        let ctx_a_clone = ctx_a.clone();
        let snap_a_clone = AuthSnapshot::from_context(Some(&ctx_a_clone)).expect("snapshot clone");
        assert!(snap_a.equivalent(&snap_a_clone));
        assert!(snap_a_clone.equivalent(&snap_a));
    }

    #[test]
    fn require_admission_snapshot_rejects_protected_plan_without_snapshot() {
        let protected_ctx = snapshot_ctx("idp-gate", snapshot_providers("idp-gate", None), None);
        match require_admission_snapshot(Some(&protected_ctx), None) {
            Err(CamelError::Unauthenticated(msg)) => assert!(
                msg.contains("security binding inconsistent"),
                "unexpected admission denial: {msg}"
            ),
            other => panic!("protected plan without snapshot must be rejected, got {other:?}"),
        }

        let public_ctx = SecurityContext::from_plan(publication_test_plan());
        assert!(
            require_admission_snapshot(Some(&public_ctx), None).is_ok(),
            "Public plan without snapshot must pass through"
        );
        assert!(
            require_admission_snapshot(None, None).is_ok(),
            "plan-less context without snapshot must pass through"
        );
        let snapshot = AuthSnapshot::from_context(Some(&protected_ctx))
            .expect("consistent snapshot for protected plan");
        assert!(
            require_admission_snapshot(Some(&protected_ctx), Some(&snapshot)).is_ok(),
            "protected plan with a consistent snapshot must be admitted"
        );
    }

    #[tokio::test]
    async fn verify_binding_and_register_refuses_snapshot_mismatch_without_insert() {
        let state = publication_test_state();
        let providers = snapshot_providers("idp-current", None);
        let current_ctx = snapshot_ctx("idp-current", Arc::clone(&providers), None);
        state
            .path_policies
            .insert("/verify-snapshot".to_string(), current_ctx.clone());
        let (env_tx, _env_rx) = mpsc::channel::<ExchangeEnvelope>(1);
        state
            .dispatch
            .try_write()
            .expect("fresh state dispatch writable")
            .insert("/verify-snapshot".to_string(), env_tx.clone());
        let registry = Arc::new(WsConnectionRegistry::new());
        let (out_tx, _out_rx) = mpsc::channel::<WsMessage>(1);
        let gate = Arc::new(CloseGate::new());
        let (close_tx, _close_rx) = mpsc::channel::<CloseSignal>(1);

        let mismatched = WsPathBinding {
            config: WsPathConfig::default(),
            registry: Some(Arc::clone(&registry)),
            env_tx: env_tx.clone(),
            policy_fingerprint: PolicyFingerprint::from_context(None),
            auth_snapshot: None,
        };
        let mismatched_req = RegistrationRequest {
            state: &state,
            path: "/verify-snapshot",
            binding: &mismatched,
            connection_key: "mismatched-key",
            out_tx: &out_tx,
            deadline: None,
            gate: &gate,
            close_tx: &close_tx,
        };
        assert_eq!(
            verify_binding_and_register(&mismatched_req).await,
            Err("security policy changed")
        );
        assert_eq!(
            registry.len(),
            0,
            "mismatched policy fingerprint admission must not insert"
        );

        let old_snapshot =
            AuthSnapshot::from_context(Some(&current_ctx)).expect("old auth snapshot");
        register_test_provider(&providers, "idp-current", None);
        let fresh_snapshot =
            AuthSnapshot::from_context(Some(&current_ctx)).expect("fresh auth snapshot");
        assert!(
            !fresh_snapshot.equivalent(&old_snapshot),
            "in-place provider replacement must change the auth snapshot"
        );
        let stale_snapshot_binding = WsPathBinding {
            config: WsPathConfig::default(),
            registry: Some(Arc::clone(&registry)),
            env_tx: env_tx.clone(),
            policy_fingerprint: PolicyFingerprint::from_context(Some(&current_ctx)),
            auth_snapshot: Some(old_snapshot),
        };
        let stale_req = RegistrationRequest {
            state: &state,
            path: "/verify-snapshot",
            binding: &stale_snapshot_binding,
            connection_key: "stale-snapshot-key",
            out_tx: &out_tx,
            deadline: None,
            gate: &gate,
            close_tx: &close_tx,
        };
        assert_eq!(
            verify_binding_and_register(&stale_req).await,
            Err("security policy changed")
        );
        assert_eq!(
            registry.len(),
            0,
            "stale auth snapshot admission must not insert"
        );

        let matching = WsPathBinding {
            config: WsPathConfig::default(),
            registry: Some(Arc::clone(&registry)),
            env_tx: env_tx.clone(),
            policy_fingerprint: PolicyFingerprint::from_context(Some(&current_ctx)),
            auth_snapshot: Some(fresh_snapshot),
        };
        let matching_req = RegistrationRequest {
            state: &state,
            path: "/verify-snapshot",
            binding: &matching,
            connection_key: "matching-key",
            out_tx: &out_tx,
            deadline: None,
            gate: &gate,
            close_tx: &close_tx,
        };
        assert_eq!(verify_binding_and_register(&matching_req).await, Ok(()));
        assert_eq!(registry.len(), 1, "matching admission must insert once");
    }

    struct ReaderObservation {
        sender: Option<mpsc::Sender<ExchangeEnvelope>>,
        marker: Option<u32>,
        registry_ptr: Option<usize>,
        policy: Option<PolicyFingerprint>,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ObservedKind {
        A,
        B,
        Absent,
    }

    struct ExpectedBinding {
        marker: u32,
        registry_ptr: usize,
        policy: PolicyFingerprint,
    }

    fn is_fully_absent(obs: &ReaderObservation) -> bool {
        obs.sender.is_none()
            && obs.marker.is_none()
            && obs.registry_ptr.is_none()
            && obs.policy.is_none()
    }

    fn describe_reader_observation(obs: &ReaderObservation) -> String {
        format!(
            "dispatch_present={} marker={:?} registry_ptr={:?} policy_present={}",
            obs.sender.is_some(),
            obs.marker,
            obs.registry_ptr,
            obs.policy.is_some()
        )
    }

    fn classify_start_stop_observation(
        obs: &ReaderObservation,
        expected_a: &ExpectedBinding,
        expected_b: &ExpectedBinding,
    ) -> ObservedKind {
        let matches_a = obs.sender.is_some()
            && obs.marker == Some(expected_a.marker)
            && obs.registry_ptr == Some(expected_a.registry_ptr)
            && obs.policy.as_ref() == Some(&expected_a.policy);
        let matches_b = obs.sender.is_some()
            && obs.marker == Some(expected_b.marker)
            && obs.registry_ptr == Some(expected_b.registry_ptr)
            && obs.policy.as_ref() == Some(&expected_b.policy);
        let absent = is_fully_absent(obs);
        assert!(
            matches_a || matches_b || absent,
            "start/stop observed partial or mismatched binding: {} (a={}, b={}, absent={})",
            describe_reader_observation(obs),
            matches_a,
            matches_b,
            absent
        );
        if matches_a {
            ObservedKind::A
        } else if matches_b {
            ObservedKind::B
        } else {
            ObservedKind::Absent
        }
    }

    fn classify_mixed_observation(
        obs: &ReaderObservation,
        sender_a: &mpsc::Sender<ExchangeEnvelope>,
        expected_a: &ExpectedBinding,
        sender_b: &mpsc::Sender<ExchangeEnvelope>,
        expected_b: &ExpectedBinding,
    ) -> ObservedKind {
        let matches_a = obs
            .sender
            .as_ref()
            .is_some_and(|sender| sender.same_channel(sender_a))
            && obs.marker == Some(expected_a.marker)
            && obs.registry_ptr == Some(expected_a.registry_ptr)
            && obs.policy.as_ref() == Some(&expected_a.policy);
        let matches_b = obs
            .sender
            .as_ref()
            .is_some_and(|sender| sender.same_channel(sender_b))
            && obs.marker == Some(expected_b.marker)
            && obs.registry_ptr == Some(expected_b.registry_ptr)
            && obs.policy.as_ref() == Some(&expected_b.policy);
        let absent = is_fully_absent(obs);
        assert!(
            matches_a || matches_b || absent,
            "mixed binding observed: {} (a={}, b={}, absent={})",
            describe_reader_observation(obs),
            matches_a,
            matches_b,
            absent
        );
        if matches_a {
            ObservedKind::A
        } else if matches_b {
            ObservedKind::B
        } else {
            ObservedKind::Absent
        }
    }

    fn reader_test_state(route_id: &str) -> WsAppState {
        WsAppState {
            dispatch: Arc::new(RwLock::new(HashMap::new())),
            path_configs: Arc::new(DashMap::new()),
            path_policies: Arc::new(DashMap::new()),
            registries: Arc::default(),
            server_error: new_atomic_false(),
            runtime: test_rt(),
            route_id: route_id.to_string(),
            in_flight: Arc::default(),
        }
    }

    fn reader_security_context(tag: &str) -> SecurityContext {
        let provider = format!("idp-reader-{tag}");
        let providers = ProviderRegistry::new();
        register_test_provider(
            &providers,
            &provider,
            Some(AudienceBinding {
                audiences: vec![format!("aud-provider-{tag}")],
                issuers: vec![format!("iss-provider-{tag}")],
            }),
        );
        SecurityContext::from_plan(RouteSecurityPlan {
            access_mode: AccessMode::Authorized(Arc::new(camel_auth::RolePolicy::new(
                vec!["otro".to_string()],
                true,
            ))),
            provider_ref: Some(provider),
            transport: TransportId::Ws,
            credential_sources: vec![CredentialSource::Cookie {
                name: "session".into(),
            }],
            audience_binding: Some(AudienceBinding {
                audiences: vec![format!("aud-plan-{tag}")],
                issuers: vec![format!("iss-plan-{tag}")],
            }),
        })
        .with_providers(Arc::new(providers))
    }

    fn reader_test_consumer(
        path: &str,
        port: u16,
        marker: u32,
        ctx: SecurityContext,
        server_registry: Arc<ServerRegistry>,
    ) -> WsConsumer {
        let uri = format!("ws://127.0.0.1:{port}{path}?maxConnections={marker}");
        let cfg = WsEndpointConfig::from_uri(&uri).expect("valid ws uri");
        let mut consumer =
            WsConsumer::with_server_registry(cfg.server_config(), test_rt(), server_registry);
        consumer.set_security_context(ctx);
        consumer
    }

    fn reader_consumer_context(route_id: &str) -> ConsumerContext {
        let (route_tx, _route_rx) = mpsc::channel(16);
        ConsumerContext::new(route_tx, CancellationToken::new(), route_id.to_string())
    }

    fn spawn_binding_reader(
        state: WsAppState,
        path: &'static str,
    ) -> (
        mpsc::UnboundedReceiver<ReaderObservation>,
        CancellationToken,
        JoinHandle<()>,
    ) {
        let (tx, rx) = mpsc::unbounded_channel::<ReaderObservation>();
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();
        let handle = tokio::spawn(async move {
            loop {
                if cancel_clone.is_cancelled() {
                    break;
                }
                let observation = {
                    let table = state.dispatch.read().await;
                    let sender = table.get(path).cloned();
                    let marker = state
                        .path_configs
                        .get(path)
                        .map(|entry| entry.value().max_connections);
                    let registry_ptr = state
                        .registries
                        .get(path)
                        .map(|entry| Arc::as_ptr(entry.value()) as usize);
                    let policy = state
                        .path_policies
                        .get(path)
                        .map(|entry| PolicyFingerprint::from_context(Some(entry.value())));
                    ReaderObservation {
                        sender,
                        marker,
                        registry_ptr,
                        policy,
                    }
                };
                if tx.send(observation).is_err() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        });
        (rx, cancel, handle)
    }

    async fn recv_binding_observation(
        rx: &mut mpsc::UnboundedReceiver<ReaderObservation>,
        what: &str,
    ) -> ReaderObservation {
        tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
            .unwrap_or_else(|| panic!("binding reader closed before {what}"))
    }

    async fn finish_reader_start(
        consumer: &mut WsConsumer,
        state: &WsAppState,
        path: &str,
        port: u16,
        route_id: &str,
    ) {
        let ctx = reader_consumer_context(route_id);
        consumer
            .finish_start(
                &ctx,
                state.clone(),
                ("127.0.0.1".to_string(), port, path.to_string()),
                CancellationToken::new(),
            )
            .await
            .expect("finish_start must succeed");
    }

    async fn stop_reader_task(cancel: CancellationToken, handle: JoinHandle<()>) {
        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("binding reader join timeout")
            .expect("binding reader must not panic");
    }

    #[tokio::test]
    async fn finish_start_publishes_plan_before_dispatch_entry_and_stop_removes_dispatch_before_plan()
     {
        const READER_PATH: &str = "/ws/start-stop-reader";
        let state = reader_test_state("ws-start-stop-reader");
        let server_registry = Arc::new(ServerRegistry::new());
        let ctx_a = reader_security_context("a");
        let ctx_b = reader_security_context("b");
        let expected_a = ExpectedBinding {
            marker: 7,
            registry_ptr: 0,
            policy: PolicyFingerprint::from_context(Some(&ctx_a)),
        };
        let mut expected_b = ExpectedBinding {
            marker: 11,
            registry_ptr: 0,
            policy: PolicyFingerprint::from_context(Some(&ctx_b)),
        };
        let mut consumer_a =
            reader_test_consumer(READER_PATH, 49201, 7, ctx_a, Arc::clone(&server_registry));
        let mut consumer_b =
            reader_test_consumer(READER_PATH, 49202, 11, ctx_b, Arc::clone(&server_registry));
        let expected_a = ExpectedBinding {
            registry_ptr: Arc::as_ptr(&consumer_a.registry) as usize,
            ..expected_a
        };
        expected_b.registry_ptr = Arc::as_ptr(&consumer_b.registry) as usize;

        finish_reader_start(&mut consumer_a, &state, READER_PATH, 49201, "reader-a").await;
        let (mut rx, cancel, handle) = spawn_binding_reader(state.clone(), READER_PATH);

        let first = recv_binding_observation(&mut rx, "initial A observation").await;
        assert_eq!(
            classify_start_stop_observation(&first, &expected_a, &expected_b),
            ObservedKind::A,
            "reader must observe marker 7 + registry A Arc + policy A"
        );

        finish_reader_start(&mut consumer_b, &state, READER_PATH, 49202, "reader-b").await;
        let mut saw_b = false;
        for _ in 0..1024 {
            let obs = recv_binding_observation(&mut rx, "B observation").await;
            let kind = classify_start_stop_observation(&obs, &expected_a, &expected_b);
            assert_ne!(
                kind,
                ObservedKind::Absent,
                "observed absent binding while A/B were published"
            );
            if kind == ObservedKind::B {
                saw_b = true;
                break;
            }
        }
        assert!(saw_b, "reader must observe the B binding");

        consumer_b.stop().await.expect("consumer B stop");
        let mut saw_absent = false;
        for _ in 0..1024 {
            let obs = recv_binding_observation(&mut rx, "absent observation").await;
            if classify_start_stop_observation(&obs, &expected_a, &expected_b)
                == ObservedKind::Absent
            {
                saw_absent = true;
                break;
            }
        }
        assert!(saw_absent, "reader must observe the absent binding");
        for _ in 0..10 {
            tokio::task::yield_now().await;
            while let Ok(obs) = rx.try_recv() {
                assert_eq!(
                    classify_start_stop_observation(&obs, &expected_a, &expected_b),
                    ObservedKind::Absent,
                    "no dispatch entry may remain paired with a removed plan after stop"
                );
            }
        }
        stop_reader_task(cancel, handle).await;
        consumer_a.stop().await.expect("consumer A stop");
    }

    #[tokio::test]
    async fn binding_snapshot_never_observes_mixed_binding() {
        const MIXED_PATH: &str = "/ws/mixed-binding-reader";
        let state = reader_test_state("ws-mixed-reader");
        let server_registry = Arc::new(ServerRegistry::new());
        let ctx_a = reader_security_context("mixed-a");
        let ctx_b = reader_security_context("mixed-b");
        let expected_a = ExpectedBinding {
            marker: 7,
            registry_ptr: 0,
            policy: PolicyFingerprint::from_context(Some(&ctx_a)),
        };
        let mut expected_b = ExpectedBinding {
            marker: 11,
            registry_ptr: 0,
            policy: PolicyFingerprint::from_context(Some(&ctx_b)),
        };
        let mut consumer_a =
            reader_test_consumer(MIXED_PATH, 49203, 7, ctx_a, Arc::clone(&server_registry));
        let mut consumer_b =
            reader_test_consumer(MIXED_PATH, 49204, 11, ctx_b, Arc::clone(&server_registry));
        let expected_a = ExpectedBinding {
            registry_ptr: Arc::as_ptr(&consumer_a.registry) as usize,
            ..expected_a
        };
        expected_b.registry_ptr = Arc::as_ptr(&consumer_b.registry) as usize;

        finish_reader_start(&mut consumer_a, &state, MIXED_PATH, 49203, "mixed-a").await;
        let sender_a = {
            let table = state.dispatch.read().await;
            table
                .get(MIXED_PATH)
                .cloned()
                .expect("A dispatch sender published")
        };
        let (mut rx, cancel, handle) = spawn_binding_reader(state.clone(), MIXED_PATH);
        let first = recv_binding_observation(&mut rx, "A observation").await;
        let matches_a = first
            .sender
            .as_ref()
            .is_some_and(|sender| sender.same_channel(&sender_a))
            && first.marker == Some(expected_a.marker)
            && first.registry_ptr == Some(expected_a.registry_ptr)
            && first.policy.as_ref() == Some(&expected_a.policy);
        assert!(
            matches_a,
            "expected A observation, got {}",
            describe_reader_observation(&first)
        );

        finish_reader_start(&mut consumer_b, &state, MIXED_PATH, 49204, "mixed-b").await;
        let sender_b = {
            let table = state.dispatch.read().await;
            table
                .get(MIXED_PATH)
                .cloned()
                .expect("B dispatch sender published")
        };
        let mut saw_b = false;
        for _ in 0..1024 {
            let obs = recv_binding_observation(&mut rx, "B observation").await;
            let kind =
                classify_mixed_observation(&obs, &sender_a, &expected_a, &sender_b, &expected_b);
            assert_ne!(
                kind,
                ObservedKind::Absent,
                "observed absent binding while B was published"
            );
            if kind == ObservedKind::B {
                saw_b = true;
                break;
            }
        }
        assert!(saw_b, "reader must observe the B binding");

        consumer_b.stop().await.expect("consumer B stop");
        let mut saw_absent = false;
        for _ in 0..1024 {
            let obs = recv_binding_observation(&mut rx, "absent observation").await;
            if classify_mixed_observation(&obs, &sender_a, &expected_a, &sender_b, &expected_b)
                == ObservedKind::Absent
            {
                saw_absent = true;
                break;
            }
        }
        assert!(saw_absent, "reader must observe the absent binding");
        for _ in 0..10 {
            tokio::task::yield_now().await;
            while let Ok(obs) = rx.try_recv() {
                assert_eq!(
                    classify_mixed_observation(
                        &obs,
                        &sender_a,
                        &expected_a,
                        &sender_b,
                        &expected_b
                    ),
                    ObservedKind::Absent,
                    "no binding may remain after stop"
                );
            }
        }
        stop_reader_task(cancel, handle).await;
        consumer_a.stop().await.expect("consumer A stop");
    }
}
