use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::claims::{ClaimPaths, JsonPointerClaimsMapper};
use crate::credential_source::{CredentialSource, ExtractedToken};
use crate::jwks::{Jwk, JwksProvider};
use crate::jwt::LocalJwtValidator;
use crate::kernel::{enforce_dispatch, install_carrier, kernel_authenticate};
use crate::registry::{ProviderEntry, ProviderRegistry};
use crate::token_authenticator::AuthnRequest;
use crate::types::AuthError;
use camel_api::security_policy::{AccessMode, AudienceBinding, Principal, RouteSecurityPlan};
use camel_api::{CamelError, Exchange, Message};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

static TEST_RSA_PRIVATE_PEM: &[u8] = include_bytes!("../tests/fixtures/test_rsa_private.pem");
static TEST_RSA_PUBLIC_PEM: &[u8] = include_bytes!("../tests/fixtures/test_rsa_public.pem");

fn test_principal() -> Principal {
    Principal {
        subject: "svc-user".into(),
        issuer: "test".into(),
        audience: vec![],
        scopes: vec![],
        roles: vec![],
        claims: serde_json::Value::Null,
    }
}

/// Authenticator that counts calls and accepts or rejects every token.
struct CountingAuthenticator {
    count: AtomicUsize,
    accept: bool,
}

#[async_trait::async_trait]
impl crate::token_authenticator::TokenAuthenticator for CountingAuthenticator {
    async fn authenticate_bearer(&self, _token: &str) -> Result<Principal, CamelError> {
        self.count.fetch_add(1, Ordering::SeqCst);
        if self.accept {
            Ok(test_principal())
        } else {
            Err(CamelError::Unauthenticated("bad token".into()))
        }
    }
}

/// Counting authenticator that enforces request-scoped audience/issuer
/// constraints against a fixed principal. With `accept == false` it denies
/// every request, whatever the token and the request-scoped constraints.
struct ScopedCountingAuthenticator {
    count: AtomicUsize,
    accept: bool,
    principal: Principal,
}

#[async_trait::async_trait]
impl crate::token_authenticator::TokenAuthenticator for ScopedCountingAuthenticator {
    async fn authenticate_bearer(&self, _token: &str) -> Result<Principal, CamelError> {
        Ok(self.principal.clone())
    }

    async fn authenticate(&self, req: AuthnRequest<'_>) -> Result<Principal, CamelError> {
        self.count.fetch_add(1, Ordering::SeqCst);
        if !self.accept {
            return Err(CamelError::Unauthenticated("provider denies token".into()));
        }
        if !req.accepted_issuers.is_empty()
            && !req
                .accepted_issuers
                .iter()
                .any(|i| i == &self.principal.issuer)
        {
            return Err(CamelError::Unauthenticated(format!(
                "token issuer {:?} not in accepted set", // allow-secret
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
                "token audience {:?} not in accepted set", // allow-secret
                self.principal.audience
            )));
        }
        Ok(self.principal.clone())
    }
}

/// Counting wrapper around a real [`LocalJwtValidator`] that ALSO enforces
/// `exp` itself: jsonwebtoken's default 60 s leeway would otherwise accept
/// the token past its `exp`, which would mask the cache's expiry behavior.
struct CountingValidator {
    inner: LocalJwtValidator,
    count: AtomicUsize,
}

#[async_trait::async_trait]
impl crate::token_authenticator::TokenAuthenticator for CountingValidator {
    async fn authenticate_bearer(&self, token: &str) -> Result<Principal, CamelError> {
        self.count.fetch_add(1, Ordering::SeqCst);
        self.inner.authenticate_bearer(token).await
    }

    async fn authenticate(&self, req: AuthnRequest<'_>) -> Result<Principal, CamelError> {
        self.count.fetch_add(1, Ordering::SeqCst);
        let now_wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        if let Some(exp) = token_exp(req.token)
            && exp <= now_wall
        {
            return Err(CamelError::Unauthenticated("token expired".into()));
        }
        self.inner.authenticate(req).await
    }
}

/// Decode the `exp` claim (unix seconds) from a JWT payload without
/// signature verification (test-only helper).
fn token_exp(token: &str) -> Option<u64> {
    use base64::Engine;
    let payload = token.split('.').nth(1)?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&decoded).ok()?;
    claims.get("exp")?.as_u64()
}

struct MockJwks {
    kid: String,
    public_pem: &'static [u8],
}

#[async_trait::async_trait]
impl JwksProvider for MockJwks {
    async fn get_signing_keys(&self) -> Result<Vec<Jwk>, AuthError> {
        Ok(vec![Jwk {
            kid: self.kid.clone(),
            kty: "RSA".into(),
            alg: Some("RS256".into()),
            r#use: None,
            n: String::from_utf8_lossy(self.public_pem).into_owned(),
            e: "AQAB".into(),
        }])
    }

    async fn refresh(&self) -> Result<(), AuthError> {
        Ok(())
    }
}

fn jwt_validator(audience: Vec<&str>, issuer: &str) -> LocalJwtValidator {
    let mapper = Arc::new(JsonPointerClaimsMapper::new(ClaimPaths {
        subject: "/sub".into(),
        roles: vec!["/groups".into()],
        scopes: Some("/scope".into()),
    }));
    LocalJwtValidator::new(
        audience.iter().map(|s| s.to_string()).collect(),
        issuer.to_string(),
        Arc::new(MockJwks {
            kid: "test-key".into(),
            public_pem: TEST_RSA_PUBLIC_PEM,
        }),
        mapper,
    )
}

fn make_token(kid: &str, claims: &serde_json::Value) -> String {
    let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
    header.kid = Some(kid.to_string());
    let encoding_key = jsonwebtoken::EncodingKey::from_rsa_pem(TEST_RSA_PRIVATE_PEM).unwrap();
    jsonwebtoken::encode(&header, claims, &encoding_key).unwrap()
}

fn plan(
    provider_ref: &str,
    transport: TransportId,
    binding: Option<AudienceBinding>,
) -> RouteSecurityPlan {
    RouteSecurityPlan {
        access_mode: AccessMode::Authenticated,
        provider_ref: Some(provider_ref.to_string()),
        transport,
        credential_sources: vec![CredentialSource::AuthorizationHeader],
        audience_binding: binding,
    }
}

fn credentials(token: &str) -> ExtractedToken {
    ExtractedToken {
        token: token.to_string(),
        source: CredentialSource::AuthorizationHeader,
    }
}

/// Principal that satisfies `binding`: issued by the binding's single
/// issuer and carrying all of its audiences.
fn principal_for(binding: &AudienceBinding) -> Principal {
    Principal {
        subject: "svc-user".into(),
        issuer: binding.issuers.first().cloned().unwrap_or_default(),
        audience: binding.audiences.clone(),
        scopes: vec![],
        roles: vec![],
        claims: serde_json::Value::Null,
    }
}

/// Scoped counting authenticator that accepts every request matching
/// `binding`'s issuer and audiences.
fn accepting_scoped_authenticator(binding: &AudienceBinding) -> Arc<ScopedCountingAuthenticator> {
    Arc::new(ScopedCountingAuthenticator {
        count: AtomicUsize::new(0),
        accept: true,
        principal: principal_for(binding),
    })
}

fn cached_registry(
    accept: bool,
) -> (
    Arc<AuthnCache>,
    Arc<CountingAuthenticator>,
    ProviderRegistry,
) {
    let cache = Arc::new(AuthnCache::new(AuthnCacheOptions::default()));
    let auth = Arc::new(CountingAuthenticator {
        count: AtomicUsize::new(0),
        accept,
    });
    let registry = ProviderRegistry::new().with_authn_cache(cache.clone());
    registry.register(
        "idp-a",
        ProviderEntry {
            authenticator: auth.clone(),
            audience_binding: None,
        },
    );
    (cache, auth, registry)
}

#[tokio::test]
async fn cache_separates_providers() {
    let cache = Arc::new(AuthnCache::new(AuthnCacheOptions::default()));
    let binding = AudienceBinding {
        issuers: vec!["https://a".into()],
        audiences: vec!["api".into()],
    };
    let principal = Principal {
        subject: "svc-user".into(),
        issuer: "https://a".into(),
        audience: vec!["api".into()],
        scopes: vec![],
        roles: vec![],
        claims: serde_json::Value::Null,
    };
    let auth_a = Arc::new(ScopedCountingAuthenticator {
        count: AtomicUsize::new(0),
        accept: true,
        principal: principal.clone(),
    });
    let auth_b = Arc::new(ScopedCountingAuthenticator {
        count: AtomicUsize::new(0),
        accept: true,
        principal,
    });
    let registry = ProviderRegistry::new().with_authn_cache(cache.clone());
    registry.register(
        "idp-a",
        ProviderEntry {
            authenticator: auth_a.clone(),
            audience_binding: Some(binding.clone()),
        },
    );
    registry.register(
        "idp-b",
        ProviderEntry {
            authenticator: auth_b.clone(),
            audience_binding: Some(binding.clone()),
        },
    );

    let token = "same-token";
    let plan_a = plan("idp-a", TransportId::Http, Some(binding.clone()));
    let plan_b = plan("idp-b", TransportId::Http, Some(binding.clone()));

    kernel_authenticate(&plan_a, &registry, &credentials(token))
        .await
        .unwrap();
    kernel_authenticate(&plan_b, &registry, &credentials(token))
        .await
        .unwrap();

    assert_eq!(
        cache.len(),
        2,
        "provider is part of the key — identical binding+token must yield two entries"
    );
    assert_eq!(auth_a.count.load(Ordering::SeqCst), 1);
    assert_eq!(auth_b.count.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cache_separates_bindings() {
    // Same provider+transport+token, different audience bindings —
    // the binding is part of the key, so the 3.1 fail-closed
    // enforcement cannot regress via a cache collision.
    let cache = Arc::new(AuthnCache::new(AuthnCacheOptions::default()));
    let binding_a = AudienceBinding {
        issuers: vec!["https://a".into()],
        audiences: vec!["api-a".into()],
    };
    let binding_b = AudienceBinding {
        issuers: vec!["https://a".into()],
        audiences: vec!["api-b".into()],
    };
    let auth = Arc::new(ScopedCountingAuthenticator {
        count: AtomicUsize::new(0),
        accept: true,
        principal: Principal {
            subject: "svc-user".into(),
            issuer: "https://a".into(),
            audience: vec!["api-a".into(), "api-b".into()],
            scopes: vec![],
            roles: vec![],
            claims: serde_json::Value::Null,
        },
    });
    let registry = ProviderRegistry::new().with_authn_cache(cache.clone());
    registry.register(
        "idp-a",
        ProviderEntry {
            authenticator: auth.clone(),
            audience_binding: Some(binding_a.clone()),
        },
    );

    let token = "same-token";
    let plan_a = plan("idp-a", TransportId::Http, Some(binding_a));
    let plan_b = plan("idp-a", TransportId::Http, Some(binding_b));

    kernel_authenticate(&plan_a, &registry, &credentials(token))
        .await
        .unwrap();
    kernel_authenticate(&plan_b, &registry, &credentials(token))
        .await
        .unwrap();

    assert_eq!(
        cache.len(),
        2,
        "audiences/issuers are part of the key — different bindings must not collide"
    );
    assert_eq!(auth.count.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn warm_cache_hit_does_not_survive_provider_replacement() {
    let cache = Arc::new(AuthnCache::new(AuthnCacheOptions::default()));
    let binding = AudienceBinding {
        issuers: vec!["https://a".into()],
        audiences: vec!["aud-a".into()],
    };
    let plan_a = plan("idp-a", TransportId::Http, Some(binding.clone()));
    let token = "tok";

    let first = accepting_scoped_authenticator(&binding);
    let registry = ProviderRegistry::new().with_authn_cache(cache.clone());
    registry.register(
        "idp-a",
        ProviderEntry {
            authenticator: first.clone(),
            audience_binding: Some(binding.clone()),
        },
    );

    kernel_authenticate(&plan_a, &registry, &credentials(token))
        .await
        .expect("cold authentication against the accepting entry must succeed");
    kernel_authenticate(&plan_a, &registry, &credentials(token))
        .await
        .expect("warm cache hit against the unchanged entry must succeed");
    assert_eq!(
        first.count.load(Ordering::SeqCst),
        1,
        "second call against the unchanged entry must be served from the warm cache"
    );

    // Replace the provider under the same name with a denying entry that
    // carries the SAME binding: the only thing that changed is the entry
    // identity (its generation).
    let second = Arc::new(ScopedCountingAuthenticator {
        count: AtomicUsize::new(0),
        accept: false,
        principal: principal_for(&binding),
    });
    registry.register(
        "idp-a",
        ProviderEntry {
            authenticator: second.clone(),
            audience_binding: Some(binding.clone()),
        },
    );

    match kernel_authenticate(&plan_a, &registry, &credentials(token)).await {
        Err(CamelError::Unauthenticated(_)) => {}
        Ok(_) => {
            panic!("the warm grant minted by the replaced entry must not satisfy the replacement")
        }
        Err(other) => panic!("expected Unauthenticated, got: {other}"),
    }
    assert_eq!(
        second.count.load(Ordering::SeqCst),
        1,
        "the replacement must be consulted once: a cache miss on the new generation"
    );
    assert_eq!(
        first.count.load(Ordering::SeqCst),
        1,
        "the replaced entry must not be consulted again"
    );
    assert_eq!(
        cache.len(),
        1,
        "only the old-generation entry is cached; the denial is never inserted"
    );
}

#[tokio::test]
async fn generations_are_unique_across_registries_sharing_a_cache() {
    let cache = Arc::new(AuthnCache::new(AuthnCacheOptions::default()));
    let binding = AudienceBinding {
        issuers: vec!["https://a".into()],
        audiences: vec!["aud-a".into()],
    };
    let plan_a = plan("idp-a", TransportId::Http, Some(binding.clone()));
    let token = "tok";

    // Registry A accepts the token and warms the shared cache.
    let accepting = accepting_scoped_authenticator(&binding);
    let registry_a = ProviderRegistry::new().with_authn_cache(cache.clone());
    registry_a.register(
        "idp-a",
        ProviderEntry {
            authenticator: accepting.clone(),
            audience_binding: Some(binding.clone()),
        },
    );
    kernel_authenticate(&plan_a, &registry_a, &credentials(token))
        .await
        .expect("registry A's accepting entry must authenticate");
    assert_eq!(
        accepting.count.load(Ordering::SeqCst),
        1,
        "registry A's entry must be consulted once; the result is cached"
    );
    assert_eq!(cache.len(), 1, "the shared cache holds registry A's grant");

    // Registry B has the same provider name and the SAME binding, but a
    // denying entry, and shares the same AuthnCache.
    let denying = Arc::new(ScopedCountingAuthenticator {
        count: AtomicUsize::new(0),
        accept: false,
        principal: principal_for(&binding),
    });
    let registry_b = ProviderRegistry::new().with_authn_cache(cache.clone());
    registry_b.register(
        "idp-a",
        ProviderEntry {
            authenticator: denying.clone(),
            audience_binding: Some(binding.clone()),
        },
    );

    match kernel_authenticate(&plan_a, &registry_b, &credentials(token)).await {
        Err(CamelError::Unauthenticated(_)) => {}
        Ok(_) => {
            panic!("registry B must not be served the grant cached through registry A's entry")
        }
        Err(other) => panic!("expected Unauthenticated, got: {other}"),
    }
    assert_eq!(
        denying.count.load(Ordering::SeqCst),
        1,
        "registry B's entry must be consulted once: no cross-registry cache hit"
    );
    assert_eq!(
        accepting.count.load(Ordering::SeqCst),
        1,
        "registry A's entry must not be consulted through registry B"
    );
    assert_eq!(
        cache.len(),
        1,
        "the shared cache still holds only registry A's grant; the denial is never inserted"
    );
}

#[tokio::test]
async fn warm_cache_hit_carries_minted_binding_identity() {
    let cache = Arc::new(AuthnCache::new(AuthnCacheOptions::default()));
    let binding_a = AudienceBinding {
        issuers: vec!["https://a".into()],
        audiences: vec!["aud-a".into()],
    };
    let binding_b = AudienceBinding {
        issuers: vec!["https://a".into()],
        audiences: vec!["aud-b".into()],
    };
    let auth = Arc::new(ScopedCountingAuthenticator {
        count: AtomicUsize::new(0),
        accept: true,
        principal: Principal {
            subject: "svc-user".into(),
            issuer: "https://a".into(),
            audience: vec!["aud-a".into()],
            scopes: vec![],
            roles: vec![],
            claims: serde_json::Value::Null,
        },
    });
    let registry = ProviderRegistry::new().with_authn_cache(cache);
    registry.register(
        "idp-a",
        ProviderEntry {
            authenticator: auth.clone(),
            audience_binding: Some(binding_a.clone()),
        },
    );

    let plan_a = plan("idp-a", TransportId::Http, Some(binding_a.clone()));
    let plan_b = plan("idp-a", TransportId::Http, Some(binding_b));

    let cold = kernel_authenticate(&plan_a, &registry, &credentials("tok"))
        .await
        .expect("cold authentication should succeed");
    let warm = kernel_authenticate(&plan_a, &registry, &credentials("tok"))
        .await
        .expect("warm cache hit should succeed");

    assert_eq!(
        auth.count.load(Ordering::SeqCst),
        1,
        "second call must be served from the warm cache"
    );
    assert_eq!(cold.audience_binding(), Some(&binding_a));
    assert_eq!(warm.audience_binding(), Some(&binding_a));

    let mut exchange = Exchange::new(Message::default());
    install_carrier(&mut exchange, &warm);
    assert!(
        enforce_dispatch(&plan_a, &exchange).is_ok(),
        "carrier bound to plan_a's binding must satisfy plan_a"
    );
    match enforce_dispatch(&plan_b, &exchange) {
        Err(CamelError::Unauthenticated(msg)) => {
            assert!(
                msg.contains("audience binding"),
                "denial must name the binding mismatch: {msg}"
            );
        }
        Ok(()) => panic!("plan_b's different binding must deny plan_a's carrier"),
        Err(other) => panic!("expected Unauthenticated binding denial, got: {other}"),
    }
}

#[tokio::test]
async fn cache_key_distinguishes_absent_binding_from_empty_binding() {
    let (cache, auth, registry) = cached_registry(true);
    let token = "same-token";

    let unbound_plan = plan("idp-a", TransportId::Http, None);
    let empty_binding_plan = plan(
        "idp-a",
        TransportId::Http,
        Some(AudienceBinding {
            issuers: vec![],
            audiences: vec![],
        }),
    );

    kernel_authenticate(&unbound_plan, &registry, &credentials(token))
        .await
        .expect("unbound plan authenticates");
    kernel_authenticate(&empty_binding_plan, &registry, &credentials(token))
        .await
        .expect("explicit empty binding plan authenticates");

    assert_eq!(
        auth.count.load(Ordering::SeqCst),
        2,
        "absent binding and explicit empty binding must not collide in the cache"
    );
    assert_eq!(cache.len(), 2);
}

#[tokio::test]
async fn absent_plan_binding_against_bound_provider_rejects_before_cache_hit() {
    let (cache, auth, registry) = cached_registry(true);
    let unbound_plan = plan("idp-a", TransportId::Http, None);
    let token = "tok";

    kernel_authenticate(&unbound_plan, &registry, &credentials(token))
        .await
        .expect("unbound plan against unbound provider authenticates");
    assert_eq!(auth.count.load(Ordering::SeqCst), 1);
    assert_eq!(cache.len(), 1);

    let binding = AudienceBinding {
        issuers: vec!["https://a".into()],
        audiences: vec!["aud-a".into()],
    };
    registry.register(
        "idp-a",
        ProviderEntry {
            authenticator: auth.clone(),
            audience_binding: Some(binding),
        },
    );

    let result = kernel_authenticate(&unbound_plan, &registry, &credentials(token)).await;
    match result {
        Err(CamelError::Unauthenticated(msg)) => {
            assert!(
                msg.contains("no audience binding"),
                "rejection must name the absent plan binding: {msg}"
            );
        }
        Ok(_) => panic!("absent plan binding against a bound provider must be rejected"),
        Err(other) => panic!("expected Unauthenticated, got: {other}"),
    }
    assert_eq!(
        auth.count.load(Ordering::SeqCst),
        1,
        "rejection must happen before any cache hit or provider call"
    );
    assert_eq!(
        cache.len(),
        1,
        "the pre-existing cache entry stays and nothing is inserted"
    );
}

#[tokio::test]
async fn cache_separates_transports() {
    let (cache, auth, registry) = cached_registry(true);
    let token = "same-token";

    let plan_http = plan("idp-a", TransportId::Http, None);
    let plan_ws = plan("idp-a", TransportId::Ws, None);

    kernel_authenticate(&plan_http, &registry, &credentials(token))
        .await
        .unwrap();
    kernel_authenticate(&plan_ws, &registry, &credentials(token))
        .await
        .unwrap();

    assert_eq!(
        cache.len(),
        2,
        "transport is part of the key — same provider+token on Http and Ws must yield two entries"
    );
    assert_eq!(auth.count.load(Ordering::SeqCst), 2);
}

#[test]
fn cache_key_debug_redacts_token() {
    let key = AuthnCacheKey::new(
        "idp-a",
        &["api".to_string()],
        &["https://a".to_string()],
        TransportId::Http,
        "super-secret-token-value",
    );
    let debug = format!("{key:?}");
    assert!(
        !debug.contains("super-secret-token-value"),
        "Debug must not leak the token: {debug}"
    );
    assert!(
        debug.contains("[hash]"),
        "Debug must show the redaction marker: {debug}"
    );
}

#[tokio::test]
async fn denials_not_cached() {
    let (cache, auth, registry) = cached_registry(false);
    let plan = plan("idp-a", TransportId::Http, None);
    let token = "wrong-token";

    let r1 = kernel_authenticate(&plan, &registry, &credentials(token)).await;
    let r2 = kernel_authenticate(&plan, &registry, &credentials(token)).await;

    assert!(matches!(r1, Err(CamelError::Unauthenticated(_))));
    assert!(matches!(r2, Err(CamelError::Unauthenticated(_))));
    assert_eq!(
        auth.count.load(Ordering::SeqCst),
        2,
        "denials must not be cached — the provider is called every time"
    );
    assert_eq!(cache.len(), 0, "denials are never inserted");
}

/// Cache lifetime is capped by the token's `exp`: paused time advancing
/// past `exp - now` expires the entry with no wall-clock sleep.
#[tokio::test(start_paused = true)]
async fn token_exp_caps_cache_lifetime_under_paused_time() {
    // JWT with exp 5s ahead: the cache entry lifetime is min(ttl, exp - now).
    let now = chrono::Utc::now().timestamp() as u64;
    let claims = json!({
        "sub": "user-1",
        "iss": "https://a",
        "aud": "api",
        "exp": now + 5,
        "iat": now,
    });
    let token = make_token("test-key", &claims);

    let mut cache = AuthnCache::new(AuthnCacheOptions::default());
    cache.clock = Arc::new(|| tokio::time::Instant::now().into_std());
    let cache = Arc::new(cache);
    let counting = Arc::new(CountingValidator {
        inner: jwt_validator(vec!["api"], "https://a"),
        count: AtomicUsize::new(0),
    });
    let binding = AudienceBinding {
        issuers: vec!["https://a".into()],
        audiences: vec!["api".into()],
    };
    let registry = ProviderRegistry::new().with_authn_cache(cache.clone());
    registry.register(
        "idp-a",
        ProviderEntry {
            authenticator: counting.clone(),
            audience_binding: Some(binding.clone()),
        },
    );
    let plan = plan("idp-a", TransportId::Http, Some(binding));

    // First call: authenticates and is cached with lifetime min(30s, ~5s).
    let p1 = kernel_authenticate(&plan, &registry, &credentials(&token))
        .await
        .unwrap();
    assert_eq!(p1.provider_id(), "idp-a");
    assert_eq!(counting.count.load(Ordering::SeqCst), 1);

    // Advance paused time past exp - now: the hit re-check must miss and
    // the provider must be called again.
    tokio::time::advance(Duration::from_secs(6)).await;

    kernel_authenticate(&plan, &registry, &credentials(&token))
        .await
        .unwrap();
    assert_eq!(
        counting.count.load(Ordering::SeqCst),
        2,
        "cache entry capped by token exp must expire under paused time"
    );
}

/// Configured TTL expiry is driven by the injected monotonic clock:
/// paused time advances past the TTL with no wall-clock sleep.
#[tokio::test(start_paused = true)]
async fn configured_ttl_expires_under_paused_time() {
    let mut cache = AuthnCache::new(AuthnCacheOptions {
        ttl: Duration::from_secs(30),
        ..AuthnCacheOptions::default()
    });
    cache.clock = Arc::new(|| tokio::time::Instant::now().into_std());
    let cache = Arc::new(cache);
    let auth = Arc::new(CountingAuthenticator {
        count: AtomicUsize::new(0),
        accept: true,
    });
    let registry = ProviderRegistry::new().with_authn_cache(cache);
    registry.register(
        "idp-a",
        ProviderEntry {
            authenticator: auth.clone(),
            audience_binding: None,
        },
    );
    let plan = plan("idp-a", TransportId::Http, None);
    let token = "cache-ttl-token";

    kernel_authenticate(&plan, &registry, &credentials(token))
        .await
        .unwrap();
    assert_eq!(auth.count.load(Ordering::SeqCst), 1);

    tokio::time::advance(Duration::from_secs(29)).await;
    kernel_authenticate(&plan, &registry, &credentials(token))
        .await
        .unwrap();
    assert_eq!(
        auth.count.load(Ordering::SeqCst),
        1,
        "entry within the configured TTL must be served from cache"
    );

    tokio::time::advance(Duration::from_secs(2)).await;
    kernel_authenticate(&plan, &registry, &credentials(token))
        .await
        .unwrap();
    assert_eq!(
        auth.count.load(Ordering::SeqCst),
        2,
        "entry past the configured TTL must be re-authenticated"
    );
}
