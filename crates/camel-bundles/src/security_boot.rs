//! Composition-root boot wiring shared by `camel run` and the integration
//! harness (ADR-0069 section 10).
//!
//! These helpers install the pre-route wiring that `camel run` performs
//! between context configuration and route loading: the `[binds]`
//! public-exposure acknowledgements (ADR-0061 Rule 4, fail-closed) and the
//! ADR-0033 fail-closed SQL startup checks derived from the discovered
//! route definitions. Both helpers use only camel-bundles' hard
//! dependencies, so any caller compiles them without a feature gate; the
//! feature-gated fan-out (MCP registry, wasm source-bind gate) follows the
//! same cargo features as the components themselves, mirroring the `camel
//! run` cfg lines 1:1.
//!
//! [`ensure_security_supported`] is the fail-closed guard: without the
//! `security` feature, any configured `[security.*]` section is rejected
//! with an error naming the required feature, before any route compiles.
//! With the feature, `build_security_compile_context_from_config` owns
//! every `[security.*]` section (moved from `camel-cli`'s `security.rs`,
//! task 2.2).

use std::collections::HashMap;
#[cfg(feature = "security")]
use std::sync::Arc;

use camel_api::CamelError;
#[cfg(feature = "security")]
use camel_auth::{JwksProvider, escape_json_pointer};
use camel_config::config::CamelConfig;
use camel_core::CamelContext;
use camel_core::RouteDefinition;
#[cfg(feature = "security")]
use camel_dsl::SecurityCompileContext;

/// Install per-bind public-exposure acknowledgements from
/// `[binds."<addr>"]` (ADR-0061) before any route starts staging.
///
/// The same ack map fans out to every bind gate that is invisible to the
/// route-level gate: the context-level route controller (always), the MCP
/// registry's per-bind gate (`mcp` feature), and the wasm component's
/// source-bind gate (`wasm` feature).
pub async fn install_bind_exposure_acks(ctx: &mut CamelContext, config: &CamelConfig) {
    // Same construction as the `camel run` wiring site.
    let bind_acks: HashMap<String, bool> = config
        .binds
        .iter()
        .map(|(k, v)| (k.clone(), v.allow_public_exposure))
        .collect();
    // MCP binds are invisible to the route-level gate (`mcp:` from-URIs
    // carry no authority; the listener binds via `McpServerConfig.bind`),
    // so the same ack map threads into the MCP registry's per-bind gate —
    // refuse-without-ack on non-loopback Public, warn when acked. Only
    // when the mcp component is compiled in.
    #[cfg(feature = "mcp")]
    camel_component_mcp::McpServerRegistry::global().set_bind_exposure_acks(bind_acks.clone());
    // Wasm source binds are likewise invisible to the route-level gate
    // (the `wasm:` gate runs inside the source consumer; there is no
    // shared listener registry), so the same ack map threads into the
    // wasm component's per-bind gate — fail-closed without ack. Only
    // when the wasm component is compiled in.
    #[cfg(feature = "wasm")]
    camel_component_wasm::WasmSourceBindAcks::global().set(bind_acks.clone());
    ctx.set_bind_exposure_acks(camel_core::route_controller::BindExposureAcks::new(
        bind_acks,
    ))
    .await;
}

/// Register the ADR-0033 fail-closed `ConfigCheck`s derived from the
/// discovered route definitions (e.g. `SqlDynamicQueryCheck` for every
/// `sql:` endpoint declaring dynamic-query intent). The checks run
/// synchronously at the head of `CamelContext::start()` before any route
/// consumer is started.
pub fn install_sql_startup_checks(ctx: &mut CamelContext, defs: &[RouteDefinition]) {
    for check in camel_core::startup_validation::scan_route_definitions_for_sql_checks(defs) {
        ctx.add_startup_check(check);
    }
}

/// Fail closed when the config declares `[security.*]` sections but this
/// build was made without the `security` feature. With the feature enabled,
/// the shared builder below handles every `[security.*]` section; when the
/// feature is disabled, security configuration cannot be honored and this
/// check fails closed naming the feature.
#[cfg(not(feature = "security"))]
pub fn ensure_security_supported(config: &CamelConfig) -> Result<(), CamelError> {
    // Explicit field check: `SecurityConfig` has no `is_empty`.
    let security_configured = config.security.oidc.is_some()
        || config.security.native.is_some()
        || config.security.keycloak.is_some()
        || config.security.permissions.is_some()
        || config.security.policies.is_some();
    if security_configured {
        return Err(CamelError::Config(
            "security configuration ([security.*]) is present but this build was made without \
             the `camel-bundles/security` feature; rebuild with the camel-bundles/security \
             feature enabled to boot security configuration"
                .to_string(),
        ));
    }
    Ok(())
}

/// With the `security` feature the shared security builder (task 2.2)
/// handles every `[security.*]` section, so nothing is unsupported.
#[cfg(feature = "security")]
pub fn ensure_security_supported(_config: &CamelConfig) -> Result<(), CamelError> {
    Ok(())
}

// ---------------------------------------------------------------------------
// Security compile-context builder (task 2.2) — moved verbatim from
// `camel-cli`'s `security.rs`; the wasm-gated variant keys on camel-bundles'
// own `wasm` feature, and the not-wasm rejections name camel-bundles as the
// crate owner.
// ---------------------------------------------------------------------------

// -----------------------------------------------------------------------
// Auth helpers — shared between wasm and non-wasm build paths
// -----------------------------------------------------------------------

/// Synthesize a native principal from a subject/roles/scopes triple.
///
/// Emits the loud-synthesis warning (task 1.4) once per principal: native
/// principals carry no claims/audience, so downstream policy decisions only
/// see the configured roles/scopes.
#[cfg(feature = "security")]
fn native_principal(
    subject: &str,
    issuer: &str,
    roles: Vec<String>,
    scopes: Vec<String>,
) -> camel_api::security_policy::Principal {
    tracing::warn!(
        "native principal '{}' synthesized with empty claims/audience",
        subject
    );
    camel_api::security_policy::Principal {
        subject: subject.to_string(),
        issuer: issuer.to_string(),
        audience: Vec::new(),
        roles,
        scopes,
        claims: serde_json::Value::Object(serde_json::Map::new()),
    }
}

#[cfg(feature = "security")]
fn native_authenticator(
    native: &camel_config::config::NativeAuthConfig,
) -> Result<Arc<dyn camel_auth::TokenAuthenticator>, CamelError> {
    // Mirrored by `native_store_from_config` in
    // crates/camel-test/tests/auth_multi_credential_test.rs and by
    // `SecurityConfigFixture` in crates/camel-test/src/security_fixture.rs
    // — update in lockstep.

    let issuer = native.issuer.clone().unwrap_or_else(|| "native".into());
    let mut credentials: Vec<camel_auth::NativeCredential> = Vec::new();

    // (b) scalar bearer_token — single entry keyed by its value.
    if let Some(token) = &native.bearer_token {
        credentials.push(camel_auth::NativeCredential {
            secret: camel_auth::NativeCredentialSecret::Plaintext {
                value: token.clone().into(),
            },
            principal: native_principal(
                &native.subject,
                &issuer,
                native.roles.clone(),
                native.scopes.clone(),
            ),
        });
    }

    // (c) scalar api_key — same store entry, keyed by its secret value.
    if let Some(api_key) = &native.api_key {
        credentials.push(camel_auth::NativeCredential {
            secret: camel_auth::NativeCredentialSecret::Plaintext {
                value: api_key.clone().into(),
            },
            principal: native_principal(
                &native.subject,
                &issuer,
                native.roles.clone(),
                native.scopes.clone(),
            ),
        });
    }

    // (a) per-entry credentials — each with its own principal/roles/scopes.
    for entry in &native.credentials {
        let secret = match (&entry.secret_env, &entry.secret) {
            (Some(name), None) => camel_auth::NativeCredentialSecret::Env { name: name.clone() },
            (None, Some(value)) => camel_auth::NativeCredentialSecret::Plaintext {
                value: value.clone().into(),
            },
            // `NativeAuthConfig::validate_credentials` (config load) guarantees
            // exactly one of `secret_env` / `secret`, but
            // `build_security_compile_context_from_config` is pub and accepts
            // caller-built configs, so fail closed instead of panicking.
            _ => {
                return Err(CamelError::Config(
                    "security.native.credentials must set exactly one of secret_env or secret"
                        .to_string(),
                ));
            }
        };
        credentials.push(camel_auth::NativeCredential {
            secret,
            principal: native_principal(
                &entry.subject,
                &issuer,
                entry.roles.clone(),
                entry.scopes.clone(),
            ),
        });
    }

    if credentials.is_empty() {
        return Err(CamelError::Config(
            "security.native configured without any credential: set bearer_token, api_key, or [[security.native.credentials]]"
                .into(),
        ));
    }

    let store = camel_auth::native_auth::NativeCredentialStore::try_new(credentials)?;
    Ok(Arc::new(camel_auth::StaticTokenAuthenticator::new(store)))
}

#[cfg(feature = "security")]
async fn keycloak_authenticator(
    keycloak: &camel_config::config::KeycloakSecurityConfig,
) -> Result<Arc<dyn camel_auth::TokenAuthenticator>, CamelError> {
    camel_auth::native_auth::ensure_no_placeholder_markers(&keycloak.client_secret)
        // allow-secret: names the config field, not a secret value
        .map_err(|e| CamelError::Config(format!("keycloak.client_secret: {e}")))?;
    let realm = camel_component_keycloak::KeycloakRealmConfig::new(
        keycloak.server_url.clone(),
        keycloak.realm.clone(),
        keycloak.client_id.clone(),
    )
    .with_client_secret(keycloak.client_secret.clone())
    .with_allow_internal(keycloak.allow_internal);

    match keycloak.validation.method.as_str() {
        "local" => {
            let jwks = Arc::new(
                camel_auth::RemoteJwksProvider::new(realm.jwks_uri(), realm.policy())
                    .await
                    .map_err(|e| CamelError::Config(e.to_string()))?,
            );
            let mapper = Arc::new(camel_auth::JsonPointerClaimsMapper::new(
                camel_component_keycloak::keycloak_claim_paths(&keycloak.client_id),
            ));
            Ok(Arc::new(camel_auth::LocalJwtValidator::new(
                keycloak.validation.audience.clone(),
                realm.realm_url(),
                jwks,
                mapper,
            )))
        }
        "introspection" => {
            let opts = camel_auth::IntrospectionCacheOptions {
                max_entries: keycloak.introspection.max_entries,
                default_ttl: std::time::Duration::from_secs(
                    keycloak.introspection.default_ttl_secs,
                ),
                negative_ttl: std::time::Duration::from_secs(
                    keycloak.introspection.negative_ttl_secs,
                ),
            };
            let auth = realm.introspection_authenticator(opts).await?;
            Ok(Arc::new(auth))
        }
        other => Err(CamelError::Config(format!(
            "unsupported security.keycloak.validation.method: {other}"
        ))),
    }
}

#[cfg(feature = "security")]
/// OIDC claim-path preset, mirroring
/// `camel_component_keycloak::keycloak_claim_paths`.
fn oidc_claim_paths(oidc: &camel_config::config::OidcSecurityConfig) -> camel_auth::ClaimPaths {
    let mut roles = vec!["/realm_access/roles".to_string()];
    if let Some(ref client_id) = oidc.client_id {
        roles.push(format!(
            "/resource_access/{}/roles",
            escape_json_pointer(client_id)
        ));
    }
    camel_auth::ClaimPaths {
        subject: "/sub".into(),
        roles,
        scopes: Some("/scope".into()),
    }
}

#[cfg(feature = "security")]
/// Assemble the OIDC JWT validator from config plus a JWKS provider.
///
/// Split from [`oidc_authenticator`] so tests can inject an in-memory
/// `JwksProvider` and exercise validation + claim mapping without network.
fn oidc_validator(
    oidc: &camel_config::config::OidcSecurityConfig,
    jwks: Arc<dyn camel_auth::JwksProvider>,
) -> camel_auth::LocalJwtValidator {
    let mapper = Arc::new(camel_auth::JsonPointerClaimsMapper::new(oidc_claim_paths(
        oidc,
    )));
    camel_auth::LocalJwtValidator::new(oidc.audience.clone(), oidc.issuer.clone(), jwks, mapper)
}

#[cfg(feature = "security")]
async fn oidc_authenticator(
    oidc: &camel_config::config::OidcSecurityConfig,
    ssrf: &camel_api::SsrfPolicy,
) -> Result<Arc<dyn camel_auth::TokenAuthenticator>, CamelError> {
    // Guard before any network: reject unresolved placeholder markers in the
    // client secret (mirrors keycloak).
    if let Some(secret) = &oidc.client_secret {
        camel_auth::native_auth::ensure_no_placeholder_markers(secret)
            // allow-secret: names the config field, not a secret value
            .map_err(|e| CamelError::Config(format!("oidc.client_secret: {e}")))?;
    }
    let jwks_uri = oidc
        .jwks_uri
        .as_ref()
        .ok_or_else(|| CamelError::Config("security.oidc.jwks_uri is required".to_string()))?;

    let provider = camel_auth::RemoteJwksProvider::new(jwks_uri.clone(), *ssrf)
        .await
        .map_err(|e| CamelError::Config(format!("invalid OIDC jwks_uri {jwks_uri}: {e}")))?;

    // Prefetch keys so a misconfigured/unreachable JWKS fails at startup,
    // not on the first authenticated request.
    provider.get_signing_keys().await.map_err(|e| {
        CamelError::Config(format!("OIDC JWKS prefetch failed for {jwks_uri}: {e}"))
    })?;

    let jwks: Arc<dyn camel_auth::JwksProvider> = Arc::new(provider);
    Ok(Arc::new(oidc_validator(oidc, jwks)))
}

#[cfg(feature = "security")]
fn oidc_ssrf_policy(oidc: &camel_config::config::OidcSecurityConfig) -> camel_api::SsrfPolicy {
    if oidc.allow_internal {
        camel_api::SsrfPolicy::AllowInternal
    } else {
        camel_api::SsrfPolicy::PublicHttpsOnly
    }
}

#[cfg(feature = "security")]
/// OIDC provider audience binding: single issuer, every configured audience.
fn oidc_binding(
    oidc: &camel_config::config::OidcSecurityConfig,
) -> camel_api::security_policy::AudienceBinding {
    camel_api::security_policy::AudienceBinding {
        issuers: vec![oidc.issuer.clone()],
        audiences: oidc.audience.clone(),
    }
}

#[cfg(feature = "security")]
/// Keycloak provider audience binding: issuer derived from `server_url`/`realm`
/// (mirrors `KeycloakRealmConfig::realm_url` trailing-slash normalization).
fn keycloak_binding(
    keycloak: &camel_config::config::KeycloakSecurityConfig,
) -> camel_api::security_policy::AudienceBinding {
    camel_api::security_policy::AudienceBinding {
        issuers: vec![format!(
            "{}/realms/{}",
            keycloak.server_url.trim_end_matches('/'),
            keycloak.realm
        )],
        audiences: keycloak.validation.audience.clone(),
    }
}

#[cfg(feature = "security")]
/// Fail-closed guard for JWT-backed provider bindings (ADR-0061 audience
/// enforcement): a binding with exactly one empty set would enter the
/// kernel's REPLACEMENT path (the non-empty set), which skips the empty
/// dimension entirely — no audience scoping for an empty `audiences`, the
/// audience-confusion replay Phase 3 exists to stop. Native providers are
/// exempt (static tokens carry no issuer/audience semantics).
fn ensure_jwt_binding_complete(
    provider: &str,
    binding: &camel_api::security_policy::AudienceBinding,
) -> Result<(), camel_api::CamelError> {
    if binding.issuers.is_empty() {
        return Err(camel_api::CamelError::Config(format!(
            "security.{provider}: JWT-backed provider binding declares no accepted issuers \
             (security.{provider} issuer derivation produced an empty set)"
        )));
    }
    if binding.audiences.is_empty() {
        return Err(camel_api::CamelError::Config(format!(
            "security.{provider}: JWT-backed provider binding declares no audiences; \
             set security.{provider}.audience (oidc) or \
             security.{provider}.validation.audience (keycloak) — an unscoped \
             audience binding would accept tokens minted for any client of the \
             issuer"
        )));
    }
    Ok(())
}

#[cfg(feature = "security")]
/// Native provider audience binding: reservation only — static tokens have no
/// issuer/audience semantics.
fn native_binding() -> camel_api::security_policy::AudienceBinding {
    camel_api::security_policy::AudienceBinding {
        issuers: vec![],
        audiences: vec![],
    }
}

#[cfg(feature = "security")]
/// Resolve every configured authenticator provider from `[security.*]`.
///
/// Builds a `("keycloak", _)`, `("oidc", _)`, and `("native", _)` entry for
/// each configured block — all of them, with no XOR restriction. Returns an
/// empty vec when none is configured (anonymous routes allowed). A failure
/// from any one provider aborts the whole resolution, so a broken config
/// never yields a partially-registered set. Also returns the parallel
/// audience-binding map keyed by provider name, built from the existing
/// config schema (issuer/audience fields — no new config fields).
async fn resolve_authenticators(
    security: &camel_config::config::SecurityConfig,
) -> Result<
    (
        Vec<(String, Arc<dyn camel_auth::TokenAuthenticator>)>,
        std::collections::HashMap<String, camel_api::security_policy::AudienceBinding>,
    ),
    CamelError,
> {
    let mut providers: Vec<(String, Arc<dyn camel_auth::TokenAuthenticator>)> = Vec::new();
    let mut bindings = std::collections::HashMap::new();

    if let Some(ref keycloak) = security.keycloak {
        // Validate the binding before building the authenticator: a config
        // error must surface before any network prefetch.
        let binding = keycloak_binding(keycloak);
        ensure_jwt_binding_complete("keycloak", &binding)?;
        providers.push((
            "keycloak".to_string(),
            keycloak_authenticator(keycloak).await?,
        ));
        bindings.insert("keycloak".to_string(), binding);
    }
    if let Some(ref oidc) = security.oidc {
        let binding = oidc_binding(oidc);
        ensure_jwt_binding_complete("oidc", &binding)?;
        let policy = oidc_ssrf_policy(oidc);
        providers.push(("oidc".to_string(), oidc_authenticator(oidc, &policy).await?));
        bindings.insert("oidc".to_string(), binding);
    }
    if let Some(ref native) = security.native {
        providers.push(("native".to_string(), native_authenticator(native)?));
        bindings.insert("native".to_string(), native_binding());
    }

    Ok((providers, bindings))
}

#[cfg(feature = "security")]
/// Register resolved providers onto a [`SecurityCompileContext`].
///
/// Every provider (first included) is registered by name onto a default
/// context, together with its audience binding. A single named provider
/// therefore resolves unnamed routes to it; the reserved `"default"` provider
/// is never synthesized here. An empty provider list returns a default context
/// (the anonymous-routes case).
fn register_providers(
    providers: Vec<(String, Arc<dyn camel_auth::TokenAuthenticator>)>,
    bindings: std::collections::HashMap<String, camel_api::security_policy::AudienceBinding>,
) -> SecurityCompileContext {
    let mut registered = SecurityCompileContext::new(None, None);

    for (name, auth) in providers {
        registered = registered.with_named_authenticator(&name, auth);
    }
    for (name, binding) in bindings {
        registered = registered.with_provider_binding(&name, binding);
    }

    // Task 3.2: build the provider registry WITH the authn result cache and
    // store it on the context so compiled routes carry the cached registry
    // (kernel_authenticate consults it via providers.authn_cache()).
    let cache = std::sync::Arc::new(camel_auth::AuthnCache::new(
        camel_auth::AuthnCacheOptions::default(),
    ));
    let registry = registered.provider_registry().with_authn_cache(cache);
    registered = registered.with_provider_registry(std::sync::Arc::new(registry));

    registered
}

#[cfg(feature = "security")]
/// Register Keycloak UMA permission evaluator from `[security.keycloak.uma]`
/// config.  No-ops when no UMA config is present.
async fn register_keycloak_uma_evaluator(
    camel_config: &camel_config::config::CamelConfig,
    evaluator_registry: &camel_auth::PermissionEvaluatorRegistry,
) -> Result<(), CamelError> {
    if let Some(ref keycloak) = camel_config.security.keycloak
        && let Some(ref uma) = keycloak.uma
    {
        let realm = camel_component_keycloak::KeycloakRealmConfig::new(
            keycloak.server_url.clone(),
            keycloak.realm.clone(),
            keycloak.client_id.clone(),
        )
        .with_client_secret(keycloak.client_secret.clone())
        .with_allow_internal(keycloak.allow_internal);
        let evaluator = realm
            .uma_evaluator()
            .await
            .map_err(|e| CamelError::Config(e.to_string()))?;
        evaluator_registry.register(uma.provider.clone(), evaluator);
    }
    Ok(())
}

// -----------------------------------------------------------------------
// Public entry-point (cfg-gated) — matches the existing signature
// -----------------------------------------------------------------------

#[cfg(all(feature = "security", feature = "wasm"))]
pub async fn build_security_compile_context_from_config(
    camel_config: &camel_config::config::CamelConfig,
    registry: Arc<std::sync::Mutex<camel_core::Registry>>,
) -> Result<SecurityCompileContext, CamelError> {
    // compile-time policy scan, no route runtime, no wired collector (rc-66he design decision)
    let wasm_ctx: Arc<dyn camel_component_api::ComponentContext> = Arc::new(
        camel_core::RegistryComponentContext::new(registry, None, false),
    );
    let (providers, bindings) = resolve_authenticators(&camel_config.security).await?;
    let mut security_ctx = register_providers(providers, bindings);

    let evaluator_registry = camel_auth::PermissionEvaluatorRegistry::new();

    if let Some(ref policies) = camel_config.security.policies {
        let policy_registry =
            camel_component_wasm::build_security_policy_registry(&policies.wasm, wasm_ctx.clone())
                .await
                .map_err(|e| CamelError::Config(e.to_string()))?;
        if !policy_registry.is_empty() {
            security_ctx = security_ctx.with_security_policy_registry(Arc::new(policy_registry));
        }
    }

    if let Some(ref permissions) = camel_config.security.permissions {
        let wasm_registry = camel_component_wasm::build_permission_registry(permissions, wasm_ctx)
            .await
            .map_err(|e| CamelError::Config(e.to_string()))?;
        for (name, evaluator) in wasm_registry.entries() {
            evaluator_registry.register(name, evaluator);
        }
    }

    register_keycloak_uma_evaluator(camel_config, &evaluator_registry).await?;

    if !evaluator_registry.is_empty() {
        security_ctx = security_ctx.with_evaluator_registry(Arc::new(evaluator_registry));
    }

    Ok(security_ctx)
}

#[cfg(all(feature = "security", not(feature = "wasm")))]
pub async fn build_security_compile_context_from_config(
    camel_config: &camel_config::config::CamelConfig,
    _registry: Arc<std::sync::Mutex<camel_core::Registry>>,
) -> Result<SecurityCompileContext, CamelError> {
    if camel_config.security.permissions.is_some() {
        return Err(CamelError::Config(
            "security.permissions requires the camel-bundles wasm feature".into(),
        ));
    }

    if camel_config.security.policies.is_some() {
        return Err(CamelError::Config(
            "security.policies requires the camel-bundles wasm feature".into(),
        ));
    }

    let (providers, bindings) = resolve_authenticators(&camel_config.security).await?;
    let mut security_ctx = register_providers(providers, bindings);

    let evaluator_registry = camel_auth::PermissionEvaluatorRegistry::new();

    register_keycloak_uma_evaluator(camel_config, &evaluator_registry).await?;

    if !evaluator_registry.is_empty() {
        security_ctx = security_ctx.with_evaluator_registry(Arc::new(evaluator_registry));
    }

    Ok(security_ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bind-ack installer must thread `[binds."<addr>"]` into the wasm
    /// component's source-bind gate, mirroring the `camel run` wiring
    /// (run_tests `wasm_bind_acks_wired_from_config`).
    #[cfg(feature = "wasm")]
    #[tokio::test]
    async fn install_bind_exposure_acks_installs_from_config() {
        const TEST_BIND: &str = "127.0.0.1:41999"; // distinctive; no other test acks it

        let config: CamelConfig = toml::from_str(&format!(
            r#"[binds."{TEST_BIND}"]
allow_public_exposure = true
"#
        ))
        .expect("parse test CamelConfig"); // allow-unwrap

        let mut ctx = CamelConfig::configure_context_with_beans(&config, None)
            .await
            .expect("configure_context_with_beans must succeed"); // allow-unwrap

        install_bind_exposure_acks(&mut ctx, &config).await;

        assert!(
            camel_component_wasm::WasmSourceBindAcks::global().acknowledged(TEST_BIND),
            "bind-ack installer must install wasm bind acks from CamelConfig.binds"
        );
    }

    /// The SQL startup-check installer must register the ADR-0033 checks so
    /// a `sql:` endpoint declaring dynamic-query intent without the
    /// capability fails context start, naming the `sql-dynamic-query`
    /// check id.
    #[tokio::test]
    async fn install_sql_startup_checks_registers_checks() {
        let config: CamelConfig = toml::from_str("").expect("parse empty test CamelConfig"); // allow-unwrap
        let mut ctx = CamelConfig::configure_context_with_beans(&config, None)
            .await
            .expect("configure_context_with_beans must succeed"); // allow-unwrap

        let def = RouteDefinition::new(
            "direct:sql-probe",
            vec![camel_core::BuilderStep::To(
                "sql:select 1?db_url=postgres://x/y&useMessageBodyForSql=true".to_string(),
            )],
        )
        .with_route_id("sql-probe".to_string());
        install_sql_startup_checks(&mut ctx, &[def]);

        let err = ctx
            .start()
            .await
            .expect_err("failing startup check must fail context start"); // allow-unwrap
        let msg = err.to_string();
        assert!(
            msg.contains("sql-dynamic-query"),
            "start failure must name the sql-dynamic-query check: {msg}"
        );
    }

    /// Without the `security` feature, any configured `[security.*]` section
    /// must be rejected with an error naming `camel-bundles/security`; an
    /// empty security config is accepted.
    #[cfg(not(feature = "security"))]
    #[test]
    fn ensure_security_supported_without_feature_rejects_security() {
        let config: CamelConfig = toml::from_str("[security.native]\nsubject = \"probe\"")
            .expect("parse test CamelConfig"); // allow-unwrap
        let err = ensure_security_supported(&config)
            .expect_err("security config must be rejected without camel-bundles/security"); // allow-unwrap
        let msg = err.to_string();
        assert!(
            msg.contains("camel-bundles/security"),
            "refusal must name the required feature: {msg}"
        );

        let empty: CamelConfig = toml::from_str("").expect("parse empty test CamelConfig"); // allow-unwrap
        assert!(
            ensure_security_supported(&empty).is_ok(),
            "empty security config must be accepted without the feature"
        );
    }
}

// ---------------------------------------------------------------------------
// Tests (security builder) — moved verbatim from `camel-cli`'s `security.rs`
// (task 2.2); the wasm-gated entries now key on camel-bundles' own `wasm`
// feature.
// ---------------------------------------------------------------------------

#[cfg(test)]
#[cfg(feature = "security")]
mod security_tests {
    use std::sync::Arc;

    use camel_component_api::test_support::http::{HttpTestServer, Responder, Response};

    // -----------------------------------------------------------------------
    // Task 2.2 move-acceptance tests (scenario-shared-boot): the native
    // path builds offline and compiles a security_policy route, wasm-backed
    // policies are rejected without the wasm feature, and the feature-on
    // half of the `ensure_security_supported` cfg pair holds.
    // -----------------------------------------------------------------------

    /// Native credential with an inline secret: the builder returns Ok and
    /// the returned context compiles a `security_policy` route — no network
    /// (StaticTokenAuthenticator path).
    #[tokio::test]
    async fn native_security_builder_offline() {
        let cfg: camel_config::config::CamelConfig = toml::from_str(
            r#"
        [security.native]
        subject = "dev-user"
        issuer = "native"
        bearer_token = "dev-token"
        roles = ["admin"]
        "#,
        )
        .expect("config parses");

        let registry = Arc::new(std::sync::Mutex::new(camel_core::Registry::new()));
        let _registry_anchor = Arc::clone(&registry);
        let ctx = super::build_security_compile_context_from_config(&cfg, registry)
            .await
            .expect("security context builds");

        let yaml = r#"
routes:
  - id: route-native
    from: direct:start
    security_policy:
      roles: ["admin"]
      provider: "native"
    steps:
      - to: log:info
"#;
        let defs = camel_dsl::parse_yaml_with_threshold_and_security(yaml, 1024, ctx)
            .expect("security_policy route compiles");
        assert_eq!(defs.len(), 1);
        assert!(
            defs[0].security_policy_config().is_some(),
            "route must carry a compiled security_policy"
        );
    }

    /// A route carrying a `transacted:` block loads cleanly at bundle boot.
    ///
    /// Boot funnels route YAML through
    /// `parse_yaml_with_threshold_and_security`, which defers the manager
    /// gate: parsing alone returns the definitions untouched. The manager
    /// gate lives at route build on the registration seam, where adding the
    /// definition to a context resolves the block datasource. The fail-closed
    /// unknown-datasource proof lives in camel-dsl's
    /// `route_build_fails_closed_for_a_datasource_without_a_manager`; the
    /// registration-seam tests live in camel-core.
    #[test]
    fn bundle_boot_loads_clean_block() {
        let yaml = r#"
routes:
  - id: route-transacted
    from: direct:start
    steps:
      - transacted:
          datasource: pg
          steps:
            - to: "sql:select 1?datasource=pg"
"#;
        let defs = camel_dsl::parse_yaml_with_threshold_and_security(
            yaml,
            1024,
            camel_dsl::SecurityCompileContext::default(),
        )
        .expect("boot load defers the manager gate to route build");

        assert_eq!(defs.len(), 1, "fixture authors exactly one route");
        assert_eq!(defs[0].route_id(), "route-transacted");
    }

    /// Wasm-backed `[security.policies]` must be rejected with a Config
    /// error naming camel-bundles' own wasm feature when that feature is
    /// off (runs under `--no-default-features --features security`).
    #[cfg(not(feature = "wasm"))]
    #[tokio::test]
    async fn builder_rejects_wasm_security_without_wasm_feature() {
        let cfg: camel_config::config::CamelConfig = toml::from_str(
            r#"
        [security.policies.wasm.probe]
        path = "plugins/authz.wasm"
        "#,
        )
        .expect("config parses");

        let registry = Arc::new(std::sync::Mutex::new(camel_core::Registry::new()));
        let _registry_anchor = Arc::clone(&registry);
        let err = match super::build_security_compile_context_from_config(&cfg, registry).await {
            Ok(_) => panic!("policies without the wasm feature must be rejected"),
            Err(err) => err,
        };
        match err {
            camel_api::CamelError::Config(msg) => assert!(
                msg.contains("requires the camel-bundles wasm feature"),
                "unexpected error: {msg}"
            ),
            other => panic!("expected CamelError::Config, got {other:?}"),
        }
    }

    /// Feature-on half of the cfg-invariant pair (companion to 2.1's
    /// `ensure_security_supported_without_feature_rejects_security`): with
    /// the `security` feature the guard accepts an empty security config.
    #[cfg(feature = "security")]
    #[test]
    fn ensure_security_supported_ok_with_feature() {
        let empty: camel_config::config::CamelConfig =
            toml::from_str("").expect("parse empty test CamelConfig"); // allow-unwrap
        assert!(
            super::ensure_security_supported(&empty).is_ok(),
            "with the security feature an empty security config is supported"
        );
    }

    #[tokio::test]
    async fn native_static_token_builds_authenticator() {
        let cfg: camel_config::config::CamelConfig = toml::from_str(
            r#"
        [security.native]
        subject = "dev-user"
        issuer = "native"
        bearer_token = "dev-token"
        roles = ["admin"]
        scopes = ["read"]
        "#,
        )
        .expect("config parses");

        let registry = Arc::new(std::sync::Mutex::new(camel_core::Registry::new()));
        let _registry_anchor = Arc::clone(&registry);
        let ctx = super::build_security_compile_context_from_config(&cfg, registry)
            .await
            .expect("security context builds");

        assert!(ctx.authenticator_for(Some("native")).unwrap().is_some());
    }

    #[cfg(feature = "wasm")]
    #[tokio::test]
    async fn security_permissions_config_is_consumed_when_building_compile_context() {
        let cfg: camel_config::config::CamelConfig = toml::from_str(
            r#"
            [security.permissions.invoice-policy]
            provider = "wasm"
            "#,
        )
        .expect("config parses");

        let registry = Arc::new(std::sync::Mutex::new(camel_core::Registry::new()));
        let _registry_anchor = Arc::clone(&registry);
        let err = match super::build_security_compile_context_from_config(&cfg, registry).await {
            Ok(_) => {
                panic!("wasm permission provider without path must fail during registry build")
            }
            Err(err) => err,
        };

        assert!(
            err.to_string().contains("requires 'path'"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn keycloak_guard_fires_before_network() {
        let cfg: camel_config::config::CamelConfig = toml::from_str(
            r#"
        [security.keycloak]
        server_url = "https://kc.example.com"
        realm = "camel"
        client_id = "camel-api"
        client_secret = "{{env:KC}}"
        "#,
        )
        .expect("config parses");

        let keycloak = cfg.security.keycloak.expect("keycloak configured");
        let err = match super::keycloak_authenticator(&keycloak).await {
            Ok(_) => panic!("marker client_secret must be rejected"),
            Err(err) => err,
        };
        assert!(
            err.to_string().contains("marker"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn native_only_resolves_single_provider() {
        let cfg: camel_config::config::CamelConfig = toml::from_str(
            r#"
        [security.native]
        subject = "dev-user"
        issuer = "native"
        bearer_token = "dev-token"
        "#,
        )
        .expect("config parses");

        let (providers, bindings) = super::resolve_authenticators(&cfg.security)
            .await
            .expect("native provider resolves");

        assert_eq!(providers.len(), 1, "expected a single provider");
        assert_eq!(providers[0].0, "native", "expected the native name");
        assert!(
            bindings.contains_key("native"),
            "expected a native audience binding"
        );
    }

    // -----------------------------------------------------------------------
    // Audience-binding wiring tests (task 1.6). The oidc/keycloak binding
    // construction is exercised in isolation (no network): their JWKS fetch is
    // SSRF-gated (PublicHttpsOnly) and cannot run against a local mock, so the
    // pure binding helpers are tested directly — the same seam
    // `oidc_validator_authenticates_jwt` uses to test the validator without
    // network. The native case runs through `resolve_authenticators` end to
    // end, proving the parallel binding map threads correctly.
    // -----------------------------------------------------------------------

    #[test]
    fn oidc_binding_maps_issuer_and_audience() {
        let cfg: camel_config::config::CamelConfig = toml::from_str(
            r#"
        [security.oidc]
        issuer = "https://a"
        audience = ["api", "api-2"]
        "#,
        )
        .expect("config parses");

        let oidc = cfg.security.oidc.expect("oidc configured");
        let binding = super::oidc_binding(&oidc);

        assert_eq!(binding.issuers, vec!["https://a".to_string()]);
        assert_eq!(
            binding.audiences,
            vec!["api".to_string(), "api-2".to_string()],
            "all configured audiences must be kept"
        );
    }

    #[tokio::test]
    async fn keycloak_binding_without_audience_fails_closed() {
        let cfg: camel_config::config::CamelConfig = toml::from_str(
            r#"
        [security.keycloak]
        server_url = "https://kc"
        realm = "demo"
        client_id = "camel"
        client_secret = "secret"
        "#,
        )
        .expect("config parses (audience defaults empty)");

        let err = super::resolve_authenticators(&cfg.security)
            .await
            .err()
            .expect("empty audience binding must fail closed");
        let msg = err.to_string();
        assert!(msg.contains("keycloak"), "names provider: {msg}");
        assert!(msg.contains("audience"), "names field: {msg}");
    }

    #[tokio::test]
    async fn oidc_binding_without_audience_fails_closed() {
        let cfg: camel_config::config::CamelConfig = toml::from_str(
            r#"
        [security.oidc]
        issuer = "https://issuer.example.com/realms/test"
        "#,
        )
        .expect("config parses (audience defaults empty)");

        let err = super::resolve_authenticators(&cfg.security)
            .await
            .err()
            .expect("empty audience binding must fail closed");
        let msg = err.to_string();
        assert!(msg.contains("oidc"), "names provider: {msg}");
        assert!(msg.contains("audience"), "names field: {msg}");
    }

    #[test]
    fn keycloak_binding_maps_validation_audience() {
        let cfg: camel_config::config::CamelConfig = toml::from_str(
            r#"
        [security.keycloak]
        server_url = "https://kc"
        realm = "demo"
        client_id = "camel"
        client_secret = "secret"

        [security.keycloak.validation]
        audience = ["api"]
        "#,
        )
        .expect("config parses");

        let keycloak = cfg.security.keycloak.expect("keycloak configured");
        let binding = super::keycloak_binding(&keycloak);

        assert_eq!(binding.audiences, vec!["api".to_string()]);
        assert_eq!(
            binding.issuers,
            vec!["https://kc/realms/demo".to_string()],
            "issuer is derived from server_url + realm"
        );
    }

    #[test]
    fn keycloak_binding_strips_trailing_slash() {
        let cfg: camel_config::config::CamelConfig = toml::from_str(
            r#"
        [security.keycloak]
        server_url = "https://kc/"
        realm = "demo"
        client_id = "camel"
        client_secret = "secret"
        "#,
        )
        .expect("config parses");

        let keycloak = cfg.security.keycloak.expect("keycloak configured");
        let binding = super::keycloak_binding(&keycloak);

        assert_eq!(binding.issuers, vec!["https://kc/realms/demo".to_string()]);
    }

    #[tokio::test]
    async fn native_binding_is_reservation_only() {
        let cfg: camel_config::config::CamelConfig = toml::from_str(
            r#"
        [security.native]
        subject = "dev-user"
        issuer = "native"
        bearer_token = "dev-token"
        "#,
        )
        .expect("config parses");

        let (_providers, bindings) = super::resolve_authenticators(&cfg.security)
            .await
            .expect("native provider resolves");

        let binding = bindings.get("native").expect("native binding present");
        assert!(
            binding.issuers.is_empty(),
            "static tokens have no issuer semantics"
        );
        assert!(
            binding.audiences.is_empty(),
            "static tokens have no audience semantics"
        );
    }

    // -----------------------------------------------------------------------
    // OIDC wiring tests — fail-closed semantics without network (in-memory
    // JWKS + fixture-signed JWTs, mirroring camel-auth jwt.rs tests)
    // -----------------------------------------------------------------------

    static TEST_RSA_PRIVATE_PEM: &[u8] = include_bytes!("../tests/fixtures/test_rsa_private.pem");
    static TEST_RSA_PUBLIC_PEM: &[u8] = include_bytes!("../tests/fixtures/test_rsa_public.pem");

    /// In-memory JWKS provider returning a single `Jwk` built from the
    /// fixture RSA public PEM — no network, no TLS.
    struct InMemoryJwks {
        kid: String,
        public_pem: &'static [u8],
    }

    #[async_trait::async_trait]
    impl camel_auth::JwksProvider for InMemoryJwks {
        async fn get_signing_keys(&self) -> Result<Vec<camel_auth::Jwk>, camel_auth::AuthError> {
            Ok(vec![camel_auth::Jwk {
                kid: self.kid.clone(),
                kty: "RSA".into(),
                alg: Some("RS256".into()),
                r#use: None,
                n: String::from_utf8_lossy(self.public_pem).into_owned(),
                e: "AQAB".into(),
            }])
        }

        async fn refresh(&self) -> Result<(), camel_auth::AuthError> {
            Ok(())
        }
    }

    /// Build an [`camel_config::config::OidcSecurityConfig`] with every field
    /// explicit (7 fields, no `Default`).
    fn oidc_config(
        jwks_uri: Option<&str>,
        client_secret: Option<&str>,
    ) -> camel_config::config::OidcSecurityConfig {
        camel_config::config::OidcSecurityConfig {
            issuer: "https://issuer.example.com".into(),
            jwks_uri: jwks_uri.map(String::from),
            audience: vec!["my-client".into()],
            client_id: Some("my-client".into()),
            client_secret: client_secret.map(String::from),
            token_endpoint: None,
            introspection_endpoint: None,
            allow_internal: false,
        }
    }

    #[tokio::test]
    async fn oidc_missing_jwks_uri_fails_closed() {
        let oidc = oidc_config(None, None);
        let security = camel_config::config::SecurityConfig {
            oidc: Some(oidc),
            ..Default::default()
        };

        let err = match super::resolve_authenticators(&security).await {
            Ok(_) => panic!("oidc without jwks_uri must fail closed"),
            Err(err) => err,
        };
        assert!(
            err.to_string().contains("security.oidc.jwks_uri"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn oidc_unreachable_jwks_fails_closed_at_startup() {
        let oidc = oidc_config(Some("https://127.0.0.1:1/certs"), None);

        let err =
            match super::oidc_authenticator(&oidc, &camel_api::SsrfPolicy::PublicHttpsOnly).await {
                Ok(_) => panic!("loopback jwks_uri must fail closed"),
                Err(err) => err,
            };
        assert!(
            err.to_string().contains("https://127.0.0.1:1/certs"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn oidc_validator_authenticates_jwt() {
        use camel_auth::TokenAuthenticator;

        let oidc = oidc_config(Some("https://issuer.example.com/certs"), None);
        let jwks: Arc<dyn camel_auth::JwksProvider> = Arc::new(InMemoryJwks {
            kid: "test-key".into(),
            public_pem: TEST_RSA_PUBLIC_PEM,
        });
        let validator = super::oidc_validator(&oidc, jwks);

        let now = chrono::Utc::now().timestamp() as u64;
        let claims = serde_json::json!({
            "sub": "user-123",
            "iss": "https://issuer.example.com",
            "aud": "my-client",
            "exp": now + 3600,
            "iat": now,
        });
        let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
        header.kid = Some("test-key".into());
        let key = jsonwebtoken::EncodingKey::from_rsa_pem(TEST_RSA_PRIVATE_PEM).unwrap();
        let token = jsonwebtoken::encode(&header, &claims, &key).unwrap();

        let principal = validator.authenticate_bearer(&token).await.unwrap();
        assert_eq!(principal.subject, "user-123");
    }

    #[tokio::test]
    async fn oidc_marker_secret_guard_fires_before_network() {
        // loopback jwks_uri would be SSRF-rejected at provider construction,
        // so a "marker" (not "loopback") error proves the guard ran first.
        let oidc = oidc_config(Some("https://127.0.0.1:1/certs"), Some("{{env:X}}"));

        let err =
            match super::oidc_authenticator(&oidc, &camel_api::SsrfPolicy::PublicHttpsOnly).await {
                Ok(_) => panic!("marker client_secret must be rejected"),
                Err(err) => err,
            };
        assert!(
            err.to_string().contains("marker"),
            "unexpected error: {err}"
        );
    }

    // -----------------------------------------------------------------------
    // OIDC JWKS egress policy tests — boot-level behaviour against a local
    // JWKS stub (loopback HTTP).
    // -----------------------------------------------------------------------

    const JWKS_BODY: &str =
        r#"{"keys":[{"kid":"test-key","kty":"RSA","alg":"RS256","n":"AQAB","e":"AQAB"}]}"#;

    #[tokio::test]
    async fn oidc_default_rejects_loopback_http_jwks() {
        let server = HttpTestServer::start(Responder::Fixed(Response::ok(JWKS_BODY)))
            .await
            .expect("start jwks stub");
        let port = server.port();
        let jwks_uri = format!("http://127.0.0.1:{port}/certs");
        let cfg: camel_config::config::CamelConfig = toml::from_str(&format!(
            "[security.oidc]\nissuer = \"https://issuer.example.com\"\njwks_uri = \"{jwks_uri}\"\naudience = [\"api\"]\n"
        ))
        .expect("config parses");

        let err = match super::resolve_authenticators(&cfg.security).await {
            Ok(_) => panic!("loopback HTTP jwks_uri must fail closed by default"),
            Err(err) => err,
        };
        assert!(
            matches!(&err, camel_api::CamelError::Config(_)),
            "expected CamelError::Config, got: {err:?}"
        );
        let msg = err.to_string();
        assert!(msg.contains("HTTPS"), "names HTTPS requirement: {msg}");
        assert!(
            msg.contains(&jwks_uri),
            "names rejected jwks_uri {jwks_uri}: {msg}"
        );
        assert!(
            server.recorded().is_empty(),
            "rejected jwks_uri must receive zero HTTP requests"
        );
        server.shutdown().await;
    }

    #[tokio::test]
    async fn oidc_allow_internal_resolves_loopback_http_jwks() {
        let server = HttpTestServer::start(Responder::Fixed(Response::ok(JWKS_BODY)))
            .await
            .expect("start jwks stub");
        let port = server.port();
        let cfg: camel_config::config::CamelConfig = toml::from_str(&format!(
            "[security.oidc]\nissuer = \"https://issuer.example.com\"\njwks_uri = \"http://127.0.0.1:{port}/certs\"\naudience = [\"api\"]\nallow_internal = true\n"
        ))
        .expect("config parses");

        let registry = Arc::new(std::sync::Mutex::new(camel_core::Registry::new()));
        let _registry_anchor = Arc::clone(&registry);
        let ctx = super::build_security_compile_context_from_config(&cfg, registry)
            .await
            .expect("security context builds");

        assert!(
            ctx.authenticator_for(Some("oidc"))
                .expect("oidc resolves")
                .is_some(),
            "oidc provider must be registered under oidc"
        );
        assert_eq!(
            server.recorded().len(),
            1,
            "allow_internal must prefetch JWKS exactly once"
        );
        server.shutdown().await;
    }

    #[tokio::test]
    async fn oidc_allow_internal_prefetch_failure_fails_closed() {
        let server = HttpTestServer::start(Responder::Fixed(Response::with_status(
            503,
            "Service Unavailable",
            "unavailable",
        )))
        .await
        .expect("start jwks stub");
        let port = server.port();
        let jwks_uri = format!("http://127.0.0.1:{port}/certs");
        let cfg: camel_config::config::CamelConfig = toml::from_str(&format!(
            "[security.oidc]\nissuer = \"https://issuer.example.com\"\njwks_uri = \"{jwks_uri}\"\naudience = [\"api\"]\nallow_internal = true\n"
        ))
        .expect("config parses");

        let err = match super::resolve_authenticators(&cfg.security).await {
            Ok(_) => panic!("failing JWKS endpoint must fail closed at startup"),
            Err(err) => err,
        };
        assert!(
            matches!(&err, camel_api::CamelError::Config(_)),
            "expected CamelError::Config, got: {err:?}"
        );
        let msg = err.to_string();
        assert!(
            msg.contains("OIDC JWKS prefetch failed"),
            "prefetch failure error expected: {msg}"
        );
        assert!(msg.contains(&jwks_uri), "names jwks_uri {jwks_uri}: {msg}");
        assert_eq!(
            server.recorded().len(),
            1,
            "accepted endpoint must be fetched exactly once"
        );
        server.shutdown().await;
    }

    #[tokio::test]
    async fn oidc_allow_internal_still_rejects_public_http() {
        let oidc = camel_config::config::OidcSecurityConfig {
            issuer: "https://issuer.example.com".into(),
            jwks_uri: Some("http://93.184.216.34/certs".into()),
            audience: vec!["my-client".into()],
            client_id: Some("my-client".into()),
            client_secret: None,
            token_endpoint: None,
            introspection_endpoint: None,
            allow_internal: true,
        };

        let err = match super::oidc_authenticator(&oidc, &camel_api::SsrfPolicy::AllowInternal)
            .await
        {
            Ok(_) => panic!("plain HTTP to a public IP must be rejected even with allow_internal"),
            Err(err) => err,
        };
        assert!(
            matches!(&err, camel_api::CamelError::Config(_)),
            "expected CamelError::Config, got: {err:?}"
        );
        let msg = err.to_string();
        assert!(msg.contains("public IP"), "names public IP: {msg}");
        assert!(
            msg.contains("HTTP not permitted"),
            "names plain-HTTP refusal: {msg}"
        );
    }

    #[test]
    fn oidc_policy_selection() {
        let base = |allow_internal: bool| camel_config::config::OidcSecurityConfig {
            issuer: "https://issuer.example.com".into(),
            jwks_uri: Some("https://issuer.example.com/certs".into()),
            audience: vec!["my-client".into()],
            client_id: Some("my-client".into()),
            client_secret: None,
            token_endpoint: None,
            introspection_endpoint: None,
            allow_internal,
        };

        assert_eq!(
            super::oidc_ssrf_policy(&base(false)),
            camel_api::SsrfPolicy::PublicHttpsOnly,
            "allow_internal = false must select PublicHttpsOnly"
        );
        assert_eq!(
            super::oidc_ssrf_policy(&base(true)),
            camel_api::SsrfPolicy::AllowInternal,
            "allow_internal = true must select AllowInternal"
        );
    }

    // -----------------------------------------------------------------------
    // native multi-credential store tests (task 2.2) — construct
    // `NativeAuthConfig` directly (not via TOML) with every field explicit.
    // Filter `native_auth` matches the submodule name.
    // -----------------------------------------------------------------------

    mod native_auth {
        fn native_config() -> camel_config::config::NativeAuthConfig {
            camel_config::config::NativeAuthConfig {
                subject: "dev-user".into(),
                issuer: None,
                bearer_token: None,
                api_key: None,
                roles: vec![],
                scopes: vec![],
                credentials: vec![],
            }
        }

        fn native_entry(
            subject: &str,
            secret_env: Option<&str>,
            secret: Option<&str>,
            roles: Vec<&str>,
        ) -> camel_config::config::NativeCredentialEntry {
            camel_config::config::NativeCredentialEntry {
                subject: subject.into(),
                secret_env: secret_env.map(String::from),
                secret: secret.map(String::from),
                roles: roles.into_iter().map(String::from).collect(),
                scopes: vec![],
            }
        }

        #[tokio::test]
        async fn multi_entry_store_builds() {
            let native = camel_config::config::NativeAuthConfig {
                credentials: vec![
                    native_entry("ops", None, Some("ops-token"), vec!["admin"]),
                    native_entry("svc", None, Some("svc-token"), vec!["service"]),
                ],
                ..native_config()
            };

            let auth = super::super::native_authenticator(&native).expect("store builds");
            let ops = auth.authenticate_bearer("ops-token").await.unwrap();
            assert_eq!(ops.subject, "ops");
            assert_eq!(ops.roles, vec!["admin".to_string()]);
            let svc = auth.authenticate_bearer("svc-token").await.unwrap();
            assert_eq!(svc.subject, "svc");
            assert_eq!(svc.roles, vec!["service".to_string()]);
        }

        #[tokio::test]
        async fn api_key_only_starts() {
            let native = camel_config::config::NativeAuthConfig {
                api_key: Some("k-1".into()),
                roles: vec!["reader".into()],
                ..native_config()
            };

            assert!(
                super::super::native_authenticator(&native).is_ok(),
                "api_key-only config must build the store"
            );
        }

        #[tokio::test]
        async fn legacy_scalar_unchanged() {
            let native = camel_config::config::NativeAuthConfig {
                bearer_token: Some("legacy-token".into()),
                roles: vec!["admin".into()],
                ..native_config()
            };

            let auth = super::super::native_authenticator(&native).unwrap();
            let principal = auth.authenticate_bearer("legacy-token").await.unwrap();
            assert_eq!(principal.subject, "dev-user");
            assert_eq!(principal.roles, vec!["admin".to_string()]);
        }

        #[tokio::test]
        async fn empty_native_config_fails() {
            let native = native_config();

            let err = match super::super::native_authenticator(&native) {
                Ok(_) => panic!("credential-less [security.native] must fail closed"),
                Err(err) => err,
            };
            assert!(
                err.to_string().contains("without any credential"),
                "unexpected error: {err}"
            );
        }

        #[tokio::test]
        async fn missing_secret_env_fails_closed() {
            let _env_guard = camel_component_api::test_support::EnvGuard::remove("AUTH_SVC_TOKEN");

            let native = camel_config::config::NativeAuthConfig {
                credentials: vec![native_entry("svc", Some("AUTH_SVC_TOKEN"), None, vec![])],
                ..native_config()
            };

            let err = match super::super::native_authenticator(&native) {
                Ok(_) => panic!("unset secret_env must fail closed"),
                Err(err) => err,
            };
            assert!(
                err.to_string().contains("AUTH_SVC_TOKEN"),
                "unexpected error: {err}"
            );
        }

        #[tokio::test]
        async fn entry_without_secret_errors_not_panics() {
            // Built directly, bypassing `validate_credentials` at config load.
            let native = camel_config::config::NativeAuthConfig {
                credentials: vec![native_entry("svc", None, None, vec![])],
                ..native_config()
            };

            let err = match super::super::native_authenticator(&native) {
                Ok(_) => panic!("entry without secret_env/secret must fail closed"),
                Err(err) => err,
            };
            assert!(
                err.to_string()
                    .contains("exactly one of secret_env or secret"),
                "unexpected error: {err}"
            );
        }
    }

    // -----------------------------------------------------------------------
    // Named-provider registration tests (task 3.3) — every configured
    // provider is registered (XOR removed). Filter `multi_provider` matches
    // the submodule name.
    // -----------------------------------------------------------------------

    mod multi_provider {
        use std::sync::Arc;

        use camel_api::security_policy::{
            AuthContext, AuthPrincipal, AuthorizationDecision, Principal, TransportId,
        };

        use super::{InMemoryJwks, TEST_RSA_PRIVATE_PEM, TEST_RSA_PUBLIC_PEM, oidc_config};

        struct CliPrincipal(Principal);

        impl AuthPrincipal for CliPrincipal {
            fn principal(&self) -> &Principal {
                &self.0
            }
            fn provider_id(&self) -> &str {
                "test"
            }
        }

        fn native_config_with_bearer(
            bearer_token: &str,
            roles: Vec<&str>,
        ) -> camel_config::config::NativeAuthConfig {
            camel_config::config::NativeAuthConfig {
                subject: "dev-user".into(),
                issuer: Some("native".into()),
                bearer_token: Some(bearer_token.into()),
                api_key: None,
                roles: roles.into_iter().map(String::from).collect(),
                scopes: vec![],
                credentials: vec![],
            }
        }

        fn oidc_auth_arc() -> Arc<dyn camel_auth::TokenAuthenticator> {
            let oidc = oidc_config(Some("https://issuer.example.com/certs"), None);
            let jwks: Arc<dyn camel_auth::JwksProvider> = Arc::new(InMemoryJwks {
                kid: "test-key".into(),
                public_pem: TEST_RSA_PUBLIC_PEM,
            });
            Arc::new(super::super::oidc_validator(&oidc, jwks))
        }

        fn exchange_with_bearer(token: &str) -> camel_api::Exchange {
            let mut msg = camel_api::Message::default();
            msg.set_header(
                "Authorization",
                serde_json::Value::String(format!("Bearer {token}")), // allow-secret: header name + token var, not a literal secret
            );
            camel_api::Exchange::new(msg)
        }

        fn admin_jwt() -> String {
            let now = chrono::Utc::now().timestamp() as u64;
            let claims = serde_json::json!({
                "sub": "user-123",
                "iss": "https://issuer.example.com",
                "aud": "my-client",
                "exp": now + 3600,
                "iat": now,
                "realm_access": { "roles": ["admin"] },
            });
            let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
            header.kid = Some("test-key".into());
            let key = jsonwebtoken::EncodingKey::from_rsa_pem(TEST_RSA_PRIVATE_PEM).unwrap();
            jsonwebtoken::encode(&header, &claims, &key).unwrap()
        }

        #[tokio::test]
        async fn native_only_registers_named() {
            let cfg: camel_config::config::CamelConfig = toml::from_str(
                r#"
        [security.native]
        subject = "dev-user"
        issuer = "native"
        bearer_token = "dev-token"
        "#,
            )
            .expect("config parses");

            let registry = Arc::new(std::sync::Mutex::new(camel_core::Registry::new()));
            let _registry_anchor = Arc::clone(&registry);
            let ctx = super::super::build_security_compile_context_from_config(&cfg, registry)
                .await
                .expect("security context builds");

            assert!(ctx.authenticator_for(Some("native")).unwrap().is_some());
        }

        #[tokio::test]
        async fn oidc_error_propagates() {
            let oidc = oidc_config(Some("https://127.0.0.1:1/certs"), None);
            let native = native_config_with_bearer("dev-token", vec![]);
            let security = camel_config::config::SecurityConfig {
                oidc: Some(oidc),
                native: Some(native),
                ..Default::default()
            };

            let err = match super::super::resolve_authenticators(&security).await {
                Ok(_) => panic!("broken oidc alongside valid native must abort resolution"),
                Err(err) => err,
            };
            assert!(
                err.to_string().contains("127.0.0.1"),
                "expected the oidc error, got: {err}"
            );
        }

        #[tokio::test]
        async fn sole_provider_back_compat() {
            let cfg: camel_config::config::CamelConfig = toml::from_str(
                r#"
        [security.native]
        subject = "dev-user"
        issuer = "native"
        bearer_token = "dev-token"
        "#,
            )
            .expect("config parses");

            let registry = Arc::new(std::sync::Mutex::new(camel_core::Registry::new()));
            let _registry_anchor = Arc::clone(&registry);
            let ctx = super::super::build_security_compile_context_from_config(&cfg, registry)
                .await
                .expect("security context builds");

            assert!(
                ctx.authenticator_for(Some("native")).unwrap().is_some(),
                "named provider must resolve"
            );
            assert!(
                ctx.authenticator_for(None).unwrap().is_some(),
                "sole named provider must resolve unnamed routes"
            );
        }

        #[tokio::test]
        async fn register_providers_registers_both() {
            let native_auth = super::super::native_authenticator(&native_config_with_bearer(
                "dev-token",
                vec!["admin"],
            ))
            .expect("native store builds");
            let oidc_auth = oidc_auth_arc();

            let ctx = super::super::register_providers(
                vec![
                    ("native".to_string(), native_auth),
                    ("oidc".to_string(), oidc_auth),
                ],
                std::collections::HashMap::new(),
            );

            assert!(ctx.authenticator_for(Some("native")).unwrap().is_some());
            assert!(ctx.authenticator_for(Some("oidc")).unwrap().is_some());

            let err = match ctx.authenticator_for(None) {
                Err(err) => err,
                Ok(_) => panic!("ambiguous named providers must error"),
            };
            assert!(err.contains("native"), "got: {err}");
            assert!(err.contains("oidc"), "got: {err}");
        }

        #[tokio::test]
        async fn mixed_providers_route_selection_e2e() {
            let native_auth = super::super::native_authenticator(&native_config_with_bearer(
                "dev-token",
                vec!["admin"],
            ))
            .expect("native store builds");
            let oidc_auth = oidc_auth_arc();

            let ctx = super::super::register_providers(
                vec![
                    ("native".to_string(), native_auth),
                    ("oidc".to_string(), oidc_auth),
                ],
                std::collections::HashMap::new(),
            );

            let yaml = r#"
routes:
  - id: route-native
    from: direct:start
    security_policy:
      roles: ["admin"]
      provider: "native"
    steps:
      - to: log:info
  - id: route-oidc
    from: direct:start
    security_policy:
      roles: ["admin"]
      provider: "oidc"
    steps:
      - to: log:info
"#;

            let native_authenticator = ctx
                .authenticator_for(Some("native"))
                .unwrap()
                .expect("native provider resolves");
            let oidc_authenticator = ctx
                .authenticator_for(Some("oidc"))
                .unwrap()
                .expect("oidc provider resolves");

            let defs = camel_dsl::parse_yaml_with_threshold_and_security(yaml, 1024, ctx)
                .expect("routes compile");
            assert_eq!(defs.len(), 2);

            let native_policy = defs[0].security_policy_config().expect("native policy");
            let oidc_policy = defs[1].security_policy_config().expect("oidc policy");

            // native token against route A (provider: native) -> granted (200).
            let principal = native_authenticator
                .authenticate_bearer("dev-token")
                .await
                .unwrap();
            let typed = CliPrincipal(principal);
            let auth = AuthContext {
                principal: &typed,
                transport: TransportId::Http,
            };
            let mut ex = exchange_with_bearer("dev-token");
            let decision = native_policy.policy.evaluate(&mut ex, &auth).await.unwrap();
            assert!(matches!(decision, AuthorizationDecision::Granted { .. }));

            // JWT against route B (provider: oidc) -> granted (200).
            let token = admin_jwt();
            let principal = oidc_authenticator
                .authenticate_bearer(&token)
                .await
                .unwrap();
            let typed = CliPrincipal(principal);
            let auth = AuthContext {
                principal: &typed,
                transport: TransportId::Http,
            };
            let mut ex = exchange_with_bearer(&token);
            let decision = oidc_policy.policy.evaluate(&mut ex, &auth).await.unwrap();
            assert!(matches!(decision, AuthorizationDecision::Granted { .. }));

            // native token against route B -> the oidc authenticator rejects it
            // (unauthenticated); provider isolation is the kernel's job, not
            // the policy's.
            let result = oidc_authenticator.authenticate_bearer("dev-token").await;
            assert!(
                matches!(result, Err(camel_api::CamelError::Unauthenticated(_))),
                "native token must not authenticate against the oidc provider, got: {result:?}"
            );
        }
    }
}
