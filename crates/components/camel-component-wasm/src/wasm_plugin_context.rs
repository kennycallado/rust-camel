use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use wasmtime::component::{Component, Linker};
use wasmtime::{AsContextMut, Config, Engine, Store};

use camel_api::ComponentMetrics;
use camel_api::InFlightGauge;
use camel_api::MetricsCollector;
use camel_component_api::ComponentContext;
use camel_component_api::HealthCheckRegistry;
use camel_component_api::RuntimeObservability;

use crate::config::WasmConfig;
use crate::error::WasmError;
use crate::runtime::{WasmHostState, WasmRuntime};

/// Adapts a `ComponentContext` registry to the narrow `RuntimeObservability`
/// port.
///
/// Derives the `RuntimeObservability` handle from the bean factory's
/// `ComponentContext` registry (bd rc-igvrl). The blanket impl is sized-only
/// (`impl<T: ComponentContext> RuntimeObservability for T`), so
/// `Arc<dyn ComponentContext>` does not coerce to
/// `Arc<dyn RuntimeObservability>` directly; this adapter bridges the two
/// ports with production semantics identical to the blanket impl.
struct RegistryObservability {
    registry: Arc<dyn ComponentContext>,
}

impl RuntimeObservability for RegistryObservability {
    fn metrics(&self) -> Arc<dyn MetricsCollector> {
        self.registry.metrics()
    }

    fn health(&self) -> Arc<dyn HealthCheckRegistry> {
        self.registry.health()
    }

    fn component_metrics(&self, component: &str) -> ComponentMetrics {
        ComponentMetrics::new(
            self.registry.metrics(),
            component,
            self.registry
                .component_metric_levers()
                .enabled_for(component),
        )
    }

    fn in_flight_counter(&self) -> Option<Arc<InFlightGauge>> {
        self.registry.in_flight_counter()
    }
}

pub struct WasmPluginContext {
    pub engine: Engine,
    pub linker: Linker<WasmHostState>,
    pub component: Component,
    pub module_path: PathBuf,
    pub config: WasmConfig,
    pub registry: Arc<dyn ComponentContext>,
    pub observability: Arc<dyn RuntimeObservability>,
    pub state_store: crate::state_store::StateStore,
    pub capabilities: crate::capabilities::WasmCapabilities,
    #[allow(dead_code)]
    pub epoch_ticker: crate::epoch::EpochTicker,
}

impl WasmPluginContext {
    async fn build(
        module_path: impl AsRef<Path>,
        wasm_config: WasmConfig,
        registry: Arc<dyn ComponentContext>,
        setup_linker: impl FnOnce(&mut Linker<WasmHostState>) -> Result<(), WasmError>,
        module_label: &str,
        capabilities: crate::capabilities::WasmCapabilities,
        observability: Arc<dyn RuntimeObservability>,
    ) -> Result<Self, WasmError> {
        let module_path = module_path.as_ref().to_path_buf();

        let mut config = Config::new();
        config.wasm_component_model(true);
        config.epoch_interruption(true);
        // Required for component-model async imports/exports (the `async func`
        // WIT feature). Without this, guests that import `camel:plugin/host`
        // (which contains async `camel-call`/`camel-poll`) fail instantiation
        // with "matching implementation not found in the linker". Mirrors
        // `WasmRuntime::new` in runtime.rs.
        config.concurrency_support(true);

        let engine =
            Engine::new(&config).map_err(|e| WasmError::CompilationFailed(e.to_string()))?;

        // Existence check first (preserve ModuleNotFound error variant)
        if !module_path.exists() {
            return Err(WasmError::ModuleNotFound(format!(
                "WASM {module_label} not found: {}",
                module_path.display()
            )));
        }

        // Size cap: reject oversized modules before compilation (R4-H3)
        crate::config::validate_wasm_size(&module_path, wasm_config.max_wasm_size_bytes)
            .map_err(WasmError::CompilationFailed)?;

        let component = Component::from_file(&engine, &module_path).map_err(|e| {
            // File exists and size is OK — compilation error is genuine
            WasmError::CompilationFailed(format!(
                "Failed to compile WASM {module_label} {}: {}",
                module_path.display(),
                e
            ))
        })?;

        let mut linker: Linker<WasmHostState> = Linker::new(&engine);

        crate::wasi_surface::register_command_adapter_wasi(&mut linker)
            .map_err(|e| WasmError::CompilationFailed(e.to_string()))?;

        setup_linker(&mut linker)?;

        let epoch_ticker =
            crate::epoch::EpochTicker::start(engine.clone(), wasm_config.epoch_interval());

        let state_store = crate::state_store::StateStore::with_limits(
            wasm_config.max_kv_entries,
            wasm_config.max_key_bytes,
            wasm_config.max_value_bytes,
        );

        Ok(Self {
            engine,
            linker,
            component,
            module_path,
            config: wasm_config,
            registry,
            observability,
            state_store,
            capabilities,
            epoch_ticker,
        })
    }

    pub async fn new(
        module_path: impl AsRef<Path>,
        wasm_config: WasmConfig,
        registry: Arc<dyn ComponentContext>,
        init_config: HashMap<String, String>,
    ) -> Result<Self, WasmError> {
        let ctx = Self::build(
            module_path,
            wasm_config,
            registry.clone(),
            |linker| {
                crate::host_functions::add_security_policy_to_linker(linker)
                    .map_err(|e| WasmError::CompilationFailed(e.to_string()))
            },
            "authorization policy",
            crate::capabilities::WasmCapabilities::denied(),
            // camel_call is capability-denied in this world so the handle is unreachable.
            Arc::new(camel_component_api::NoOpComponentContext),
        )
        .await?;

        {
            let deadline = crate::deadline::invocation_deadline(ctx.config.timeout_secs);
            let timeout_error = WasmError::Timeout {
                plugin: ctx.module_path.display().to_string(),
                timeout_secs: ctx.config.timeout_secs,
            };
            let mut host_state = WasmRuntime::create_host_state(
                registry,
                ctx.observability.clone(),
                HashMap::new(),
                ctx.state_store.clone(),
                ctx.config.max_memory_bytes,
                ctx.config.max_instances,
                ctx.config.max_tables,
                ctx.config.max_table_elements,
                ctx.capabilities.clone(),
            );
            host_state.invocation_deadline = Some(deadline);
            let mut store = Store::new(&ctx.engine, host_state);
            store.limiter(|state| &mut state.limits);
            store.set_epoch_deadline(ctx.config.epoch_deadline());

            let plugin =
                crate::deadline::with_invoke_deadline_at(deadline, timeout_error.clone(), async {
                    crate::security_policy_bindings::AuthorizationPolicy::instantiate_async(
                        &mut store,
                        &ctx.component,
                        &ctx.linker,
                    )
                    .await
                    .map_err(|e| WasmError::InstantiationFailed(e.to_string()))
                })
                .await?;

            let mut config_pairs: Vec<(String, String)> = init_config.into_iter().collect();
            config_pairs.sort_by(|a, b| a.0.cmp(&b.0));
            // 2-layer peel (see error::peel_concurrent). Both wasmtime
            // layers are mapped to WasmError; the innermost String
            // (the WIT result error) is mapped to WasmError::GuestPanic.
            let init_result: Result<(), String> =
                crate::deadline::with_invoke_deadline_at(deadline, timeout_error, async move {
                    crate::error::peel_concurrent(
                        store
                            .as_context_mut()
                            .run_concurrent(async |accessor| {
                                plugin.call_init(accessor, config_pairs).await
                            })
                            .await,
                        |e| WasmError::GuestPanic(e.to_string()),
                        |_e| WasmError::GuestPanic("plugin init() trapped".to_string()),
                    )
                })
                .await?;

            if let Err(e) = init_result {
                return Err(WasmError::GuestPanic(format!(
                    "authorization policy init() failed for {}: {}",
                    ctx.module_path.display(),
                    e
                )));
            }
        }

        Ok(ctx)
    }

    pub async fn new_bean(
        module_path: impl AsRef<Path>,
        wasm_config: WasmConfig,
        registry: Arc<dyn ComponentContext>,
        bean_config: HashMap<String, String>,
    ) -> Result<(Self, Vec<String>), WasmError> {
        let caps = crate::capabilities::WasmCapabilities::from_scheme_list(
            &wasm_config.allow_call_schemes,
        );
        let ctx = Self::build(
            module_path,
            wasm_config,
            registry.clone(),
            |linker| {
                crate::host_functions::add_bean_to_linker(linker)
                    .map_err(|e| WasmError::CompilationFailed(e.to_string()))
            },
            "bean",
            caps,
            Arc::new(RegistryObservability {
                registry: registry.clone(),
            }),
        )
        .await?;

        let methods = {
            let deadline = crate::deadline::invocation_deadline(ctx.config.timeout_secs);
            let timeout_error = WasmError::Timeout {
                plugin: ctx.module_path.display().to_string(),
                timeout_secs: ctx.config.timeout_secs,
            };
            let mut host_state = WasmRuntime::create_host_state(
                registry,
                ctx.observability.clone(),
                HashMap::new(),
                ctx.state_store.clone(),
                ctx.config.max_memory_bytes,
                ctx.config.max_instances,
                ctx.config.max_tables,
                ctx.config.max_table_elements,
                ctx.capabilities.clone(),
            );
            host_state.invocation_deadline = Some(deadline);
            let mut store = Store::new(&ctx.engine, host_state);
            store.limiter(|state| &mut state.limits);
            store.set_epoch_deadline(ctx.config.epoch_deadline());

            let plugin =
                crate::deadline::with_invoke_deadline_at(deadline, timeout_error.clone(), async {
                    crate::bean_bindings::Bean::instantiate_async(
                        &mut store,
                        &ctx.component,
                        &ctx.linker,
                    )
                    .await
                    .map_err(|e| WasmError::InstantiationFailed(e.to_string()))
                })
                .await?;

            let mut config_pairs: Vec<(String, String)> = bean_config.into_iter().collect();
            config_pairs.sort_by(|a, b| a.0.cmp(&b.0));
            // 2-layer peel (see error::peel_concurrent). Both wasmtime
            // layers are mapped to WasmError; the innermost String
            // (the WIT result error) is mapped to WasmError::GuestPanic.
            let init_result: Result<(), String> = {
                let plugin = &plugin;
                let store = &mut store;
                crate::deadline::with_invoke_deadline_at(
                    deadline,
                    timeout_error.clone(),
                    async move {
                        crate::error::peel_concurrent(
                            store
                                .as_context_mut()
                                .run_concurrent(async |accessor| {
                                    plugin.call_init(accessor, config_pairs).await
                                })
                                .await,
                            |e| WasmError::GuestPanic(e.to_string()),
                            |_e| WasmError::GuestPanic("bean init() trapped".to_string()),
                        )
                    },
                )
                .await?
            };

            if let Err(e) = init_result {
                return Err(WasmError::GuestPanic(format!(
                    "bean init() failed for {}: {}",
                    ctx.module_path.display(),
                    e
                )));
            }

            // call_methods returns Vec<String> directly. The 2-layer shape
            // has wasmtime::Error as both layers (no inner WIT result),
            // so peel_concurrent collapses to a single Result.
            {
                let plugin = &plugin;
                let store = &mut store;
                crate::deadline::with_invoke_deadline_at(deadline, timeout_error, async move {
                    crate::error::peel_concurrent(
                        store
                            .as_context_mut()
                            .run_concurrent(async |accessor| plugin.call_methods(accessor).await)
                            .await,
                        |e| WasmError::GuestPanic(e.to_string()),
                        |e| WasmError::GuestPanic(format!("call_methods trapped: {e}")),
                    )
                })
                .await?
            }
        };

        Ok((ctx, methods))
    }

    /// Build a `Store` for one guest invocation, without an invocation
    /// deadline (kept for signature stability; see
    /// [`WasmPluginContext::create_store_with_deadline`]).
    pub fn create_store(&self, properties: HashMap<String, Value>) -> Store<WasmHostState> {
        self.create_store_with_deadline(properties, None)
    }

    /// [`WasmPluginContext::create_store`] with an optional absolute
    /// invocation deadline threaded into the host state. `None` (streaming
    /// input, Task 4) leaves the host-state deadline unset so the guest's
    /// `camel_poll` clamp sees an unbounded budget; `Some(deadline)` feeds
    /// both the clamp and guest deadline visibility.
    pub(crate) fn create_store_with_deadline(
        &self,
        properties: HashMap<String, Value>,
        invocation_deadline: Option<tokio::time::Instant>,
    ) -> Store<WasmHostState> {
        let mut host_state = WasmRuntime::create_host_state(
            self.registry.clone(),
            self.observability.clone(),
            properties,
            self.state_store.clone(),
            self.config.max_memory_bytes,
            self.config.max_instances,
            self.config.max_tables,
            self.config.max_table_elements,
            self.capabilities.clone(),
        );
        host_state.invocation_deadline = invocation_deadline;
        let mut store = Store::new(&self.engine, host_state);
        store.limiter(|state| &mut state.limits);
        store.set_epoch_deadline(self.config.epoch_deadline());
        store
    }

    pub fn classify_error(&self, e: wasmtime::Error) -> WasmError {
        self.config.classify_error(&self.module_path, e)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use std::time::Duration;

    use camel_api::AsyncHealthCheck;
    use camel_api::ComponentMetricsLevers;
    use camel_api::PlatformService;
    use camel_component_api::Component;
    use camel_component_api::NoOpComponentContext;
    use camel_language_api::Language;

    use super::*;

    /// `MetricsCollector` capturing both emission families.
    #[derive(Default)]
    struct RecordingCollector {
        errors: Mutex<Vec<(String, String)>>,
        ops: Mutex<Vec<(String, String, String)>>,
    }

    impl RecordingCollector {
        fn errors(&self) -> Vec<(String, String)> {
            self.errors.lock().expect("errors lock").clone()
        }

        fn ops(&self) -> Vec<(String, String, String)> {
            self.ops.lock().expect("ops lock").clone()
        }
    }

    impl MetricsCollector for RecordingCollector {
        fn record_exchange_duration(&self, _: &str, _: Duration) {}
        fn increment_errors(&self, component: &str, error_type: &str) {
            self.errors
                .lock()
                .expect("errors lock")
                .push((component.to_string(), error_type.to_string()));
        }
        fn increment_exchanges(&self, _: &str) {}
        fn set_queue_depth(&self, _: &str, _: usize) {}
        fn record_circuit_breaker_change(&self, _: &str, _: &str, _: &str) {}
        fn record_component_operation(&self, component: &str, operation: &str, outcome: &str) {
            self.ops.lock().expect("ops lock").push((
                component.to_string(),
                operation.to_string(),
                outcome.to_string(),
            ));
        }
    }

    /// Test context whose levers enable only `fake`.
    struct FakeLeverContext {
        inner: NoOpComponentContext,
        collector: Arc<RecordingCollector>,
    }

    impl ComponentContext for FakeLeverContext {
        fn resolve_component(&self, scheme: &str) -> Option<Arc<dyn Component>> {
            self.inner.resolve_component(scheme)
        }

        fn resolve_language(&self, name: &str) -> Option<Arc<dyn Language>> {
            self.inner.resolve_language(name)
        }

        fn metrics(&self) -> Arc<dyn MetricsCollector> {
            Arc::clone(&self.collector) as Arc<dyn MetricsCollector>
        }

        fn component_metric_levers(&self) -> ComponentMetricsLevers {
            ComponentMetricsLevers::new(true, false, BTreeMap::from([("fake".to_string(), true)]))
        }

        fn platform_service(&self) -> Arc<dyn PlatformService> {
            self.inner.platform_service()
        }

        fn register_route_health_check(&self, route_id: &str, check: Arc<dyn AsyncHealthCheck>) {
            self.inner.register_route_health_check(route_id, check);
        }

        fn unregister_route_health_check(&self, route_id: &str) {
            self.inner.unregister_route_health_check(route_id);
        }
    }

    #[test]
    fn registry_observability_adapter_forwards_metrics_and_levers() {
        let collector = Arc::new(RecordingCollector::default());
        let registry: Arc<dyn ComponentContext> = Arc::new(FakeLeverContext {
            inner: NoOpComponentContext,
            collector: Arc::clone(&collector),
        });

        let rt: Arc<dyn RuntimeObservability> = Arc::new(RegistryObservability { registry });
        rt.component_metrics("fake").observe("call", false);
        rt.component_metrics("other").observe("call", true);

        assert_eq!(
            collector.ops(),
            vec![(
                "fake".to_string(),
                "call".to_string(),
                "success".to_string()
            )],
            "the lever enables the fake component series only"
        );
        assert_eq!(
            collector.errors(),
            vec![("other".to_string(), "e:other:call".to_string())],
            "errors must flow regardless of the per-component lever"
        );
    }
}
