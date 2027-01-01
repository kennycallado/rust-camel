use super::*;

use camel_api::security_policy::Principal;
use camel_auth::AuthnCache;
use camel_auth::AuthnCacheOptions;
use camel_auth::token_authenticator::AuthnRequest;

// ── Cross-binding dispatch (mission 865, bd rc-sit5f) ──
//
// The plan's audience binding is the single binding identity across
// authentication, the authn cache, and dispatch. Two pipelines compiled from
// definitions that share one provider but declare different route audiences
// must deny each other's carriers — a carrier from a cold authentication and a
// carrier returned by a warm authn-cache hit alike.

/// Scoped stub authenticator: counts every call and enforces the request-scoped
/// audience/issuer sets it is handed. The unbound-only `StubAuth` in the parent
/// module stays untouched, so the unbound-plan fixtures keep their shape.
struct ScopedCountingStubAuth {
    count: AtomicUsize,
    principal: Principal,
}

impl ScopedCountingStubAuth {
    fn new() -> Self {
        Self {
            count: AtomicUsize::new(0),
            principal: Principal {
                subject: "tester".into(),
                issuer: "https://a".into(),
                audience: vec!["aud-a".into()],
                scopes: vec![],
                roles: vec![],
                claims: serde_json::Value::Null,
            },
        }
    }
}

#[async_trait::async_trait]
impl TokenAuthenticator for ScopedCountingStubAuth {
    async fn authenticate_bearer(&self, _token: &str) -> Result<Principal, CamelError> {
        self.count.fetch_add(1, Ordering::SeqCst);
        Ok(self.principal.clone())
    }

    async fn authenticate(&self, req: AuthnRequest<'_>) -> Result<Principal, CamelError> {
        self.count.fetch_add(1, Ordering::SeqCst);
        if !req.accepted_issuers.is_empty()
            && !req
                .accepted_issuers
                .iter()
                .any(|i| i == &self.principal.issuer)
        {
            return Err(CamelError::Unauthenticated(format!(
                "principal issuer {:?} not in the accepted set",
                self.principal.issuer
            )));
        }
        if !req.audiences.is_empty()
            && !self
                .principal
                .audience
                .iter()
                .any(|a| req.audiences.contains(a))
        {
            return Err(CamelError::Unauthenticated(format!(
                "principal audience {:?} not in the accepted set",
                self.principal.audience
            )));
        }
        Ok(self.principal.clone())
    }
}

/// Registry holding `idp-a` bound to `{issuers: ["https://a"], audiences:
/// ["aud-a"]}`, authenticating through `auth` and sharing `cache` when given.
fn bound_providers(
    auth: Arc<dyn TokenAuthenticator>,
    cache: Option<Arc<AuthnCache>>,
) -> Arc<ProviderRegistry> {
    let registry = ProviderRegistry::new();
    registry.register(
        "idp-a",
        ProviderEntry {
            authenticator: auth,
            audience_binding: Some(AudienceBinding {
                issuers: vec!["https://a".into()],
                audiences: vec!["aud-a".into()],
            }),
        },
    );
    let registry = match cache {
        Some(cache) => registry.with_authn_cache(cache),
        None => registry,
    };
    Arc::new(registry)
}

/// `Authenticated` route on `http://127.0.0.1:0/aud` naming provider `idp-a`
/// over `providers`, with an optional route-level audience override.
fn bound_def(
    route_id: &str,
    audiences_override: Option<Vec<String>>,
    calls: &Arc<AtomicUsize>,
    providers: Arc<ProviderRegistry>,
    auth: Arc<dyn TokenAuthenticator>,
) -> RouteDefinition {
    let def = RouteDefinition::new("http://127.0.0.1:0/aud", vec![recording_first_step(calls)])
        .with_route_id(route_id)
        .with_security_authenticator(auth)
        .with_security_provider("idp-a")
        .with_provider_registry(providers);
    match audiences_override {
        Some(audiences) => def.with_security_audiences(audiences),
        None => def,
    }
}

/// Bearer credential as the HTTP transport extracts it from the header.
fn credentials(bearer: &str) -> ExtractedToken {
    ExtractedToken {
        token: bearer.to_string(),
        source: CredentialSource::AuthorizationHeader,
    }
}

#[tokio::test]
async fn compile_route_definition_two_pipelines_same_provider_different_audiences_denies_cross_binding_carrier()
 {
    let scoped = Arc::new(ScopedCountingStubAuth::new());
    let cache = Arc::new(AuthnCache::new(AuthnCacheOptions::default()));
    let registry = bound_providers(scoped.clone(), Some(cache));
    let auth: Arc<dyn TokenAuthenticator> = scoped.clone();
    let controller = swap_controller(Arc::new(Mutex::new(Registry::new())));

    let calls_a = Arc::new(AtomicUsize::new(0));
    let calls_b = Arc::new(AtomicUsize::new(0));
    let def_a = bound_def(
        "cross-binding-a",
        None,
        &calls_a,
        Arc::clone(&registry),
        Arc::clone(&auth),
    );
    let def_b = bound_def(
        "cross-binding-b",
        Some(vec!["aud-b".into()]),
        &calls_b,
        Arc::clone(&registry),
        auth,
    );

    let pipeline_a = controller
        .compile_route_definition(def_a)
        .expect("def_a must compile into a gated pipeline");
    let pipeline_b = controller
        .compile_route_definition(def_b)
        .expect("def_b must compile into a gated pipeline");

    // The identity `def_a` compiles to; pipeline A's admission below is what
    // proves the compiled plan equals this hand-built one.
    let plan_a = RouteSecurityPlan {
        access_mode: AccessMode::Authenticated,
        provider_ref: Some("idp-a".to_string()),
        transport: TransportId::Http,
        credential_sources: vec![CredentialSource::AuthorizationHeader],
        audience_binding: Some(AudienceBinding {
            issuers: vec!["https://a".into()],
            audiences: vec!["aud-a".into()],
        }),
    };

    let cold_carrier =
        camel_auth::kernel_authenticate(&plan_a, registry.as_ref(), &credentials("tok"))
            .await
            .expect("the bound provider must mint a principal under plan_a's binding");
    let warm_carrier =
        camel_auth::kernel_authenticate(&plan_a, registry.as_ref(), &credentials("tok"))
            .await
            .expect("the second call must hit the authn cache");
    assert_eq!(
        scoped.count.load(Ordering::SeqCst),
        1,
        "the second call must be a warm cache hit, not a second authenticator call"
    );
    assert_eq!(
        warm_carrier.audience_binding(),
        plan_a.audience_binding.as_ref(),
        "the cached carrier must still record the binding it was minted under"
    );

    // Pipeline A admits the carrier minted under its own binding.
    let mut exchange_a = Exchange::default();
    camel_auth::install_carrier(&mut exchange_a, &cold_carrier);
    let admitted = pipeline_a.oneshot(exchange_a).await;
    assert!(
        admitted.is_ok(),
        "pipeline A must admit the carrier minted under its own binding: {admitted:?}"
    );
    assert_eq!(
        calls_a.load(Ordering::SeqCst),
        1,
        "pipeline A's step must run exactly once for an admitted dispatch"
    );

    // Pipeline B declares `aud-b`, so the same provider's `aud-a` carrier is a
    // cross-binding replay. The warm-hit carrier carries the same `aud-a`
    // identity, so both carriers must be denied.
    for (label, carrier) in [("cold", &cold_carrier), ("warm-hit", &warm_carrier)] {
        let mut exchange = Exchange::default();
        camel_auth::install_carrier(&mut exchange, carrier);
        match pipeline_b.clone().oneshot(exchange).await {
            Err(CamelError::Unauthenticated(message)) => assert!(
                message.contains("audience binding"),
                "{label} cross-binding denial must name the audience binding, got: {message}"
            ),
            other => panic!(
                "pipeline B must deny the {label} carrier minted under aud-a, got: {other:?}"
            ),
        }
        assert_eq!(
            calls_b.load(Ordering::SeqCst),
            0,
            "the {label} denial must not reach pipeline B's step"
        );
    }
}
