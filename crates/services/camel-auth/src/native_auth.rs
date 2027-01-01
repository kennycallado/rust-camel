use async_trait::async_trait;
use camel_api::CamelError;
use camel_api::security_policy::Principal;
use std::fmt;
use tracing::warn;
use zeroize::Zeroizing;

use crate::token_authenticator::AuthnRequest;

pub struct NativeCredential {
    pub secret: NativeCredentialSecret,
    pub principal: Principal,
}

/// ADR-0051 credential boundary: manual-redaction
#[derive(Clone)]
pub enum NativeCredentialSecret {
    Env { name: String },
    Plaintext { value: Zeroizing<String> },
}

/// ADR-0051 credential boundary: manual-redaction
#[derive(Clone)]
struct ResolvedCredential {
    secret_value: Zeroizing<String>,
    principal: Principal,
}

pub struct NativeCredentialStore {
    credentials: Vec<ResolvedCredential>,
}

impl fmt::Debug for NativeCredentialSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NativeCredentialSecret::Env { name } => {
                write!(f, "Env {{ name: \"{name}\" }}") // allow-secret
            }
            NativeCredentialSecret::Plaintext { .. } => {
                write!(f, "Plaintext {{ value: \"[REDACTED]\" }}") // allow-secret
            }
        }
    }
}

impl fmt::Debug for NativeCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeCredential")
            .field("secret", &self.secret)
            .field("principal", &self.principal.subject)
            .finish()
    }
}

impl fmt::Debug for ResolvedCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedCredential")
            .field("secret_value", &"[REDACTED]")
            .field("principal", &self.principal.subject)
            .finish()
    }
}

impl fmt::Debug for NativeCredentialStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeCredentialStore")
            .field("credential_count", &self.credentials.len())
            .finish()
    }
}

/// Defense-in-depth: reject credentials that still carry unresolved
/// placeholder markers (`{{` or `${`) at the authenticator boundary.
pub fn ensure_no_placeholder_markers(secret: &str) -> Result<(), CamelError> {
    if secret.contains("{{") || secret.contains("${") {
        return Err(CamelError::Config(
            "credential contains unresolved placeholder marker: {{ or ${".to_string(),
        ));
    }
    Ok(())
}

impl NativeCredentialStore {
    pub fn try_new(credentials: Vec<NativeCredential>) -> Result<Self, CamelError> {
        let mut resolved = Vec::with_capacity(credentials.len());
        for c in credentials {
            let secret_value = match &c.secret {
                NativeCredentialSecret::Env { name } => {
                    let val = std::env::var(name).map_err(|_| {
                        CamelError::Config(format!("native auth env var not set: {name}"))
                    })?;
                    if val.is_empty() {
                        return Err(CamelError::Config(format!(
                            "native auth env var is empty: {name}"
                        )));
                    }
                    Zeroizing::new(val)
                }
                NativeCredentialSecret::Plaintext { value } => {
                    if value.is_empty() {
                        return Err(CamelError::Config(
                            "native auth plaintext secret is empty".into(),
                        ));
                    }
                    warn!("native credential uses plaintext secret — use env vars in production");
                    value.clone()
                }
            };
            ensure_no_placeholder_markers(secret_value.as_str())?;
            resolved.push(ResolvedCredential {
                secret_value,
                principal: c.principal,
            });
        }
        Ok(Self {
            credentials: resolved,
        })
    }

    pub fn lookup(&self, presented: &str) -> Option<&Principal> {
        if presented.is_empty() {
            return None;
        }
        for c in &self.credentials {
            let a = c.secret_value.as_bytes();
            let b = presented.as_bytes();
            let mut acc: u8 = if a.len() != b.len() { 1 } else { 0 };
            let max_len = a.len().max(b.len());
            for i in 0..max_len {
                let x = if i < a.len() { a[i] } else { 0 };
                let y = if i < b.len() { b[i] } else { 0 };
                acc |= x ^ y;
            }
            if acc == 0 {
                return Some(&c.principal);
            }
        }
        None
    }
}

pub struct StaticTokenAuthenticator {
    store: NativeCredentialStore,
}

impl fmt::Debug for StaticTokenAuthenticator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StaticTokenAuthenticator")
            .field("store", &"[REDACTED]")
            .finish()
    }
}

impl StaticTokenAuthenticator {
    pub fn new(store: NativeCredentialStore) -> Self {
        Self { store }
    }
}

#[async_trait]
impl crate::TokenAuthenticator for StaticTokenAuthenticator {
    async fn authenticate_bearer(&self, token: &str) -> Result<Principal, CamelError> {
        self.store
            .lookup(token)
            .cloned()
            .ok_or_else(|| CamelError::Unauthenticated("invalid credential".into()))
    }

    async fn authenticate(&self, req: AuthnRequest<'_>) -> Result<Principal, CamelError> {
        if req.audiences.is_empty() && req.accepted_issuers.is_empty() {
            return self.authenticate_bearer(req.token).await;
        }

        let principal = self.authenticate_bearer(req.token).await?;

        if !req.accepted_issuers.is_empty()
            && !req.accepted_issuers.iter().any(|i| i == &principal.issuer)
        {
            return Err(CamelError::Unauthenticated(format!(
                "token issuer {:?} not in accepted set", // allow-secret
                principal.issuer
            )));
        }

        if !req.audiences.is_empty()
            && !principal.audience.iter().any(|a| req.audiences.contains(a))
        {
            return Err(CamelError::Unauthenticated(format!(
                "token audience {:?} not in accepted set", // allow-secret
                principal.audience
            )));
        }

        Ok(principal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TokenAuthenticator;
    use crate::built_in::RolePolicy;
    use crate::built_in::ScopePolicy;
    use camel_api::security_policy::{AuthContext, AuthPrincipal, SecurityPolicy, TransportId};
    use camel_api::{Exchange, Message};

    fn test_principal(subject: &str, roles: Vec<&str>, scopes: Vec<&str>) -> Principal {
        Principal {
            subject: subject.to_string(),
            issuer: "native".to_string(),
            audience: vec![],
            scopes: scopes.iter().map(|s| s.to_string()).collect(),
            roles: roles.iter().map(|s| s.to_string()).collect(),
            claims: serde_json::Value::Null,
        }
    }

    struct TestPrincipal(Principal);

    impl AuthPrincipal for TestPrincipal {
        fn principal(&self) -> &Principal {
            &self.0
        }
        fn provider_id(&self) -> &str {
            "test"
        }
    }

    fn auth_ctx<'a>(principal: &'a TestPrincipal) -> AuthContext<'a> {
        AuthContext {
            principal,
            transport: TransportId::Http,
        }
    }

    #[test]
    fn test_store_finds_matching_plaintext_credential() {
        let store = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: Zeroizing::new("secret-key-123".to_string()),
            },
            principal: test_principal("admin", vec!["admin"], vec![]),
        }])
        .unwrap();
        let found = store.lookup("secret-key-123");
        assert!(found.is_some());
        assert_eq!(found.unwrap().subject, "admin");
    }

    #[test]
    fn test_store_returns_none_on_no_match() {
        let store = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: Zeroizing::new("secret-key-123".to_string()),
            },
            principal: test_principal("admin", vec!["admin"], vec![]),
        }])
        .unwrap();
        let found = store.lookup("wrong-key");
        assert!(found.is_none());
    }

    #[test]
    fn test_store_returns_none_on_empty_input() {
        let store = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: Zeroizing::new("secret-key-123".to_string()),
            },
            principal: test_principal("admin", vec!["admin"], vec![]),
        }])
        .unwrap();
        let found = store.lookup("");
        assert!(found.is_none());
    }

    #[test]
    fn test_store_resolves_env_var() {
        let key = format!("TEST_NATIVE_AUTH_KEY_{}", std::process::id());
        // env-guard-exception: camel-auth cannot depend on camel-component-api
        // (component-api depends on camel-auth: publish cycle), so the canonical
        // EnvGuard is unavailable in this crate's unit tests.
        unsafe { std::env::set_var(&key, "env-secret-value") };
        let store = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Env { name: key.clone() },
            principal: test_principal("env-user", vec!["user"], vec![]),
        }])
        .unwrap();
        let found = store.lookup("env-secret-value");
        assert!(found.is_some());
        assert_eq!(found.unwrap().subject, "env-user");
        // env-guard-exception: same publish-cycle constraint; remove the
        // test-only variable without an EnvGuard.
        unsafe { std::env::remove_var(&key) };
    }

    #[test]
    fn test_store_rejects_missing_env_var() {
        let result = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Env {
                name: "SURELY_MISSING_ENV_VAR_XYZ_12345".to_string(),
            },
            principal: test_principal("bad", vec![], vec![]),
        }]);
        assert!(result.is_err());
    }

    #[test]
    fn test_store_rejects_empty_plaintext() {
        let result = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: Zeroizing::new("".to_string()),
            },
            principal: test_principal("bad", vec![], vec![]),
        }]);
        assert!(result.is_err());
    }

    #[test]
    fn test_store_accepts_plaintext_for_dev() {
        let store = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: Zeroizing::new("insecure".to_string()),
            },
            principal: test_principal("dev", vec![], vec![]),
        }])
        .unwrap();
        assert!(store.lookup("insecure").is_some());
    }

    #[test]
    fn store_rejects_marker_secret() {
        let result = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: Zeroizing::new("{{env:X}}".to_string()),
            },
            principal: test_principal("bad", vec![], vec![]),
        }]);
        let err = match result {
            Ok(_) => panic!("marker secret must be rejected"),
            Err(err) => err,
        };
        assert!(
            err.to_string().contains("marker"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn store_accepts_clean_secret() {
        let store = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: Zeroizing::new("clean-secret-value".to_string()),
            },
            principal: test_principal("clean-user", vec![], vec![]),
        }])
        .unwrap();
        let found = store.lookup("clean-secret-value");
        assert!(found.is_some());
        assert_eq!(found.unwrap().subject, "clean-user");
    }

    #[test]
    fn store_guard_rejects_new_syntax_marker() {
        let result = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: Zeroizing::new("x${env:y}z".to_string()),
            },
            principal: test_principal("bad", vec![], vec![]),
        }]);
        let err = match result {
            Ok(_) => panic!("marker secret must be rejected"),
            Err(err) => err,
        };
        assert!(
            err.to_string().contains("marker"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn store_guard_accepts_clean_secrets() {
        // standalone escape result — lone `$` must not be treated as a marker
        let store_a = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: Zeroizing::new("a$b".to_string()),
            },
            principal: test_principal("dollar-user", vec![], vec![]),
        }]);
        assert!(
            store_a.is_ok(),
            "store guard must accept secret with lone $: {:?}",
            store_a.err()
        );

        // normal opaque token — no markers at all
        let store_b = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: Zeroizing::new("opaque-token-xyz-123".to_string()),
            },
            principal: test_principal("token-user", vec![], vec![]),
        }]);
        assert!(
            store_b.is_ok(),
            "store guard must accept normal opaque token: {:?}",
            store_b.err()
        );
    }

    #[tokio::test]
    async fn test_static_token_authenticator_valid_token() {
        let store = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: Zeroizing::new("my-bearer-token".to_string()),
            },
            principal: test_principal("svc-account", vec!["service"], vec![]),
        }])
        .unwrap();
        let auth = StaticTokenAuthenticator::new(store);
        let result = auth.authenticate_bearer("my-bearer-token").await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap().subject, "svc-account");
    }

    #[tokio::test]
    async fn test_static_token_authenticator_invalid_token() {
        let store = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: Zeroizing::new("my-bearer-token".to_string()),
            },
            principal: test_principal("svc-account", vec!["service"], vec![]),
        }])
        .unwrap();
        let auth = StaticTokenAuthenticator::new(store);
        let result = auth.authenticate_bearer("wrong-token").await;
        assert!(result.is_err());
        match result.unwrap_err() {
            CamelError::Unauthenticated(msg) => {
                assert!(msg.contains("invalid credential"))
            }
            e => panic!("expected Unauthenticated, got: {e:?}"),
        }
    }

    #[tokio::test]
    async fn test_static_token_works_with_role_policy() {
        let store = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: Zeroizing::new("test-token".to_string()),
            },
            principal: test_principal("admin-user", vec!["admin"], vec![]),
        }])
        .unwrap();
        let authenticator: std::sync::Arc<dyn TokenAuthenticator> =
            std::sync::Arc::new(StaticTokenAuthenticator::new(store));
        let principal = authenticator
            .authenticate_bearer("test-token")
            .await
            .unwrap();
        let typed = TestPrincipal(principal);
        let policy = RolePolicy::new(vec!["admin".to_string()], true);
        let mut exchange = Exchange::new(Message::default());
        let auth = auth_ctx(&typed);
        let decision = policy.evaluate(&mut exchange, &auth).await.unwrap();
        assert!(matches!(
            decision,
            camel_api::security_policy::AuthorizationDecision::Granted { .. }
        ));
    }

    #[tokio::test]
    async fn test_static_token_works_with_scope_policy() {
        let store = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: Zeroizing::new("scoped-token".to_string()),
            },
            principal: test_principal("reader", vec![], vec!["api:read"]),
        }])
        .unwrap();
        let authenticator: std::sync::Arc<dyn TokenAuthenticator> =
            std::sync::Arc::new(StaticTokenAuthenticator::new(store));
        let principal = authenticator
            .authenticate_bearer("scoped-token")
            .await
            .unwrap();
        let typed = TestPrincipal(principal);
        let policy = ScopePolicy::new(vec!["api:read".to_string()], true);
        let mut exchange = Exchange::new(Message::default());
        let auth = auth_ctx(&typed);
        let decision = policy.evaluate(&mut exchange, &auth).await.unwrap();
        assert!(matches!(
            decision,
            camel_api::security_policy::AuthorizationDecision::Granted { .. }
        ));
    }

    fn req<'a>(token: &'a str, audiences: &'a [String], issuers: &'a [String]) -> AuthnRequest<'a> {
        AuthnRequest {
            token,
            audiences,
            accepted_issuers: issuers,
            transport: TransportId::Http,
        }
    }

    fn static_authenticator_with(principal: Principal) -> StaticTokenAuthenticator {
        let store = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: Zeroizing::new("native-token".to_string()),
            },
            principal,
        }])
        .expect("fixture store with a plaintext static credential must build");
        StaticTokenAuthenticator::new(store)
    }

    #[tokio::test]
    async fn static_authenticator_rejects_empty_principal_audience() {
        let auth = static_authenticator_with(test_principal("svc-account", vec![], vec![]));
        let err = auth
            .authenticate(req("native-token", &["x".to_string()], &[]))
            .await
            .unwrap_err();
        match err {
            CamelError::Unauthenticated(msg) => assert!(
                msg.contains("audience"),
                "error must name the audience mismatch: {msg}"
            ),
            other => panic!("expected Unauthenticated, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn static_authenticator_accepts_matching_principal_audience() {
        let mut principal = test_principal("svc-account", vec![], vec![]);
        principal.audience = vec!["x".to_string()];
        let auth = static_authenticator_with(principal);

        let ok = auth
            .authenticate(req("native-token", &["x".to_string()], &[]))
            .await;
        assert!(ok.is_ok());

        let err = auth
            .authenticate(req("native-token", &["y".to_string()], &[]))
            .await
            .unwrap_err();
        assert!(matches!(err, CamelError::Unauthenticated(_)));
    }

    #[tokio::test]
    async fn static_authenticator_enforces_accepted_issuers() {
        let auth = static_authenticator_with(test_principal("svc-account", vec![], vec![]));

        let ok = auth
            .authenticate(req("native-token", &[], &["native".to_string()]))
            .await;
        assert!(ok.is_ok());

        let err = auth
            .authenticate(req("native-token", &[], &["other".to_string()]))
            .await
            .unwrap_err();
        match err {
            CamelError::Unauthenticated(msg) => assert!(
                msg.contains("issuer"),
                "error must name the issuer mismatch: {msg}"
            ),
            other => panic!("expected Unauthenticated, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn static_authenticator_empty_constraints_delegate_to_bearer() {
        let auth = static_authenticator_with(test_principal("svc-account", vec![], vec![]));
        let principal = auth
            .authenticate(req("native-token", &[], &[]))
            .await
            .expect("empty request constraints must delegate to bearer authentication");
        assert_eq!(principal.subject, "svc-account");
    }

    #[tokio::test]
    async fn test_static_token_denied_by_role_policy() {
        let store = NativeCredentialStore::try_new(vec![NativeCredential {
            secret: NativeCredentialSecret::Plaintext {
                value: Zeroizing::new("user-token".to_string()),
            },
            principal: test_principal("user", vec!["user"], vec![]),
        }])
        .unwrap();
        let authenticator: std::sync::Arc<dyn TokenAuthenticator> =
            std::sync::Arc::new(StaticTokenAuthenticator::new(store));
        let principal = authenticator
            .authenticate_bearer("user-token")
            .await
            .unwrap();
        let typed = TestPrincipal(principal);
        let policy = RolePolicy::new(vec!["admin".to_string()], true);
        let mut exchange = Exchange::new(Message::default());
        let auth = auth_ctx(&typed);
        let decision = policy.evaluate(&mut exchange, &auth).await.unwrap();
        assert!(matches!(
            decision,
            camel_api::security_policy::AuthorizationDecision::Denied { .. }
        ));
    }
}
