//! Probe P-28 / regression for alert #28 (mission 865, bd rc-sit5f).
//!
//! A server route (`from: http://...`) YAML document with the roles form,
//! `provider: native`, and `audiences: [x]` is parsed through the native
//! security compile context and staged through the route controller. The
//! consumer captures the compiled `SecurityContext` (plan + providers), and
//! `kernel_authenticate` runs against that real compiled plan.
//!
//! Before the fix the native credential with an empty principal audience is
//! accepted (red); after the fix it must fail closed.
#![cfg(feature = "security")]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use camel_api::security_policy::{
    AccessMode, AudienceBinding, AuthPrincipal, CredentialSource, Principal, RouteSecurityPlan,
};
use camel_api::{BoxProcessor, CamelError, IdentityProcessor, RouteController};
use camel_auth::StaticTokenAuthenticator;
use camel_auth::credential_source::ExtractedToken;
use camel_auth::kernel::kernel_authenticate;
use camel_auth::native_auth::{NativeCredential, NativeCredentialSecret, NativeCredentialStore};
use camel_component_api::{
    Component, ComponentContext, ConcurrencyModel, Consumer, ConsumerContext, ConsumerStartupMode,
    Endpoint, ProducerContext, RuntimeObservability, SecurityContext,
};
use camel_core::Registry;
use camel_core::route_controller::DefaultRouteController;
use camel_dsl::{SecurityCompileContext, parse_yaml_with_threshold_and_security};

const ROUTE_YAML: &str = r#"
routes:
  - id: route-native-aud
    from: http://127.0.0.1:0/api
    security_policy:
      roles: ["admin"]
      provider: "native"
      audiences: ["x"]
    steps:
      - to: log:info
"#;

/// Probe `http` component whose consumer captures the delivered
/// `SecurityContext` (compiled plan + provider registry).
struct CapturingComponent {
    slot: Arc<Mutex<Option<SecurityContext>>>,
}

impl Component for CapturingComponent {
    fn scheme(&self) -> &str {
        "http"
    }

    fn create_endpoint(
        &self,
        uri: &str,
        _ctx: &dyn ComponentContext,
    ) -> Result<Box<dyn Endpoint>, CamelError> {
        Ok(Box::new(CapturingEndpoint {
            uri: uri.to_string(),
            slot: Arc::clone(&self.slot),
        }))
    }
}

struct CapturingEndpoint {
    uri: String,
    slot: Arc<Mutex<Option<SecurityContext>>>,
}

impl Endpoint for CapturingEndpoint {
    fn uri(&self) -> &str {
        &self.uri
    }

    fn create_consumer(
        &self,
        _rt: Arc<dyn RuntimeObservability>,
    ) -> Result<Box<dyn Consumer>, CamelError> {
        Ok(Box::new(CapturingConsumer {
            slot: Arc::clone(&self.slot),
        }))
    }

    fn create_producer(
        &self,
        _rt: Arc<dyn RuntimeObservability>,
        _ctx: &ProducerContext,
    ) -> Result<BoxProcessor, CamelError> {
        Ok(BoxProcessor::new(IdentityProcessor))
    }
}

struct CapturingConsumer {
    slot: Arc<Mutex<Option<SecurityContext>>>,
}

#[async_trait]
impl Consumer for CapturingConsumer {
    async fn start(&mut self, ctx: ConsumerContext) -> Result<(), CamelError> {
        ctx.mark_ready();
        Ok(())
    }

    async fn stop(&mut self) -> Result<(), CamelError> {
        Ok(())
    }

    fn concurrency_model(&self) -> ConcurrencyModel {
        ConcurrencyModel::Concurrent { max: None }
    }

    fn startup_mode(&self) -> ConsumerStartupMode {
        ConsumerStartupMode::Explicit
    }

    fn set_security_context(&mut self, ctx: SecurityContext) {
        *self.slot.lock().expect("capture slot lock") = Some(ctx);
    }
}

fn native_config() -> camel_config::config::CamelConfig {
    toml::from_str(
        r#"
        [security.native]
        subject = "dev-user"
        issuer = "native"
        bearer_token = "dev-token"
        roles = ["admin"]
        "#,
    )
    .expect("native config parses")
}

/// Stage the YAML server route through the controller and return the
/// `SecurityContext` delivered to its consumer.
async fn stage_yaml(ctx: SecurityCompileContext) -> SecurityContext {
    let defs =
        parse_yaml_with_threshold_and_security(ROUTE_YAML, 1024, ctx).expect("route YAML compiles");
    assert_eq!(defs.len(), 1, "fixture authors exactly one route");
    let def = defs.into_iter().next().expect("one route");

    let slot: Arc<Mutex<Option<SecurityContext>>> = Arc::new(Mutex::new(None));
    let components = Arc::new(Mutex::new(Registry::new()));
    {
        let mut guard = components.lock().expect("component registry lock");
        guard.register(Arc::new(CapturingComponent {
            slot: Arc::clone(&slot),
        }));
        guard.register(Arc::new(camel_component_log::LogComponent::new()));
    }

    let mut controller = DefaultRouteController::new(
        components,
        Arc::new(camel_api::NoopPlatformService::default()),
    );
    controller
        .add_route(def)
        .await
        .expect("staging compiles the route plan");
    controller
        .start_route("route-native-aud")
        .await
        .expect("route starts and delivers its security context");
    controller
        .stop_route("route-native-aud")
        .await
        .expect("route stops");

    slot.lock()
        .expect("capture slot lock")
        .take()
        .expect("consumer must have captured the security context")
}

fn credentials(token: &str) -> ExtractedToken {
    ExtractedToken {
        token: token.to_string(),
        source: CredentialSource::AuthorizationHeader,
    }
}

fn captured_plan(ctx: &SecurityContext) -> &RouteSecurityPlan {
    ctx.plan
        .as_ref()
        .expect("captured security context carries a plan")
}

#[tokio::test]
async fn staged_yaml_native_audiences_rejects_empty_audience_credential() {
    let cfg = native_config();
    let registry = Arc::new(Mutex::new(Registry::new()));
    let compile_ctx =
        camel_bundles::security_boot::build_security_compile_context_from_config(&cfg, registry)
            .await
            .expect("security context builds");

    let captured = stage_yaml(compile_ctx).await;
    let plan = captured_plan(&captured);
    assert!(
        matches!(plan.access_mode, AccessMode::Authorized(_)),
        "roles form compiles an Authorized plan, got: {:?}",
        plan.access_mode
    );
    assert_eq!(plan.provider_ref.as_deref(), Some("native"));
    assert_eq!(
        plan.audience_binding,
        Some(AudienceBinding {
            issuers: vec![],
            audiences: vec!["x".to_string()],
        }),
        "native reservation binding with route audiences override"
    );

    let providers = captured
        .providers
        .as_ref()
        .expect("captured security context carries providers");
    let result = kernel_authenticate(plan, providers.as_ref(), &credentials("dev-token")).await;
    match result {
        Err(CamelError::Unauthenticated(msg)) => assert!(
            msg.contains("audience"),
            "denial must name the audience constraint, got: {msg}"
        ),
        Err(other) => panic!("expected CamelError::Unauthenticated, got: {other:?}"),
        Ok(_) => panic!(
            "native credential with empty principal audience must NOT satisfy audiences [x]; got Ok"
        ),
    }
}

#[tokio::test]
async fn staged_yaml_native_audiences_accepts_matching_audience_credential() {
    let store = NativeCredentialStore::try_new(vec![
        NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: "match-token".to_string().into(),
            },
            principal: Principal {
                subject: "match-user".to_string(),
                issuer: "native".to_string(),
                audience: vec!["x".to_string()],
                scopes: vec![],
                roles: vec!["admin".to_string()],
                claims: serde_json::json!({}),
            },
        },
        NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: "empty-token".to_string().into(),
            },
            principal: Principal {
                subject: "empty-user".to_string(),
                issuer: "native".to_string(),
                audience: vec![],
                scopes: vec![],
                roles: vec!["admin".to_string()],
                claims: serde_json::json!({}),
            },
        },
    ])
    .expect("native store builds");

    let compile_ctx = SecurityCompileContext::default()
        .with_named_authenticator("native", Arc::new(StaticTokenAuthenticator::new(store)))
        .with_provider_binding(
            "native",
            AudienceBinding {
                issuers: vec![],
                audiences: vec![],
            },
        );

    let captured = stage_yaml(compile_ctx).await;
    let plan = captured_plan(&captured);
    assert_eq!(
        plan.audience_binding,
        Some(AudienceBinding {
            issuers: vec![],
            audiences: vec!["x".to_string()],
        }),
        "native reservation binding with route audiences override"
    );
    let providers = captured
        .providers
        .as_ref()
        .expect("captured security context carries providers");

    let matched = kernel_authenticate(plan, providers.as_ref(), &credentials("match-token"))
        .await
        .expect("principal audience [x] satisfies audiences [x]");
    assert_eq!(matched.principal().subject, "match-user");

    let rejected = kernel_authenticate(plan, providers.as_ref(), &credentials("empty-token")).await;
    match rejected {
        Err(CamelError::Unauthenticated(msg)) => assert!(
            msg.contains("audience"),
            "denial must name the audience constraint, got: {msg}"
        ),
        Err(other) => panic!("expected CamelError::Unauthenticated, got: {other:?}"),
        Ok(_) => panic!("empty principal audience must be rejected against audiences [x]"),
    }
}
