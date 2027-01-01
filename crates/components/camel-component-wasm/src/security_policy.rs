use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use wasmtime::AsContextMut;

use camel_api::security_policy::{
    AuthContext, AuthorizationDecision, SecurityPolicy, TransportId, store_principal_properties,
};
use camel_api::{CamelError, Exchange};
use camel_component_api::ComponentContext;

use camel_config::config::WasmSecurityPolicyConfig;

use crate::config::WasmConfig;
use crate::error::WasmError;
use crate::security_policy_bindings::AuthorizationPolicy as AuthorizationPolicyGuest;
use crate::serde_bridge;
use crate::wasm_plugin_context::WasmPluginContext;

pub struct WasmSecurityPolicy {
    ctx: WasmPluginContext,
}

impl WasmSecurityPolicy {
    pub async fn new(
        module_path: impl AsRef<Path>,
        wasm_config: crate::config::WasmConfig,
        registry: Arc<dyn ComponentContext>,
        init_config: HashMap<String, String>,
    ) -> Result<Self, WasmError> {
        let ctx = WasmPluginContext::new(module_path, wasm_config, registry, init_config).await?;
        Ok(Self { ctx })
    }
}

#[async_trait]
impl SecurityPolicy for WasmSecurityPolicy {
    async fn evaluate(
        &self,
        exchange: &mut Exchange,
        auth: &AuthContext<'_>,
    ) -> Result<AuthorizationDecision, CamelError> {
        // Pass the typed principal and transport through to the guest as
        // serialized exchange properties. The guest reads auth context via
        // `get-property("camel.auth.*")`; the `wasm-exchange` record is
        // otherwise unchanged.
        store_principal_properties(exchange, auth.principal.principal());
        let transport = match auth.transport {
            TransportId::Http => "http",
            TransportId::Ws => "ws",
            TransportId::Grpc => "grpc",
            TransportId::Mcp => "mcp",
            TransportId::Wasm => "wasm",
        };
        exchange.set_property("camel.auth.transport", transport);

        let deadline = crate::deadline::invocation_deadline(self.ctx.config.timeout_secs);
        let timeout_wasm = WasmError::Timeout {
            plugin: self.ctx.module_path.display().to_string(),
            timeout_secs: self.ctx.config.timeout_secs,
        };
        let timeout_camel = CamelError::ProcessorError(format!(
            "wasm authorization policy evaluate failed: {timeout_wasm:?}"
        ));
        let mut store = self
            .ctx
            .create_store_with_deadline(exchange.properties.clone(), Some(deadline));

        let plugin = crate::deadline::with_invoke_deadline_at(deadline, timeout_wasm, async {
            AuthorizationPolicyGuest::instantiate_async(
                &mut store,
                &self.ctx.component,
                &self.ctx.linker,
            )
            .await
            .map_err(|e| WasmError::InstantiationFailed(e.to_string()))
        })
        .await?;

        let wasm_exchange = serde_bridge::exchange_to_wasm(exchange)?;
        let sp_exchange: crate::security_policy_bindings::camel::plugin::types::WasmExchange =
            wasm_exchange.into();

        // The async-evaluated bindgen shape returns 3 layers (see
        // authorization_policy.rs for the rationale). peel_concurrent
        // collapses the outer 2 wasmtime layers to CamelError; the
        // innermost bindgen WasmError is matched below to produce a
        // CamelError.
        let result: Result<
            Option<String>,
            crate::security_policy_bindings::camel::plugin::types::WasmError,
        > = crate::deadline::with_invoke_deadline_at(deadline, timeout_camel, async move {
            crate::error::peel_concurrent(
                store
                    .as_context_mut()
                    .run_concurrent(async |accessor| {
                        plugin.call_evaluate(accessor, sp_exchange).await
                    })
                    .await,
                |e| {
                    let wasm_err = self.ctx.classify_error(e);
                    CamelError::ProcessorError(format!(
                        "wasm authorization policy evaluate failed: {wasm_err:?}"
                    ))
                },
                |e| {
                    CamelError::ProcessorError(format!(
                        "wasm authorization policy evaluate trapped: {e}"
                    ))
                },
            )
        })
        .await?;

        match result {
            Ok(None) => Ok(AuthorizationDecision::Granted {
                principal: auth.principal.principal().clone(),
            }),
            Ok(Some(reason)) => Ok(AuthorizationDecision::Denied {
                reason,
                required: vec![],
                actual: vec![],
            }),
            Err(wasm_err) => Err(CamelError::ProcessorError(format!(
                "wasm authorization policy evaluate failed: {wasm_err:?}"
            ))),
        }
    }
}

pub async fn build_security_policy_registry(
    policies: &HashMap<String, WasmSecurityPolicyConfig>,
    registry: Arc<dyn ComponentContext>,
) -> Result<camel_auth::SecurityPolicyRegistry, WasmError> {
    let policy_registry = camel_auth::SecurityPolicyRegistry::new();

    for (name, policy_config) in policies {
        let wasm_policy = WasmSecurityPolicy::new(
            &policy_config.path,
            WasmConfig::from_limits(&policy_config.limits),
            registry.clone(),
            policy_config.config.clone(),
        )
        .await
        .map_err(|e| {
            WasmError::InstantiationFailed(format!(
                "failed to create WASM security policy '{}': {}",
                name, e
            ))
        })?;

        policy_registry.register(name.clone(), Arc::new(wasm_policy));
    }

    Ok(policy_registry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_wasm_security_policy_new_missing_file() {
        let registry = Arc::new(camel_component_api::NoOpComponentContext);
        let config = crate::config::WasmConfig::default();
        let result =
            WasmSecurityPolicy::new("/nonexistent/module.wasm", config, registry, HashMap::new())
                .await;
        let err = match result {
            Ok(_) => panic!("expected error for non-existent module"),
            Err(e) => e,
        };
        assert!(
            matches!(err, WasmError::ModuleNotFound(_)),
            "expected ModuleNotFound, got: {err:?}"
        );
    }

    #[test]
    fn test_wasm_security_policy_host_state_creation() {
        let registry = Arc::new(camel_component_api::NoOpComponentContext);
        let host_state = crate::runtime::WasmRuntime::create_host_state(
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
        assert!(host_state.properties.is_empty());
    }

    #[tokio::test]
    async fn build_security_policy_registry_error_path_for_missing_module() {
        let policies: HashMap<String, WasmSecurityPolicyConfig> = std::iter::once((
            "missing".to_string(),
            WasmSecurityPolicyConfig {
                path: "/nonexistent/policy.wasm".into(),
                limits: Default::default(),
                config: Default::default(),
            },
        ))
        .collect();
        let registry = Arc::new(camel_component_api::NoOpComponentContext);
        let result = build_security_policy_registry(&policies, registry).await;
        let err = match result {
            Ok(_) => panic!("expected error for missing module"),
            Err(e) => e,
        };
        assert!(
            matches!(err, WasmError::InstantiationFailed(_))
                || matches!(err, WasmError::ModuleNotFound(_)),
            "expected InstantiationFailed or ModuleNotFound, got: {err:?}"
        );
    }
}
