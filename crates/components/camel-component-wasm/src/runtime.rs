use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{AsContextMut, Config, Engine, Store};
use wasmtime_wasi::WasiCtxBuilder;

use camel_api::{Body, Exchange};
use camel_component_api::{ComponentContext, RuntimeObservability};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::bindings::Plugin;
use crate::bindings::camel::plugin::types::WasmExchange;
use crate::error::WasmError;
use crate::return_stream::{DrainReceiver, spawn_return_drain, take_stream_handoff_sender};

pub struct WasmHostState {
    pub table: ResourceTable,
    pub wasi: wasmtime_wasi::WasiCtx,
    pub properties: HashMap<String, Value>,
    pub registry: Arc<dyn ComponentContext>,
    /// Observability handle threaded from the owning producer (constructor
    /// injection). Guest `camel_call`/`camel_poll` forward it to dynamically
    /// created endpoints/producers. Worlds where camel_call is
    /// capability-denied store a documented NoOp handle instead.
    pub observability: Arc<dyn RuntimeObservability>,
    pub call_depth: Arc<std::sync::atomic::AtomicUsize>,
    pub limits: wasmtime::StoreLimits,
    pub state_store: crate::state_store::StateStore,
    pub capabilities: crate::capabilities::WasmCapabilities,
}

impl wasmtime_wasi::WasiView for WasmHostState {
    fn ctx(&mut self) -> wasmtime_wasi::WasiCtxView<'_> {
        wasmtime_wasi::WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

pub struct WasmRuntime {
    engine: Engine,
    linker: Linker<WasmHostState>,
    component: Component,
    module_path: PathBuf,
    config: crate::config::WasmConfig,
    #[allow(dead_code)]
    epoch_ticker: crate::epoch::EpochTicker,
}

/// Result of [`WasmRuntime::process_streaming_exchange`].
///
/// Carries the guest's [`WasmExchange`] and an optional drain receiver
/// that, when `Some`, holds the guest-to-host streaming return channel
/// that the caller must re-attach as the output [`Body::Stream`].
pub struct StreamingResult {
    pub exchange: WasmExchange,
    pub(crate) drain_rx: Option<DrainReceiver>,
    pub(crate) metadata: camel_api::StreamMetadata,
}

impl WasmRuntime {
    pub async fn new(
        module_path: impl AsRef<Path>,
        wasm_config: crate::config::WasmConfig,
    ) -> Result<Self, WasmError> {
        let module_path = module_path.as_ref().to_path_buf();

        let mut config = Config::new();
        config.wasm_component_model(true);
        config.epoch_interruption(true);
        config.concurrency_support(true);

        let engine =
            Engine::new(&config).map_err(|e| WasmError::CompilationFailed(e.to_string()))?;

        // Existence check first (preserve ModuleNotFound error variant)
        if !module_path.exists() {
            return Err(WasmError::ModuleNotFound(format!(
                "Failed to load WASM module {}: not found",
                module_path.display()
            )));
        }

        // Size cap: reject oversized modules before compilation (R4-H3)
        crate::config::validate_wasm_size(&module_path, wasm_config.max_wasm_size_bytes)
            .map_err(WasmError::CompilationFailed)?;

        let component = Component::from_file(&engine, &module_path).map_err(|e| {
            // File exists and size is OK — compilation error is genuine
            WasmError::CompilationFailed(format!(
                "Failed to load WASM module {}: {}",
                module_path.display(),
                e
            ))
        })?;

        let mut linker: Linker<WasmHostState> = Linker::new(&engine);

        crate::wasi_surface::register_command_adapter_wasi(&mut linker)
            .map_err(|e| WasmError::CompilationFailed(e.to_string()))?;

        crate::host_functions::add_to_linker(&mut linker)
            .map_err(|e| WasmError::CompilationFailed(e.to_string()))?;

        let epoch_ticker =
            crate::epoch::EpochTicker::start(engine.clone(), wasm_config.epoch_interval());

        Ok(Self {
            engine,
            linker,
            component,
            module_path,
            config: wasm_config,
            epoch_ticker,
        })
    }

    /// Construct a fresh `WasmHostState` for one guest invocation.
    ///
    /// Always uses `wasmtime::StoreLimitsBuilder::new()` which seeds wasmtime
    /// defaults (4 GiB memory, 10_000 instances, 10_000 tables). `max_memory_bytes`
    /// of `0` omits the `.memory_size()` call, leaving the 4 GiB default in place.
    /// Positive values apply the cap. `max_instances` / `max_tables` / `max_table_elements`
    /// are always applied regardless of `max_memory_bytes` (R4-L5 fix).
    ///
    /// `max_instances` / `max_tables` set the per-store caps on core instances
    /// and tables (wasmtime default: 10_000 each). `max_table_elements` caps
    /// table elements; `None` leaves it unlimited (wasmtime default).
    #[allow(clippy::too_many_arguments)] // 3 new R4-L5 caps + existing 5
    pub fn create_host_state(
        registry: Arc<dyn ComponentContext>,
        observability: Arc<dyn RuntimeObservability>,
        properties: HashMap<String, Value>,
        state_store: crate::state_store::StateStore,
        max_memory_bytes: u64,
        max_instances: usize,
        max_tables: usize,
        max_table_elements: Option<usize>,
        capabilities: crate::capabilities::WasmCapabilities,
    ) -> WasmHostState {
        let mut builder = wasmtime::StoreLimitsBuilder::new();
        if max_memory_bytes > 0 {
            builder = builder.memory_size(max_memory_bytes as usize);
        }
        builder = builder.instances(max_instances);
        builder = builder.tables(max_tables);
        if let Some(te) = max_table_elements {
            builder = builder.table_elements(te);
        }
        let limits = builder.build();
        WasmHostState {
            table: ResourceTable::new(),
            wasi: WasiCtxBuilder::new().build(),
            properties,
            registry,
            observability,
            call_depth: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            limits,
            state_store,
            capabilities,
        }
    }

    /// Classify a wasmtime error into a structured WasmError.
    ///
    /// Downcasts to `wasmtime::Trap` first — if successful, routes to
    /// Timeout/OutOfMemory/Trap variants. Otherwise falls back to GuestPanic.
    fn classify_error(&self, e: wasmtime::Error) -> WasmError {
        self.config.classify_error(&self.module_path, e)
    }

    pub async fn call_init_once(
        &self,
        registry: Arc<dyn ComponentContext>,
        observability: Arc<dyn RuntimeObservability>,
        properties: HashMap<String, Value>,
        state_store: crate::state_store::StateStore,
    ) -> Result<(), WasmError> {
        let host_state = Self::create_host_state(
            registry,
            observability,
            properties,
            state_store,
            self.config.max_memory_bytes,
            self.config.max_instances,
            self.config.max_tables,
            self.config.max_table_elements,
            crate::capabilities::WasmCapabilities::from_scheme_list(
                &self.config.allow_call_schemes,
            ),
        );
        let mut store = Store::new(&self.engine, host_state);
        store.limiter(|state| &mut state.limits);
        store.set_epoch_deadline(self.config.epoch_deadline());

        let plugin = Plugin::instantiate_async(&mut store, &self.component, &self.linker)
            .await
            .map_err(|e| WasmError::InstantiationFailed(e.to_string()))?;

        // The async-with-trappable WIT shape produces a 2-layer Result:
        //   run_concurrent Result<inner, wasmtime::Error>     (outer)
        //   trappable     Result<Result<(), String>, wasmtime::Error>  (inner)
        // Both layers carry wasmtime::Error — use peel_concurrent to map
        // each to WasmError uniformly.
        let result: Result<(), String> = crate::error::peel_concurrent(
            store
                .as_context_mut()
                .run_concurrent(async |accessor| plugin.call_init(accessor).await)
                .await,
            |e| self.classify_error(e),
            |e| self.classify_error(e),
        )?;

        if let Err(e) = result {
            tracing::debug!(
                "WASM init() returned error (optional hook): {} — {}",
                self.module_path.display(),
                e
            );
        }
        Ok(())
    }

    pub async fn call_process(
        &self,
        registry: Arc<dyn ComponentContext>,
        observability: Arc<dyn RuntimeObservability>,
        properties: HashMap<String, Value>,
        state_store: crate::state_store::StateStore,
        exchange: WasmExchange,
    ) -> Result<WasmExchange, WasmError> {
        let host_state = Self::create_host_state(
            registry,
            observability,
            properties,
            state_store,
            self.config.max_memory_bytes,
            self.config.max_instances,
            self.config.max_tables,
            self.config.max_table_elements,
            crate::capabilities::WasmCapabilities::from_scheme_list(
                &self.config.allow_call_schemes,
            ),
        );
        let mut store = Store::new(&self.engine, host_state);
        store.limiter(|state| &mut state.limits);
        store.set_epoch_deadline(self.config.epoch_deadline());

        let plugin = Plugin::instantiate_async(&mut store, &self.component, &self.linker)
            .await
            .map_err(|e| WasmError::InstantiationFailed(e.to_string()))?;

        // 2-layer peel — outer (run_concurrent) and middle (trappable) both
        // carry wasmtime::Error, mapped via the same classify_error closure.
        // The innermost plugin::WasmError is left as-is and remapped below
        // to the canonical WasmError variants.
        let result: Result<WasmExchange, crate::bindings::camel::plugin::types::WasmError> =
            crate::error::peel_concurrent(
                store
                    .as_context_mut()
                    .run_concurrent(async |accessor| plugin.call_process(accessor, exchange).await)
                    .await,
                |e| self.classify_error(e),
                |e| self.classify_error(e),
            )?;

        result.map_err(crate::error::map_plugin_error)
    }

    /// Process an [`Exchange`] through the WASM guest with streaming-body
    /// support and a no-progress watchdog.
    ///
    /// Unlike [`call_process`](Self::call_process), which takes a fully
    /// materialised [`WasmExchange`], this accepts a host [`Exchange`] and
    /// handles a `Body::Stream` input specially:
    ///
    /// 1. The byte stream is drained out of the `Arc<Mutex<Option<BoxStream>>>`
    ///    **before** `run_concurrent` — that mutex is `tokio::sync::Mutex`,
    ///    which cannot be locked from the concurrent runtime thread.
    /// 2. Inside `run_concurrent`, the stream is re-attached as a
    ///    guest-readable `stream<u8>` via
    ///    `crate::stream_bridge::assemble_stream_body`.
    ///
    /// A **no-progress watchdog** wraps the invocation: if no stream chunk is
    /// shipped within `no_progress_timeout`, the call fails with a timeout.
    /// Progress is signalled by a [`Notify`] shared with
    /// `crate::stream_bridge::BoxStreamProducer`, which pings it per shipped
    /// chunk. `cancel` is forwarded to the producer (host-side cancellation
    /// ends the stream promptly); `max_bytes` caps total bytes before an
    /// overflow error.
    ///
    /// On success returns the guest's [`WasmExchange`] (same shape as
    /// `call_process`) so callers can apply [`crate::serde_bridge::wasm_to_exchange`].
    ///
    /// **Spawn + rendezvous (Task 6):** the Store+Plugin+permit move into a
    /// spawned drain task. A oneshot hands the exchange out fast (right after
    /// the guest returns, before the drain completes). The drain task races
    /// the drain against `receiver_gone.notified()` (cancel-on-drop, spec §5)
    /// and wraps the long-lived `run_concurrent` with `drive_with_drain_watchdog`.
    #[allow(clippy::too_many_arguments)] // mirrors call_process + 3 streaming knobs
    pub async fn process_streaming_exchange(
        &self,
        registry: Arc<dyn ComponentContext>,
        observability: Arc<dyn RuntimeObservability>,
        properties: HashMap<String, Value>,
        state_store: crate::state_store::StateStore,
        exchange: Exchange,
        pending_permit: tokio::sync::OwnedSemaphorePermit,
        cancel: CancellationToken,
        max_bytes: u64,
        no_progress_timeout: Duration,
    ) -> Result<StreamingResult, WasmError> {
        let host_state = Self::create_host_state(
            registry,
            observability,
            properties,
            state_store,
            self.config.max_memory_bytes,
            self.config.max_instances,
            self.config.max_tables,
            self.config.max_table_elements,
            crate::capabilities::WasmCapabilities::from_scheme_list(
                &self.config.allow_call_schemes,
            ),
        );
        let mut store = Store::new(&self.engine, host_state);
        store.limiter(|state| &mut state.limits);
        store.set_epoch_deadline(self.config.epoch_deadline());

        let plugin = Plugin::instantiate_async(&mut store, &self.component, &self.linker)
            .await
            .map_err(|e| WasmError::InstantiationFailed(e.to_string()))?;

        // Take the body out of the exchange so any stream can be extracted
        // before run_concurrent. Non-stream bodies are restored for the
        // closure to route through exchange_to_wasm (→ body_to_wasm), exactly
        // like call_process.
        let mut exchange = exchange;
        let taken_body = std::mem::replace(&mut exchange.input.body, Body::Empty);
        let mut stream_parts = match taken_body {
            Body::Stream(stream_body) => {
                let (stream, metadata) =
                    crate::stream_bridge::extract_stream_body(stream_body).await;
                Some((stream, metadata))
            }
            other => {
                exchange.input.body = other;
                None
            }
        };

        // Rendezvous: fires (exchange, drain_rx) out of the spawned task as soon
        // as the guest returns; the task keeps draining afterward (F1).
        // Carries `Result` so errors can propagate through the handoff too (not just
        // success path).
        // NEW-B: classify_error is `&self`; the spawned task can't borrow &self.
        // Capture BOTH config + module_path (runtime.rs:143 → config.rs:161):
        let classify_config = self.config.clone(); // WasmConfig: Clone
        let classify_module_path = self.module_path.clone(); // PathBuf → Clone

        let invoke_stall_timeout = stream_parts
            .as_ref()
            .map(|_| Duration::from_secs(self.config.timeout_secs));

        let (exchange_out, drain_rx, metadata) = spawn_return_drain(
            Some(pending_permit),
            cancel,
            no_progress_timeout,
            invoke_stall_timeout,
            None, // drain_completion_notify: production plugin path doesn't install it
            // Plugin make_drive closure — mirrors bean.rs (keep in sync; the shared
            // spawn_return_drain scaffold is identical, only the binding differs).
            move |handoff_shared, dtx, drx, drain_started, coord| async move {
                // NEW-7: convert the camel_api Exchange → binding WasmExchange (mirrors
                // runtime.rs:330-336). For non-stream inputs, we can convert now.
                // For stream inputs, the conversion happens inside run_concurrent
                // (needs the &Accessor to assemble the stream body).
                let wx = crate::serde_bridge::exchange_to_wasm(&exchange)
                    .expect("exchange_to_wasm for stream-return path"); // allow-unwrap

                let handoff_drive = handoff_shared.clone();

                let result: Result<(), WasmError> = async {
                    let nested = store
                        .as_context_mut()
                        .run_concurrent(async |accessor| -> Result<(), WasmError> {
                            // The trap context the pre-change path attached to every
                            // wasmtime error inside this block.
                            let trap_ctx = |e: wasmtime::Error| {
                                WasmError::GuestPanic(format!("plugin process trapped: {e}"))
                            };
                            let wasm_exchange = if let Some((stream_opt, metadata)) = stream_parts.take()
                            {
                                let body = match stream_opt {
                                    Some(stream) => crate::stream_bridge::assemble_stream_body(
                                        accessor,
                                        stream,
                                        &metadata,
                                        coord.cancel.clone(),
                                        max_bytes,
                                        coord.progress.clone(),
                                    )
                                    .map_err(trap_ctx)?,
                                    None => {
                                        return Err(WasmError::GuestPanic(
                                            "plugin process trapped: wasm: stream body already \
                                             consumed before guest invocation"
                                                .into(),
                                        ));
                                    }
                                };
                                crate::serde_bridge::exchange_to_wasm_with_body(&exchange, body)
                                    .map_err(|e| {
                                        WasmError::GuestPanic(format!("plugin process trapped: {e}"))
                                    })?
                            } else {
                                wx
                            };
                            let wasm_exchange_result = plugin
                                .call_process(accessor, wasm_exchange)
                                .await
                                .map_err(trap_ctx)?;
                            let mut wasm_exchange = match wasm_exchange_result {
                                Ok(exchange) => exchange,
                                // Keep the WIT error class instead of erasing it into
                                // a wasmtime error string: a domain payload must reach
                                // `WasmError::Domain` → `CamelError::Business`. Every
                                // other case keeps this path's historical GuestPanic.
                                Err(e) => {
                                    return Err(crate::error::map_plugin_guest_error(e));
                                }
                            };
                            use crate::return_stream::StreamReturnable;
                            match wasm_exchange.take_stream() {
                                Some((reader, terminal_future, guest_metadata)) => {
                                    drain_started.notify_one();
                                    if let Some(tx) = take_stream_handoff_sender(&handoff_drive) {
                                        let _ = tx.send(Ok((wasm_exchange, Some(crate::return_stream::DrainReceiver { rx: drx, terminal: coord.terminal_slot.clone() }), guest_metadata))); // drx moves out (F1)
                                    }
                                    // Cancel-on-drop select! (F2, spec §5): race drain against
                                    // receiver_gone (ChannelConsumer fires it on poll_reserve Err).
                                    tokio::select! {
                                        _ = crate::return_stream::drain_guest_stream(
                                            accessor, reader, terminal_future, dtx,
                                            coord.clone(),
                                        ) => {}
                                        _ = coord.receiver_gone.notified() => { coord.cancel.cancel(); }
                                    }
                                }
                                None => {
                                    if let Some(tx) = take_stream_handoff_sender(&handoff_drive) {
                                        let _ = tx.send(Ok((wasm_exchange, None, camel_api::StreamMetadata::default())));
                                    }
                                    drop(drx);
                                    drop(dtx); // unused channel
                                }
                            }
                            Ok(())
                        })
                        .await;
                    // NEW-A: peel_concurrent takes 3 args (error.rs:221) — nested result +
                    // map_outer (wasmtime::Error → WasmError via hoisted classify_error) +
                    // map_inner (already a crate WasmError; the guest WIT error was
                    // mapped inside the block, keeping `domain-error` intact).
                    crate::error::peel_concurrent(
                        nested,
                        |e| {
                            crate::config::classify_error(&classify_config, &classify_module_path, e)
                        },
                        |e| e,
                    )
                }
                .await;

                // If the inner async returned an error AND we haven't sent through handoff yet,
                // send the error now.
                match &result {
                    Ok(()) => {}
                    Err(e) => {
                        if let Some(tx) = take_stream_handoff_sender(&handoff_drive) {
                            let _ = tx.send(Err(e.clone()));
                        }
                    }
                }
                result
            },
        )
        .await?;

        Ok(StreamingResult {
            exchange: exchange_out,
            drain_rx,
            metadata,
        })
    }

    /// Phase-aware watchdog:
    /// - Phase 1 (invoke): waits for `drain_started` or completion. If
    ///   `invoke_stall_timeout` is `Some`, arms a progress watchdog bound by
    ///   that duration (used when the guest has streaming input — catches
    ///   upstream stalls that epoch can't reach). `None` = unguarded.
    /// - Phase 2 (drain): always arms the progress watchdog with
    ///   `drain_timeout`.
    pub(crate) async fn drive_with_drain_watchdog<F, T>(
        run_fut: F,
        progress_notify: &Notify,
        drain_started: &Notify,
        drain_timeout: Duration,
        invoke_stall_timeout: Option<Duration>,
    ) -> Result<T, WasmError>
    where
        F: Future<Output = Result<T, WasmError>>,
    {
        let mut run_fut = std::pin::pin!(run_fut);
        // ── Phase 1: invoke ──
        match invoke_stall_timeout {
            None => tokio::select! {
                r = &mut run_fut => return r,
                _ = drain_started.notified() => {}
            },
            Some(t) => loop {
                tokio::select! {
                    r = &mut run_fut => return r,
                    _ = drain_started.notified() => break,
                    _ = progress_notify.notified() => continue,
                    _ = tokio::time::sleep(t) => {
                        return Err(WasmError::GuestPanic(
                            "wasm: invoke stalled — no input progress \
                             (upstream stalled or guest deadlocked)".into(),
                        ));
                    }
                }
            },
        }
        // ── Phase 2: drain ──
        loop {
            tokio::select! {
                r = &mut run_fut => return r,
                _ = progress_notify.notified() => continue,
                _ = tokio::time::sleep(drain_timeout) => {
                    return Err(WasmError::GuestPanic(
                        "wasm: no-progress timeout (stream stalled)".into(),
                    ));
                }
            }
        }
    }

    pub fn module_path(&self) -> &Path {
        &self.module_path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wasm_host_state_creation() {
        let registry = Arc::new(camel_component_api::NoOpComponentContext);
        let props = HashMap::new();
        let state = WasmHostState {
            table: ResourceTable::new(),
            wasi: WasiCtxBuilder::new().build(),
            properties: props,
            registry,
            observability: Arc::new(camel_component_api::test_support::NoopRuntimeObservability),
            call_depth: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            limits: wasmtime::StoreLimits::default(),
            state_store: crate::state_store::StateStore::new(),
            capabilities: crate::capabilities::WasmCapabilities::default(),
        };
        assert!(state.properties.is_empty());
        assert_eq!(
            state.call_depth.load(std::sync::atomic::Ordering::Relaxed),
            0
        );
    }

    #[test]
    fn create_host_state_with_zero_memory_falls_back_to_default() {
        // Defensive: passing 0 must not produce a StoreLimits that blocks all
        // memory growth — it should fall back to wasmtime's default.
        let registry = Arc::new(camel_component_api::NoOpComponentContext);
        let host_state = WasmRuntime::create_host_state(
            registry,
            Arc::new(camel_component_api::test_support::NoopRuntimeObservability),
            HashMap::new(),
            crate::state_store::StateStore::new(),
            0,
            10_000,
            10_000,
            None,
            crate::capabilities::WasmCapabilities::default(),
        );
        let _ = host_state; // smoke test: constructor tolerates 0
    }

    #[tokio::test]
    async fn create_host_state_zero_memory_still_applies_instance_caps() {
        // Regression test for the R4-L5 fix: when max_memory_bytes=0, the old
        // code path called StoreLimits::default() which dropped all non-memory
        // caps (instances/tables/table_elements). The new builder path applies
        // them unconditionally.
        //
        // Behavioral proof: max_instances=1 with max_memory_bytes=0. Creating a
        // second core instance must fail.
        let wat = r#"
        (module
          (func (export "dummy"))
        )
        "#;
        let mut config = wasmtime::Config::new();
        config.wasm_component_model(true);
        let engine = Engine::new(&config).unwrap();
        let module = wasmtime::Module::new(&engine, wat).expect("compile wat");

        let registry = Arc::new(camel_component_api::NoOpComponentContext);
        let host_state = WasmRuntime::create_host_state(
            registry,
            Arc::new(camel_component_api::test_support::NoopRuntimeObservability),
            HashMap::new(),
            crate::state_store::StateStore::new(),
            0, // max_memory_bytes = 0 (no memory cap)
            1, // max_instances = 1 (tiny cap — must be applied!)
            1, // max_tables = 1
            None,
            crate::capabilities::WasmCapabilities::default(),
        );
        let mut store = Store::new(&engine, host_state);
        store.limiter(|state| &mut state.limits);

        // First instance fits within cap=1
        let _inst = wasmtime::Instance::new_async(&mut store, &module, &[])
            .await
            .expect("first instance must succeed");

        // Second instance would exceed cap=1 — must be rejected
        let err = wasmtime::Instance::new_async(&mut store, &module, &[])
            .await
            .expect_err("second instance must be rejected by instance cap");
        let msg = err.to_string();
        assert!(
            msg.contains("instance") || msg.contains("limit"),
            "error must reference instance limit: {msg}"
        );
    }

    // Per-plugin-type coverage: this test runs at the shared `create_host_state`
    // layer, so its enforcement guarantee applies to every plugin type (Processor,
    // Bean, AuthorizationPolicy, SecurityPolicy) — they all call this function.
    #[tokio::test]
    async fn memory_growth_rejected_past_configured_cap() {
        // Behavioral test for acceptance criterion #4: max_memory_bytes is
        // *actually enforced*. Builds a tiny core-wasm module that exports a
        // `grow` function calling `memory.grow(64)` (requesting ~4 MiB) against
        // a host state with a 64 KiB cap. The grow call must return -1.
        //
        // We use a core (non-component) module here because the limiter is
        // applied at the wasmtime::Store level — the same store that components
        // use — so core wasm exercises the same enforcement path without the
        // boilerplate of synthesizing a full component.
        let wat = r#"
        (module
          (memory $mem (export "memory") 1)
          (func (export "grow") (param i32) (result i32)
            local.get 0
            memory.grow $mem)
        )
    "#;

        let config = wasmtime::Config::new();
        let engine = Engine::new(&config).unwrap();
        let module = wasmtime::Module::new(&engine, wat).expect("compile wat");

        let registry = Arc::new(camel_component_api::NoOpComponentContext);
        let host_state = WasmRuntime::create_host_state(
            registry,
            Arc::new(camel_component_api::test_support::NoopRuntimeObservability),
            HashMap::new(),
            crate::state_store::StateStore::new(),
            64 * 1024, // 64 KiB cap
            10_000,
            10_000,
            None,
            crate::capabilities::WasmCapabilities::default(),
        );
        let mut store = Store::new(&engine, host_state);
        store.limiter(|state| &mut state.limits);

        let instance = wasmtime::Instance::new_async(&mut store, &module, &[])
            .await
            .expect("instantiate");
        let grow = instance
            .get_typed_func::<i32, i32>(&mut store, "grow")
            .expect("get grow export");

        // memory.grow(64) requests 64 pages = 4 MiB, far above the 64 KiB cap.
        // The limiter must refuse it; memory.grow returns -1 on rejection.
        let result = grow.call_async(&mut store, 64).await.expect("grow call");
        assert_eq!(
            result, -1,
            "memory.grow must return -1 when the cap (64 KiB) would be exceeded"
        );
    }

    #[tokio::test]
    async fn memory_growth_allowed_under_cap() {
        // Companion to the above: a growth request that stays under the cap
        // must succeed. Guards against the limiter being accidentally
        // over-restrictive.
        let wat = r#"
        (module
          (memory $mem (export "memory") 1)
          (func (export "grow") (param i32) (result i32)
            local.get 0
            memory.grow $mem)
        )
    "#;

        let config = wasmtime::Config::new();
        let engine = Engine::new(&config).unwrap();
        let module = wasmtime::Module::new(&engine, wat).expect("compile wat");

        let registry = Arc::new(camel_component_api::NoOpComponentContext);
        // Cap = 1 page initial + 1 page growable = 2 pages = 128 KiB.
        let host_state = WasmRuntime::create_host_state(
            registry,
            Arc::new(camel_component_api::test_support::NoopRuntimeObservability),
            HashMap::new(),
            crate::state_store::StateStore::new(),
            128 * 1024,
            10_000,
            10_000,
            None,
            crate::capabilities::WasmCapabilities::default(),
        );
        let mut store = Store::new(&engine, host_state);
        store.limiter(|state| &mut state.limits);

        let instance = wasmtime::Instance::new_async(&mut store, &module, &[])
            .await
            .expect("instantiate");
        let grow = instance
            .get_typed_func::<i32, i32>(&mut store, "grow")
            .expect("get grow export");

        // memory.grow(1) requests 1 page = 64 KiB. With a 128 KiB cap and
        // 1 page initial, the growable budget is 64 KiB (one page). Must succeed
        // and return the previous page count (1, since initial is 1 page).
        let result = grow.call_async(&mut store, 1).await.expect("grow call");
        assert_eq!(result, 1, "memory.grow of 1 page under cap must succeed");
    }

    #[test]
    fn test_host_state_has_limits_field() {
        let registry = Arc::new(camel_component_api::NoOpComponentContext);
        let state = WasmRuntime::create_host_state(
            registry,
            Arc::new(camel_component_api::test_support::NoopRuntimeObservability),
            HashMap::new(),
            crate::state_store::StateStore::new(),
            0,
            10_000,
            10_000,
            None,
            crate::capabilities::WasmCapabilities::default(),
        );
        let _limits: &wasmtime::StoreLimits = &state.limits;
    }

    #[test]
    fn test_epoch_deadline_set_on_store() {
        let mut config = wasmtime::Config::new();
        config.epoch_interruption(true);
        config.wasm_component_model(true);
        let engine = Engine::new(&config).unwrap();
        let registry = Arc::new(camel_component_api::NoOpComponentContext);
        let host_state = WasmRuntime::create_host_state(
            registry,
            Arc::new(camel_component_api::test_support::NoopRuntimeObservability),
            HashMap::new(),
            crate::state_store::StateStore::new(),
            0,
            10_000,
            10_000,
            None,
            crate::capabilities::WasmCapabilities::default(),
        );
        let mut store = Store::new(&engine, host_state);
        store.set_epoch_deadline(500);
        // NOTE: wasmtime v31 does not expose `get_epoch_deadline()` on Store,
        // so we cannot assert the value was set. This test verifies the API
        // compiles and does not panic at runtime. The actual deadline enforcement
        // is validated indirectly by the epoch_interruption integration tests.
    }

    #[test]
    fn test_store_limiter_uses_host_state_limits() {
        let mut config = wasmtime::Config::new();
        config.epoch_interruption(true);
        config.wasm_component_model(true);
        let engine = Engine::new(&config).unwrap();
        let registry = Arc::new(camel_component_api::NoOpComponentContext);
        let host_state = WasmRuntime::create_host_state(
            registry,
            Arc::new(camel_component_api::test_support::NoopRuntimeObservability),
            HashMap::new(),
            crate::state_store::StateStore::new(),
            1024, // 1 KiB cap; threaded through create_host_state
            10_000,
            10_000,
            None,
            crate::capabilities::WasmCapabilities::default(),
        );
        let mut store = Store::new(&engine, host_state);
        store.limiter(|state| &mut state.limits);
        // Verifies store.limiter accepts WasmHostState::limits after the new
        // create_host_state wires the memory cap through StoreLimitsBuilder.
    }

    #[test]
    fn store_limits_default_no_table_elements_cap() {
        // When max_table_elements=None, the builder does NOT call
        // .table_elements() — wasmtime unlimited default preserved.
        // instances/tables at 10_000 (wasmtime defaults).
        let registry = Arc::new(camel_component_api::NoOpComponentContext);
        let state = WasmRuntime::create_host_state(
            registry,
            Arc::new(camel_component_api::test_support::NoopRuntimeObservability),
            HashMap::new(),
            crate::state_store::StateStore::new(),
            50 * 1024 * 1024, // 50 MiB — exercises the builder path
            10_000,
            10_000,
            None,
            crate::capabilities::WasmCapabilities::default(),
        );
        // state.limits exists and did not panic — builder accepted defaults.
        let _limits: &wasmtime::StoreLimits = &state.limits;
    }

    #[test]
    fn store_limits_custom_table_elements_cap() {
        // When max_table_elements=Some(n), the builder calls .table_elements(n).
        let registry = Arc::new(camel_component_api::NoOpComponentContext);
        let state = WasmRuntime::create_host_state(
            registry,
            Arc::new(camel_component_api::test_support::NoopRuntimeObservability),
            HashMap::new(),
            crate::state_store::StateStore::new(),
            50 * 1024 * 1024,
            100,
            50,
            Some(200),
            crate::capabilities::WasmCapabilities::default(),
        );
        let _limits: &wasmtime::StoreLimits = &state.limits;
    }

    // ── Non-stream passthrough (M2) ────────────────────────────────────
    //
    // Drives exchange_to_wasm_with_body on the path that process_streaming_exchange
    // uses for non-stream bodies — proves the Body::Text path is equivalent
    // to what call_process would produce.

    #[test]
    fn test_exchange_to_wasm_with_body_text_passthrough() {
        let msg = camel_api::Message::new("hello-world");
        let exchange = camel_api::Exchange::new(msg);

        let wasm = crate::serde_bridge::exchange_to_wasm_with_body(
            &exchange,
            crate::bindings::camel::plugin::types::WasmBody::Text("hello-world".into()),
        )
        .expect("exchange_to_wasm_with_body must succeed");

        assert!(
            matches!(
                wasm.input.body,
                crate::bindings::camel::plugin::types::WasmBody::Text(ref s)
                if s == "hello-world"
            ),
            "non-stream passthrough must preserve Text body"
        );
    }

    #[tokio::test]
    async fn timeout_kills_infinite_loop_guest() {
        // Behavioral test for the timeout half of the safety net:
        // a guest that loops forever must be killed by epoch interruption
        // within a bounded time of the configured deadline.
        //
        // This test is the runtime-level proof of acceptance criterion #5
        // ("timeout_secs honoured end-to-end"). All plugin types (Processor,
        // Bean, AuthorizationPolicy, SecurityPolicy) share the same
        // `create_host_state` + `set_epoch_deadline` mechanism, so proving
        // it once at the runtime level covers every plugin type.
        //
        // Per-plugin-type coverage: this test runs at the shared
        // `create_host_state` + `set_epoch_deadline` layer, so its enforcement
        // guarantee applies to every plugin type (Processor, Bean,
        // AuthorizationPolicy, SecurityPolicy) — they all call `create_host_state`
        // and `store.set_epoch_deadline(...)`.
        let wat = r#"
        (module
          (func (export "loop_forever")
            loop
              br 0
            end
          )
        )
        "#;

        let mut config = wasmtime::Config::new();
        config.epoch_interruption(true);
        let engine = Engine::new(&config).unwrap();
        let module = wasmtime::Module::new(&engine, wat).expect("compile wat");

        let registry = Arc::new(camel_component_api::NoOpComponentContext);
        let host_state = WasmRuntime::create_host_state(
            registry,
            Arc::new(camel_component_api::test_support::NoopRuntimeObservability),
            HashMap::new(),
            crate::state_store::StateStore::new(),
            0, // no memory cap — this test is about timeout, not memory
            10_000,
            10_000,
            None,
            crate::capabilities::WasmCapabilities::default(),
        );
        let mut store = Store::new(&engine, host_state);
        // Very short deadline: 1 epoch tick. With a 10ms tick interval, this
        // means the call must be interrupted within ~20ms (one tick + deadline).
        store.set_epoch_deadline(1);

        // Spawn the epoch ticker on a dedicated OS thread. This mirrors the
        // production EpochTicker::start wiring (also a dedicated OS thread,
        // see epoch.rs) — a tokio::spawn ticker would be queued behind
        // call_async on a single-worker runtime and never get polled, so the
        // epoch deadline would never fire. A std::thread is scheduled by the
        // kernel and increments the epoch regardless of tokio's cooperation.
        // The shutdown flag lets us stop the thread as soon as the assertion
        // succeeds, instead of letting it run for the full ~2s budget.
        use std::sync::atomic::{AtomicBool, Ordering};
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_clone = shutdown.clone();
        let engine_clone = engine.clone();
        let ticker = std::thread::spawn(move || {
            while !shutdown_clone.load(Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(10));
                engine_clone.increment_epoch();
            }
        });

        let instance = wasmtime::Instance::new_async(&mut store, &module, &[])
            .await
            .expect("instantiate");
        let func = instance
            .get_typed_func::<(), ()>(&mut store, "loop_forever")
            .expect("get loop_forever export");

        let start = std::time::Instant::now();
        let result = func.call_async(&mut store, ()).await;
        let elapsed = start.elapsed();

        // Stop the ticker thread before asserting — keeps the test tidy and
        // prevents the thread from outliving the test by ~2 seconds.
        shutdown.store(true, Ordering::SeqCst);
        ticker.join().expect("ticker thread to exit cleanly");

        assert!(
            result.is_err(),
            "infinite loop must be killed by epoch interruption"
        );
        // Loose upper bound: must interrupt within 2 seconds even on slow CI.
        // A typical run is ~20ms.
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "timeout must trigger quickly, took {:?}",
            elapsed
        );
    }

    // ── drive_with_drain_watchdog ─────────────────────────────────────

    #[tokio::test]
    async fn drain_watchdog_trips_on_stalled_drain() {
        let progress = Arc::new(Notify::new());
        let drain_started = Arc::new(Notify::new());
        let ds = drain_started.clone();
        let drive = async move {
            ds.notify_one();
            std::future::pending::<()>().await;
            Ok::<(), WasmError>(())
        };
        let result = WasmRuntime::drive_with_drain_watchdog(
            drive,
            &progress,
            &drain_started,
            Duration::from_millis(50),
            None,
        )
        .await;
        assert!(matches!(result, Err(WasmError::GuestPanic(_))));
    }

    #[tokio::test(start_paused = true)]
    async fn drain_watchdog_passes_when_chunks_flow() {
        // start_paused determinism: the 10 ms pings and the 50 ms drain
        // timeout are ordering inputs on the virtual clock, so the pass
        // does not depend on scheduler margins.
        let progress = Arc::new(Notify::new());
        let drain_started = Arc::new(Notify::new());
        let p = progress.clone();
        let ds = drain_started.clone();
        let drive = async move {
            ds.notify_one();
            for _ in 0..5 {
                p.notify_one();
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Ok::<(), WasmError>(())
        };
        let result = WasmRuntime::drive_with_drain_watchdog(
            drive,
            &progress,
            &drain_started,
            Duration::from_millis(50),
            None,
        )
        .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn drain_watchdog_completes_without_drain_signal() {
        let progress = Arc::new(Notify::new());
        let drain_started = Arc::new(Notify::new());
        let drive = async { Ok::<i32, WasmError>(42) };
        let result = WasmRuntime::drive_with_drain_watchdog(
            drive,
            &progress,
            &drain_started,
            Duration::from_millis(50),
            None,
        )
        .await;
        assert_eq!(result.unwrap(), 42);
    }

    #[tokio::test]
    async fn drain_watchdog_passes_through_guest_error() {
        let progress = Arc::new(Notify::new());
        let drain_started = Arc::new(Notify::new());
        let ds = drain_started.clone();
        let drive = async move {
            ds.notify_one();
            Err::<(), WasmError>(WasmError::GuestPanic("boom".into()))
        };
        let result = WasmRuntime::drive_with_drain_watchdog(
            drive,
            &progress,
            &drain_started,
            Duration::from_secs(60),
            None,
        )
        .await;
        let err = result.expect_err("guest error must propagate");
        assert!(err.to_string().contains("boom"));
    }

    #[tokio::test]
    async fn cancel_completes_drive_select_without_hang() {
        let progress = Arc::new(Notify::new());
        let drain_started = Arc::new(Notify::new());
        let cancel = CancellationToken::new();

        let ds = drain_started.clone();
        let drive = async move {
            ds.notify_one();
            tokio::time::sleep(Duration::from_millis(50)).await;
            Ok::<(), WasmError>(())
        };

        let c = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            c.cancel();
        });

        let result = tokio::time::timeout(Duration::from_secs(1), async {
            tokio::select! {
                r = WasmRuntime::drive_with_drain_watchdog(
                    drive, &progress, &drain_started, Duration::from_secs(60), None,
                ) => r,
                _ = cancel.cancelled() => Err(WasmError::Cancelled("test cancel".into())),
            }
        })
        .await;

        assert!(result.is_ok(), "select! must not hang — got timeout");
    }

    // ── Phase 1 invoke-stall watchdog (streaming-input arming) ────────

    #[tokio::test]
    async fn invoke_stall_trips_on_no_progress() {
        // Some(timeout): no progress, no drain_started, no completion → trip.
        let progress = Arc::new(Notify::new());
        let drain_started = Arc::new(Notify::new());
        let drive = async move {
            std::future::pending::<()>().await;
            Ok::<(), WasmError>(())
        };
        let result = WasmRuntime::drive_with_drain_watchdog(
            drive,
            &progress,
            &drain_started,
            Duration::from_secs(60),
            Some(Duration::from_millis(50)),
        )
        .await;
        let err = result.expect_err("stalled invoke must time out");
        assert!(
            err.to_string().contains("invoke stalled"),
            "expected invoke stall, got: {err}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn invoke_stall_progress_resets_timer() {
        // Some(timeout): periodic progress pings prevent the trip.
        let progress = Arc::new(Notify::new());
        let drain_started = Arc::new(Notify::new());
        let p = progress.clone();
        let ds = drain_started.clone();
        let drive = async move {
            // Pinger: 4 pings 25 virtual ms apart, then drain_started.
            // Under start_paused the 25/40 ms values are ordering inputs
            // (which timer fires first on the virtual clock), not
            // wall-clock margins.
            for _ in 0..4 {
                p.notify_one();
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            ds.notify_one();
            Ok::<(), WasmError>(())
        };
        let result = WasmRuntime::drive_with_drain_watchdog(
            drive,
            &progress,
            &drain_started,
            Duration::from_secs(60),
            Some(Duration::from_millis(40)),
        )
        .await;
        assert!(
            result.is_ok(),
            "progress should have reset the stall timer, got: {result:?}"
        );
    }

    #[tokio::test]
    async fn invoke_stall_completes_before_drain_started() {
        // Some(timeout): run_fut resolves immediately → return value.
        let progress = Arc::new(Notify::new());
        let drain_started = Arc::new(Notify::new());
        let drive = async { Ok::<i32, WasmError>(42) };
        let result = WasmRuntime::drive_with_drain_watchdog(
            drive,
            &progress,
            &drain_started,
            Duration::from_millis(50),
            Some(Duration::from_secs(60)),
        )
        .await;
        assert_eq!(result.unwrap(), 42);
    }
}
