use crate::authn_cache::AuthnCache;
use crate::permission::PermissionEvaluator;
use crate::token_authenticator::TokenAuthenticator;
use camel_api::security_policy::SecurityPolicy;
use dashmap::DashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

pub struct NamedRegistry<T: ?Sized> {
    entries: DashMap<String, Arc<T>>,
}

impl<T: ?Sized> Default for NamedRegistry<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: ?Sized> NamedRegistry<T> {
    pub fn new() -> Self {
        Self {
            entries: DashMap::new(),
        }
    }

    pub fn register(&self, name: impl Into<String>, entry: Arc<T>) {
        self.entries.insert(name.into(), entry);
    }

    pub fn get(&self, name: &str) -> Option<Arc<T>> {
        self.entries.get(name).map(|e| Arc::clone(&*e))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn entries(&self) -> Vec<(String, Arc<T>)> {
        self.entries
            .iter()
            .map(|entry| (entry.key().clone(), Arc::clone(entry.value())))
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

pub type SecurityPolicyRegistry = NamedRegistry<dyn SecurityPolicy>;
pub type PermissionEvaluatorRegistry = NamedRegistry<dyn PermissionEvaluator>;

/// A single named authentication provider: its token authenticator plus the
/// (reserved) audience binding. `audience_binding` is `None` in Phase 1 and is
/// populated in Task 1.6.
///
/// Invariant: JWT-backed providers MUST populate `issuers` in their binding. A
/// binding with `audiences` but empty `issuers` silently drops the validator's
/// constructor-fixed issuer check on the kernel path (the request's non-empty
/// audience set bypasses both constructor checks via REPLACEMENT semantics).
pub struct ProviderEntry {
    pub authenticator: Arc<dyn TokenAuthenticator>,
    pub audience_binding: Option<camel_api::security_policy::AudienceBinding>,
}

/// Named registry of authentication providers.
///
/// Entries are stored as `Arc<ProviderEntry>`; [`ProviderRegistry::resolve`]
/// clones the `Arc` out of the DashMap so callers hold their own strong
/// reference independent of the map guard's lifetime.
///
/// # Entry generation
///
/// Every [`ProviderRegistry::register`] takes a fresh value from the process-wide
/// counter [`NEXT_PROVIDER_GENERATION`] and stores it next to the entry, so a
/// name re-registered (replaced) resolves under a generation different from the
/// one observed by any earlier resolution. The generation is the identity of
/// the registered entry: [`ProviderRegistry::resolve_with_generation`] returns
/// generation and entry from one map read, so callers can bind cached results to
/// the exact entry they resolved. A cache keyed on the name alone would let a
/// principal minted by a replaced entry satisfy the replacement.
///
/// The counter is process-wide, not per registry, because registries may share
/// one [`AuthnCache`]: a generation assigned by one registry is never assigned
/// to another registration in any other registry of the same process.
///
/// Generations are an identity, not an ordering. Concurrent registrations take
/// and publish their generations in any order, so a later lookup of the same
/// name may observe a numerically smaller generation than an earlier one.
/// Registrations that do not overlap are ordered: a registration that completes
/// after another returns is assigned a strictly greater generation.
pub struct ProviderRegistry {
    entries: DashMap<String, RegisteredProvider>,
    authn_cache: Option<Arc<AuthnCache>>,
}

/// Source of every provider entry generation.
///
/// Process-wide on purpose: generations must not collide across registries,
/// because two registries can be attached to the same [`AuthnCache`] and the
/// kernel cache key identifies an entry by provider name plus generation. Each
/// call to [`next_provider_generation`] yields a distinct non-zero value.
static NEXT_PROVIDER_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Take the next process-wide provider generation.
///
/// Distinct from every value returned earlier and from `0`, which no registered
/// entry carries. The increment is checked: an exhausted counter panics instead
/// of wrapping or saturating, because a reused generation would let a principal
/// minted by a replaced entry satisfy the replacement. Exhaustion needs
/// `u64::MAX` registrations in one process, so the panic is unreachable in
/// practice.
fn next_provider_generation() -> u64 {
    NEXT_PROVIDER_GENERATION
        .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
            current.checked_add(1)
        })
        .expect("provider generation space exhausted") // allow-unwrap: fail-closed counter exhaustion, see the doc comment
        + 1
}

/// One registered provider entry plus the generation assigned by
/// [`ProviderRegistry::register`].
struct RegisteredProvider {
    generation: u64,
    entry: Arc<ProviderEntry>,
}

impl Default for ProviderRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ProviderRegistry {
    pub fn new() -> Self {
        Self {
            entries: DashMap::new(),
            authn_cache: None,
        }
    }

    /// Attach the authn result cache (Task 3.2). [`kernel_authenticate`]
    /// consults it via [`Self::authn_cache`] before calling a provider.
    ///
    /// [`kernel_authenticate`]: crate::kernel::kernel_authenticate
    pub fn with_authn_cache(mut self, cache: Arc<AuthnCache>) -> Self {
        self.authn_cache = Some(cache);
        self
    }

    /// The attached authn result cache, when present.
    pub fn authn_cache(&self) -> Option<&Arc<AuthnCache>> {
        self.authn_cache.as_ref()
    }

    /// Register `entry` under `name`, replacing any previous entry and
    /// assigning a fresh process-wide generation, never assigned before in this
    /// process. The replacement is visible to later resolutions only through the
    /// new generation; an in-flight resolution keeps the entry and generation it
    /// read.
    pub fn register(&self, name: impl Into<String>, entry: ProviderEntry) {
        let generation = next_provider_generation();
        self.entries.insert(
            name.into(),
            RegisteredProvider {
                generation,
                entry: Arc::new(entry),
            },
        );
    }

    pub fn resolve(&self, name: &str) -> Option<Arc<ProviderEntry>> {
        self.entries
            .get(name)
            .map(|registered| Arc::clone(&registered.entry))
    }

    /// Resolve `name` to its current entry and that entry's generation, read
    /// together from one map lookup.
    ///
    /// Returns `None` when no provider is registered under `name`. Every
    /// [`Self::register`] call assigns a generation never assigned before in
    /// this process, so a caller that binds state to the generation observes
    /// any replacement. Generations are never `0`, and each registered entry of
    /// every `ProviderRegistry` in the process has a generation of its own, so
    /// two registries sharing one [`AuthnCache`] never map the same cache key
    /// to different entries. A generation identifies an entry; it does not
    /// order entries — see the type-level `# Entry generation` section.
    pub fn resolve_with_generation(&self, name: &str) -> Option<(u64, Arc<ProviderEntry>)> {
        self.entries
            .get(name)
            .map(|registered| (registered.generation, Arc::clone(&registered.entry)))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn names(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|entry| entry.key().clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use camel_api::security_policy::{
        AuthContext, AuthPrincipal, AuthorizationDecision, Principal, TransportId,
    };
    use camel_api::{CamelError, Exchange, Message};

    struct AllowPolicy;
    struct DenyPolicy;

    #[async_trait]
    impl SecurityPolicy for AllowPolicy {
        async fn evaluate(
            &self,
            _exchange: &mut Exchange,
            _auth: &AuthContext<'_>,
        ) -> Result<AuthorizationDecision, CamelError> {
            Ok(AuthorizationDecision::Granted {
                principal: Principal {
                    subject: "allow-user".into(),
                    issuer: "test".into(),
                    audience: vec![],
                    scopes: vec![],
                    roles: vec![],
                    claims: serde_json::Value::Null,
                },
            })
        }
    }

    #[async_trait]
    impl SecurityPolicy for DenyPolicy {
        async fn evaluate(
            &self,
            _exchange: &mut Exchange,
            _auth: &AuthContext<'_>,
        ) -> Result<AuthorizationDecision, CamelError> {
            Ok(AuthorizationDecision::Denied {
                reason: "deny".into(),
                required: vec![],
                actual: vec![],
            })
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

    fn test_principal() -> TestPrincipal {
        TestPrincipal(Principal {
            subject: "allow-user".into(),
            issuer: "test".into(),
            audience: vec![],
            scopes: vec![],
            roles: vec![],
            claims: serde_json::Value::Null,
        })
    }

    #[test]
    fn register_and_get() {
        let registry = SecurityPolicyRegistry::new();
        registry.register("admin-policy", Arc::new(AllowPolicy));
        let policy = registry.get("admin-policy");
        assert!(policy.is_some());
    }

    #[test]
    fn get_missing_returns_none() {
        let registry = SecurityPolicyRegistry::new();
        assert!(registry.get("nonexistent").is_none());
    }

    #[tokio::test]
    async fn register_replaces_existing() {
        let registry = SecurityPolicyRegistry::new();
        registry.register("my-policy", Arc::new(AllowPolicy));
        registry.register("my-policy", Arc::new(DenyPolicy));
        let policy = registry.get("my-policy").unwrap();
        let mut ex = Exchange::new(Message::default());
        let principal = test_principal();
        let auth = auth_ctx(&principal);
        // DenyPolicy was registered last — must be returned
        let decision = policy.evaluate(&mut ex, &auth).await.unwrap();
        assert!(matches!(decision, AuthorizationDecision::Denied { .. }));
    }

    // --- PermissionEvaluatorRegistry tests ---

    use crate::permission::{PermissionDecision, PermissionRequest};

    struct GrantEvaluator;

    #[async_trait]
    impl PermissionEvaluator for GrantEvaluator {
        async fn evaluate(
            &self,
            _request: PermissionRequest,
        ) -> Result<PermissionDecision, crate::types::AuthError> {
            Ok(PermissionDecision::Granted)
        }
    }

    struct DenyEvaluator {
        reason: String,
    }

    #[async_trait]
    impl PermissionEvaluator for DenyEvaluator {
        async fn evaluate(
            &self,
            _request: PermissionRequest,
        ) -> Result<PermissionDecision, crate::types::AuthError> {
            Ok(PermissionDecision::Denied {
                reason: self.reason.clone(),
            })
        }
    }

    #[test]
    fn evaluator_register_and_get() {
        let registry = PermissionEvaluatorRegistry::new();
        registry.register("keycloak-uma", Arc::new(GrantEvaluator));
        let evaluator = registry.get("keycloak-uma");
        assert!(evaluator.is_some());
    }

    #[test]
    fn evaluator_get_missing_returns_none() {
        let registry = PermissionEvaluatorRegistry::new();
        assert!(registry.get("nonexistent").is_none());
    }

    #[test]
    fn entries_returns_registered_items() {
        let registry = SecurityPolicyRegistry::new();
        registry.register("admin-policy", Arc::new(AllowPolicy));
        let entries = registry.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "admin-policy");
    }

    #[test]
    fn is_empty_returns_true_when_no_entries() {
        let registry = SecurityPolicyRegistry::new();
        assert!(registry.is_empty());
    }

    #[test]
    fn is_empty_returns_false_when_entries_exist() {
        let registry = SecurityPolicyRegistry::new();
        registry.register("p1", Arc::new(AllowPolicy));
        assert!(!registry.is_empty());
    }

    #[tokio::test]
    async fn evaluator_register_replaces_existing() {
        let registry = PermissionEvaluatorRegistry::new();
        registry.register("my-evaluator", Arc::new(GrantEvaluator));
        registry.register(
            "my-evaluator",
            Arc::new(DenyEvaluator {
                reason: "replaced".into(),
            }),
        );
        let evaluator = registry.get("my-evaluator").unwrap();
        let request = PermissionRequest {
            principal: Principal {
                subject: "test".into(),
                issuer: "test".into(),
                audience: vec![],
                scopes: vec![],
                roles: vec![],
                claims: serde_json::Value::Null,
            },
            resource: "/test".into(),
            action: "read".into(),
            requested_scopes: vec![],
            context: serde_json::Value::Null,
        };
        let decision = evaluator.evaluate(request).await.unwrap();
        assert!(
            matches!(decision, PermissionDecision::Denied { .. }),
            "expected Denied, got {decision:?}"
        );
    }

    // --- ProviderRegistry tests ---

    struct StaticAuth;

    #[async_trait]
    impl TokenAuthenticator for StaticAuth {
        async fn authenticate_bearer(&self, _token: &str) -> Result<Principal, CamelError> {
            Ok(Principal {
                subject: "static-user".into(),
                issuer: "test".into(),
                audience: vec![],
                scopes: vec![],
                roles: vec![],
                claims: serde_json::Value::Null,
            })
        }
    }

    fn provider_entry() -> ProviderEntry {
        ProviderEntry {
            authenticator: Arc::new(StaticAuth),
            audience_binding: None,
        }
    }

    #[test]
    fn provider_registry_registers_and_resolves() {
        let registry = ProviderRegistry::new();
        registry.register("idp-a", provider_entry());
        assert!(registry.resolve("idp-a").is_some());
        assert!(registry.resolve("ghost").is_none());
    }

    #[test]
    fn sole_and_multiple_provider_counts() {
        let registry = ProviderRegistry::new();
        registry.register("idp-a", provider_entry());
        assert_eq!(registry.len(), 1);
        registry.register("idp-b", provider_entry());
        assert_eq!(registry.len(), 2);
    }

    #[test]
    fn provider_generation_changes_on_every_register_for_the_name() {
        let registry = ProviderRegistry::new();
        assert!(
            registry.resolve_with_generation("idp-a").is_none(),
            "an unregistered name has no generation"
        );

        registry.register("idp-a", provider_entry());
        let (first_generation, first_entry) = registry
            .resolve_with_generation("idp-a")
            .expect("first registration resolves");
        assert!(
            first_generation > 0,
            "a registered entry never carries the unset generation 0, got {first_generation}"
        );
        let (same_generation, _) = registry
            .resolve_with_generation("idp-a")
            .expect("unchanged registration resolves");
        assert_eq!(
            first_generation, same_generation,
            "an entry that is not re-registered keeps its generation"
        );
        assert!(
            Arc::ptr_eq(&first_entry, &registry.resolve("idp-a").expect("resolves")),
            "resolve and resolve_with_generation return the same entry"
        );

        registry.register("idp-a", provider_entry());
        let (second_generation, second_entry) = registry
            .resolve_with_generation("idp-a")
            .expect("replacement resolves");
        assert!(
            second_generation > first_generation,
            "replacing an entry must advance its generation: {first_generation} -> {second_generation}"
        );
        assert!(
            !Arc::ptr_eq(&first_entry, &second_entry),
            "the replacement is a distinct entry"
        );
        drop(second_entry);

        registry.register("idp-b", provider_entry());
        let (other_generation, _) = registry
            .resolve_with_generation("idp-b")
            .expect("other provider resolves");
        assert!(
            other_generation > second_generation,
            "sequential registrations share one counter and advance it across names"
        );
        assert_eq!(
            registry.len(),
            2,
            "replacement keeps a single entry per name"
        );

        // The counter is process-wide: a different registry registering the
        // SAME provider name must not receive a generation this registry
        // already assigned.
        let other_registry = ProviderRegistry::new();
        other_registry.register("idp-a", provider_entry());
        let (other_registry_generation, _) = other_registry
            .resolve_with_generation("idp-a")
            .expect("the other registry's registration resolves");
        assert!(
            other_registry_generation > other_generation,
            "generations must be unique across registries: {other_generation} assigned, other registry got {other_registry_generation}"
        );
    }
}
