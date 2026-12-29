//! Caching wrapper for [`PermissionEvaluator`] with separate positive/negative TTLs.
//!
//! Mirrors `CachingTokenIntrospector` (crate::introspection::CachingTokenIntrospector):
//! `RwLock<HashMap>` for reads, `Mutex<()>` to prevent thundering-herd stampedes,
//! and lazy eviction when the cache exceeds capacity.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use camel_api::clock;
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, RwLock};

use crate::permission::{PermissionDecision, PermissionEvaluator, PermissionRequest};
use crate::types::AuthError;

/// Configuration for [`CachingPermissionEvaluator`].
#[derive(Debug, Clone)]
pub struct PermissionCacheOptions {
    /// TTL for granted decisions. Default 30 s — shorter than token introspection (60 s)
    /// because authorization decisions can change faster than identity claims.
    pub positive_ttl: Duration,
    /// TTL for denied decisions. Default 5 s — allows quick recovery after permissions are granted.
    pub negative_ttl: Duration,
    /// Maximum number of cache entries before eviction kicks in.
    pub max_entries: usize,
}

impl Default for PermissionCacheOptions {
    fn default() -> Self {
        Self {
            positive_ttl: Duration::from_secs(30),
            negative_ttl: Duration::from_secs(5),
            max_entries: 10_000,
        }
    }
}

struct CachedPermissionEntry {
    decision: PermissionDecision,
    inserted_at: clock::Instant,
}

/// Generic caching wrapper around any [`PermissionEvaluator`].
///
/// Derives the cache key from a fixed-framing JSON view of the full request
/// and full principal, with no sorting of list elements or JSON object keys
/// (list order and serialized claims/context key order are preserved). The key
/// is a SHA-256 hex digest: no raw claims are placed in the cache key or in
/// wrapper `Debug`/cache logs. The cache still stores evaluator decisions
/// unchanged, including arbitrary denial reasons.
pub struct CachingPermissionEvaluator {
    inner: Arc<dyn PermissionEvaluator>,
    cache: Arc<RwLock<HashMap<String, CachedPermissionEntry>>>,
    in_flight: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    options: PermissionCacheOptions,
    clock: crate::clock_seam::MonotonicClock,
}

impl CachingPermissionEvaluator {
    pub fn new(inner: Arc<dyn PermissionEvaluator>, options: PermissionCacheOptions) -> Self {
        Self {
            inner,
            cache: Arc::new(RwLock::new(HashMap::new())),
            in_flight: Mutex::new(HashMap::new()),
            options,
            clock: crate::clock_seam::monotonic_clock(),
        }
    }

    /// Deterministic SHA-256 cache key derived from the full request and full
    /// principal.
    ///
    /// The key is the SHA-256 hex digest of one JSON object with a fixed outer
    /// field order (`PermissionCacheKey`). List elements are never sorted, and
    /// JSON object keys inside `context` and `claims` are never sorted: the
    /// serialized key order of those values is preserved. No raw claims are
    /// placed in the cache key or in wrapper `Debug`/cache logs; only the
    /// digest is kept. Cached evaluator decisions are stored unchanged,
    /// including arbitrary denial reasons.
    fn cache_key(request: &PermissionRequest) -> Result<String, AuthError> {
        let key = PermissionCacheKey {
            subject: &request.principal.subject,
            issuer: &request.principal.issuer,
            resource: &request.resource,
            action: &request.action,
            requested_scopes: &request.requested_scopes,
            context: &request.context,
            principal_roles: &request.principal.roles,
            principal_scopes: &request.principal.scopes,
            principal_audience: &request.principal.audience,
            principal_claims: &request.principal.claims,
        };
        let serialized = serde_json::to_string(&key).map_err(|e| {
            AuthError::ConfigError(format!("permission cache key serialization failed: {e}"))
        })?;
        let mut hasher = Sha256::new();
        hasher.update(serialized.as_bytes());
        Ok(hex::encode(hasher.finalize()))
    }

    /// Current monotonic time from the cache clock.
    fn now(&self) -> clock::Instant {
        (self.clock)()
    }

    /// Return the TTL that applies to a given decision.
    fn ttl_for(&self, decision: &PermissionDecision) -> Duration {
        match decision {
            PermissionDecision::Granted => self.options.positive_ttl,
            PermissionDecision::Denied { .. } => self.options.negative_ttl,
        }
    }

    async fn evict_if_needed(&self) {
        let mut cache = self.cache.write().await;
        if cache.len() < self.options.max_entries {
            return;
        }
        let now = self.now();
        // First pass: remove expired entries.
        cache.retain(|_, entry| {
            let ttl = match &entry.decision {
                PermissionDecision::Granted => self.options.positive_ttl,
                PermissionDecision::Denied { .. } => self.options.negative_ttl,
            };
            now.duration_since(entry.inserted_at) < ttl
        });
        // Second pass: if still over capacity, evict the oldest entry.
        if cache.len() >= self.options.max_entries {
            let oldest_key = cache
                .iter()
                .min_by_key(|(_, e)| e.inserted_at)
                .map(|(k, _)| k.clone());
            if let Some(key) = oldest_key {
                cache.remove(&key);
            }
        }
    }
}

impl fmt::Debug for CachingPermissionEvaluator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CachingPermissionEvaluator")
            .field("positive_ttl", &self.options.positive_ttl)
            .field("negative_ttl", &self.options.negative_ttl)
            .field("max_entries", &self.options.max_entries)
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl PermissionEvaluator for CachingPermissionEvaluator {
    async fn evaluate(&self, request: PermissionRequest) -> Result<PermissionDecision, AuthError> {
        let key = Self::cache_key(&request)?;
        let now = self.now();

        // 1. Fast-path: read cache, check TTL based on decision type.
        {
            let cache = self.cache.read().await;
            if let Some(entry) = cache.get(&key) {
                let ttl = self.ttl_for(&entry.decision);
                if now.duration_since(entry.inserted_at) < ttl {
                    tracing::debug!(target: "camel_auth::permission_cache", cache_outcome = "hit");
                    return Ok(entry.decision.clone());
                }
            }
        }

        // 2. Per-key dedup: only one caller per cache key enters the inner evaluator.
        //
        // Duplicated from CachingTokenIntrospector::introspect (introspection.rs).
        // Two identical call sites — extraction would add indirection without
        // reducing total LoC. Keep both in sync when modifying.
        let key_mutex = {
            let mut in_flight_map = self.in_flight.lock().await;
            in_flight_map
                .entry(key.clone())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let result: Result<PermissionDecision, AuthError> = async {
            let _guard = key_mutex.lock().await;
            // Double-check cache after acquiring the per-key lock (hit-after-wait).
            {
                let cache = self.cache.read().await;
                if let Some(entry) = cache.get(&key) {
                    let ttl = self.ttl_for(&entry.decision);
                    if now.duration_since(entry.inserted_at) < ttl {
                        tracing::debug!(target: "camel_auth::permission_cache", cache_outcome = "hit_after_wait");
                        return Ok(entry.decision.clone());
                    }
                }
            }

            tracing::debug!(target: "camel_auth::permission_cache", cache_outcome = "miss");

            let decision = self.inner.evaluate(request).await?;

            // 3. Lazy eviction.
            self.evict_if_needed().await;

            // 4. Insert.
            {
                let mut cache = self.cache.write().await;
                cache.insert(
                    key.clone(),
                    CachedPermissionEntry {
                        decision: decision.clone(),
                        inserted_at: self.now(),
                    },
                );
            }

            Ok(decision)
        }
        .await;
        drop(key_mutex);
        // Cleanup: remove the per-key mutex from the map when no other task holds a reference.
        {
            let mut in_flight_map = self.in_flight.lock().await;
            if let Some(arc) = in_flight_map.get(&key)
                && Arc::strong_count(arc) == 1
            {
                in_flight_map.remove(&key);
            }
        }
        result
    }
}

/// Fixed outer field order for the JSON view hashed into the cache key.
#[derive(serde::Serialize)]
struct PermissionCacheKey<'a> {
    subject: &'a str,
    issuer: &'a str,
    resource: &'a str,
    action: &'a str,
    requested_scopes: &'a [String],
    context: &'a serde_json::Value,
    principal_roles: &'a [String],
    principal_scopes: &'a [String],
    principal_audience: &'a [String],
    principal_claims: &'a serde_json::Value,
}

#[cfg(test)]
mod tests {
    use super::*;
    use camel_api::security_policy::Principal;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn test_principal() -> Principal {
        Principal {
            subject: "alice".into(),
            issuer: "https://keycloak.example.com/realms/test".into(),
            audience: vec!["camel-api".into()],
            roles: vec!["admin".into()],
            scopes: vec!["read".into()],
            claims: json!({}),
        }
    }

    fn test_request(resource: &str, context: serde_json::Value) -> PermissionRequest {
        request_with_principal(test_principal(), resource, context)
    }

    fn request_with_principal(
        principal: Principal,
        resource: &str,
        context: serde_json::Value,
    ) -> PermissionRequest {
        PermissionRequest {
            principal,
            resource: resource.into(),
            action: "read".into(),
            requested_scopes: vec!["read".into()],
            context,
        }
    }

    struct CountingEvaluator {
        count: AtomicUsize,
        decision: PermissionDecision,
    }

    #[async_trait]
    impl PermissionEvaluator for CountingEvaluator {
        async fn evaluate(
            &self,
            _request: PermissionRequest,
        ) -> Result<PermissionDecision, AuthError> {
            self.count.fetch_add(1, Ordering::SeqCst);
            Ok(self.decision.clone())
        }
    }

    /// Like [`CountingEvaluator`] but injects a configurable delay before responding.
    struct SlowCountingEvaluator {
        count: AtomicUsize,
        decision: PermissionDecision,
        delay: Duration,
    }

    #[async_trait]
    impl PermissionEvaluator for SlowCountingEvaluator {
        async fn evaluate(
            &self,
            _request: PermissionRequest,
        ) -> Result<PermissionDecision, AuthError> {
            tokio::time::sleep(self.delay).await;
            self.count.fetch_add(1, Ordering::SeqCst);
            Ok(self.decision.clone())
        }
    }

    struct RoleOrderEvaluator {
        count: AtomicUsize,
    }

    #[async_trait]
    impl PermissionEvaluator for RoleOrderEvaluator {
        async fn evaluate(
            &self,
            request: PermissionRequest,
        ) -> Result<PermissionDecision, AuthError> {
            self.count.fetch_add(1, Ordering::SeqCst);
            if request.principal.roles == vec!["a".to_string(), "b".to_string()] {
                Ok(PermissionDecision::Granted)
            } else {
                Ok(PermissionDecision::Denied {
                    reason: "role order".into(),
                })
            }
        }
    }

    struct ClaimsOrderEvaluator {
        count: AtomicUsize,
    }

    #[async_trait]
    impl PermissionEvaluator for ClaimsOrderEvaluator {
        async fn evaluate(
            &self,
            request: PermissionRequest,
        ) -> Result<PermissionDecision, AuthError> {
            self.count.fetch_add(1, Ordering::SeqCst);
            let serialized =
                serde_json::to_string(&request.principal.claims).expect("claims serialize");
            if serialized.starts_with("{\"b\"") {
                Ok(PermissionDecision::Granted)
            } else {
                Ok(PermissionDecision::Denied {
                    reason: "claims order".into(),
                })
            }
        }
    }

    fn default_opts() -> PermissionCacheOptions {
        PermissionCacheOptions {
            positive_ttl: Duration::from_secs(30),
            negative_ttl: Duration::from_secs(5),
            max_entries: 10_000,
        }
    }

    #[tokio::test]
    async fn cache_hit_avoids_repeated_call() {
        let inner = Arc::new(CountingEvaluator {
            count: AtomicUsize::new(0),
            decision: PermissionDecision::Granted,
        });
        let caching = CachingPermissionEvaluator::new(inner.clone(), default_opts());

        let req = test_request("/orders/123", json!({}));
        let d1 = caching.evaluate(req.clone()).await.unwrap();
        let d2 = caching.evaluate(req.clone()).await.unwrap();

        assert_eq!(d1, PermissionDecision::Granted);
        assert_eq!(d2, PermissionDecision::Granted);
        assert_eq!(inner.count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn cache_negative_ttl_shorter() {
        let inner = Arc::new(CountingEvaluator {
            count: AtomicUsize::new(0),
            decision: PermissionDecision::Denied {
                reason: "forbidden".into(),
            },
        });
        let opts = PermissionCacheOptions {
            positive_ttl: Duration::from_secs(30),
            negative_ttl: Duration::from_millis(50),
            max_entries: 10_000,
        };
        let mut caching = CachingPermissionEvaluator::new(inner.clone(), opts);
        caching.clock = Arc::new(|| tokio::time::Instant::now().into_std());

        let req = test_request("/secret", json!({}));
        let d1 = caching.evaluate(req.clone()).await.unwrap();
        assert!(matches!(d1, PermissionDecision::Denied { .. }));

        tokio::time::advance(Duration::from_millis(60)).await;

        let d2 = caching.evaluate(req.clone()).await.unwrap();
        assert!(matches!(d2, PermissionDecision::Denied { .. }));

        // Inner evaluator was called twice — once initially, once after negative TTL expired.
        assert_eq!(inner.count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn cache_positive_ttl_expires_under_paused_time() {
        let inner = Arc::new(CountingEvaluator {
            count: AtomicUsize::new(0),
            decision: PermissionDecision::Granted,
        });
        let mut caching = CachingPermissionEvaluator::new(inner.clone(), default_opts());
        caching.clock = Arc::new(|| tokio::time::Instant::now().into_std());

        let req = test_request("/orders/123", json!({}));
        caching.evaluate(req.clone()).await.unwrap();

        tokio::time::advance(Duration::from_secs(29)).await;
        caching.evaluate(req.clone()).await.unwrap();
        assert_eq!(
            inner.count.load(Ordering::SeqCst),
            1,
            "granted decision within positive TTL must hit"
        );

        tokio::time::advance(Duration::from_secs(2)).await;
        caching.evaluate(req.clone()).await.unwrap();
        assert_eq!(
            inner.count.load(Ordering::SeqCst),
            2,
            "granted decision past positive TTL must re-evaluate"
        );
    }

    #[test]
    fn cache_key_is_deterministic() {
        let req = test_request("/orders/123", json!({"source": "api"}));
        let key1 = CachingPermissionEvaluator::cache_key(&req).expect("cache key serializes");
        let key2 = CachingPermissionEvaluator::cache_key(&req).expect("cache key serializes");
        assert_eq!(key1, key2, "same request must produce the same key");
        assert_eq!(key1.len(), 64, "SHA-256 hex digest is 64 chars");
    }

    #[test]
    fn cache_key_differs_for_different_resources() {
        let req_a = test_request("/orders/123", json!({}));
        let req_b = test_request("/orders/456", json!({}));
        let key_a = CachingPermissionEvaluator::cache_key(&req_a).expect("cache key serializes");
        let key_b = CachingPermissionEvaluator::cache_key(&req_b).expect("cache key serializes");
        assert_ne!(
            key_a, key_b,
            "different resources must produce different keys"
        );
    }

    #[test]
    fn cache_key_preserves_context_key_order() {
        let req_a = test_request("/orders", json!({"b":"2","a":"1"}));
        let req_b = test_request("/orders", json!({"a":"1","b":"2"}));
        let key_a = CachingPermissionEvaluator::cache_key(&req_a).expect("cache key serializes");
        let key_b = CachingPermissionEvaluator::cache_key(&req_b).expect("cache key serializes");
        assert_ne!(
            key_a, key_b,
            "context object key order must be preserved in the cache key"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn evaluate_misses_when_principal_field_differs() {
        let base = test_principal();
        let mut roles_a = base.clone();
        roles_a.roles = vec!["admin".into(), "viewer".into()];
        let mut roles_b = base.clone();
        roles_b.roles = vec!["admin".into()];
        let mut scopes_a = base.clone();
        scopes_a.scopes = vec!["read".into(), "write".into()];
        let mut scopes_b = base.clone();
        scopes_b.scopes = vec!["read".into()];
        let mut audience_a = base.clone();
        audience_a.audience = vec!["camel-api".into()];
        let mut audience_b = base.clone();
        audience_b.audience = vec!["other-api".into()];
        let mut claims_a = base.clone();
        claims_a.claims = json!({"tenant": "a"});
        let mut claims_b = base.clone();
        claims_b.claims = json!({"tenant": "b"});

        let cases = [
            ("roles", roles_a, roles_b),
            ("principal scopes", scopes_a, scopes_b),
            ("audience", audience_a, audience_b),
            ("claims", claims_a, claims_b),
        ];

        let mut failures = Vec::new();
        for (label, principal_a, principal_b) in cases {
            let inner = Arc::new(CountingEvaluator {
                count: AtomicUsize::new(0),
                decision: PermissionDecision::Granted,
            });
            let mut caching = CachingPermissionEvaluator::new(inner.clone(), default_opts());
            caching.clock = Arc::new(|| tokio::time::Instant::now().into_std());

            let req_a = request_with_principal(principal_a, "/orders/123", json!({}));
            let req_b = request_with_principal(principal_b, "/orders/123", json!({}));
            let key_a =
                CachingPermissionEvaluator::cache_key(&req_a).expect("cache key serializes");
            let key_b =
                CachingPermissionEvaluator::cache_key(&req_b).expect("cache key serializes");
            if key_a == key_b {
                failures.push(format!("{label}: cache keys are equal"));
            }
            let decision_a = caching.evaluate(req_a).await.expect("evaluate ok");
            let decision_b = caching.evaluate(req_b).await.expect("evaluate ok");
            if decision_a != PermissionDecision::Granted {
                failures.push(format!(
                    "{label}: req_a decision was {decision_a:?}, expected Granted"
                ));
            }
            if decision_b != PermissionDecision::Granted {
                failures.push(format!(
                    "{label}: req_b decision was {decision_b:?}, expected Granted"
                ));
            }
            let count = inner.count.load(Ordering::SeqCst);
            if count != 2 {
                failures.push(format!(
                    "{label}: inner evaluator called {count} times, expected 2"
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "principal-dependent cache key failures: {failures:#?}"
        );
    }

    #[test]
    fn cache_key_distinguishes_embedded_nul_field_boundaries() {
        let mut principal_a = test_principal();
        principal_a.subject = "a\u{0}b".into();
        principal_a.issuer = "c".into();
        let mut principal_b = test_principal();
        principal_b.subject = "a".into();
        principal_b.issuer = "b\u{0}c".into();
        let req_a = request_with_principal(principal_a, "/orders", json!({}));
        let req_b = request_with_principal(principal_b, "/orders", json!({}));
        let key_a = CachingPermissionEvaluator::cache_key(&req_a).expect("cache key serializes");
        let key_b = CachingPermissionEvaluator::cache_key(&req_b).expect("cache key serializes");
        assert_ne!(
            key_a, key_b,
            "embedded NUL bytes must not collide across field boundaries"
        );
    }

    #[test]
    fn cache_key_preserves_principal_list_order() {
        let base = test_principal();

        let mut roles_a = base.clone();
        roles_a.roles = vec!["b".into(), "a".into()];
        let mut roles_b = base.clone();
        roles_b.roles = vec!["a".into(), "b".into()];
        let key_a = CachingPermissionEvaluator::cache_key(&request_with_principal(
            roles_a,
            "/orders",
            json!({}),
        ))
        .expect("cache key serializes");
        let key_b = CachingPermissionEvaluator::cache_key(&request_with_principal(
            roles_b,
            "/orders",
            json!({}),
        ))
        .expect("cache key serializes");
        assert_ne!(key_a, key_b, "principal role order must be preserved");

        let mut scopes_a = base.clone();
        scopes_a.scopes = vec!["write".into(), "read".into()];
        let mut scopes_b = base.clone();
        scopes_b.scopes = vec!["read".into(), "write".into()];
        let key_a = CachingPermissionEvaluator::cache_key(&request_with_principal(
            scopes_a,
            "/orders",
            json!({}),
        ))
        .expect("cache key serializes");
        let key_b = CachingPermissionEvaluator::cache_key(&request_with_principal(
            scopes_b,
            "/orders",
            json!({}),
        ))
        .expect("cache key serializes");
        assert_ne!(key_a, key_b, "principal scope order must be preserved");

        let mut audience_a = base.clone();
        audience_a.audience = vec!["z".into(), "a".into()];
        let mut audience_b = base.clone();
        audience_b.audience = vec!["a".into(), "z".into()];
        let key_a = CachingPermissionEvaluator::cache_key(&request_with_principal(
            audience_a,
            "/orders",
            json!({}),
        ))
        .expect("cache key serializes");
        let key_b = CachingPermissionEvaluator::cache_key(&request_with_principal(
            audience_b,
            "/orders",
            json!({}),
        ))
        .expect("cache key serializes");
        assert_ne!(key_a, key_b, "principal audience order must be preserved");
    }

    #[test]
    fn cache_key_preserves_claims_object_key_order() {
        let mut principal_a = test_principal();
        principal_a.claims = json!({"b": 2, "a": 1});
        let mut principal_b = test_principal();
        principal_b.claims = json!({"a": 1, "b": 2});
        let req_a = request_with_principal(principal_a, "/orders", json!({}));
        let req_b = request_with_principal(principal_b, "/orders", json!({}));
        let key_a = CachingPermissionEvaluator::cache_key(&req_a).expect("cache key serializes");
        let key_b = CachingPermissionEvaluator::cache_key(&req_b).expect("cache key serializes");
        assert_ne!(
            key_a, key_b,
            "claims object key order must be preserved in the cache key"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn order_sensitive_evaluator_does_not_reuse_grant() {
        let inner = Arc::new(RoleOrderEvaluator {
            count: AtomicUsize::new(0),
        });
        let mut caching = CachingPermissionEvaluator::new(inner.clone(), default_opts());
        caching.clock = Arc::new(|| tokio::time::Instant::now().into_std());

        let mut principal_a = test_principal();
        principal_a.roles = vec!["a".into(), "b".into()];
        let mut principal_b = test_principal();
        principal_b.roles = vec!["b".into(), "a".into()];
        let req_a = request_with_principal(principal_a, "/orders", json!({}));
        let req_b = request_with_principal(principal_b, "/orders", json!({}));

        let decision_a = caching.evaluate(req_a).await.expect("evaluate ok");
        assert_eq!(decision_a, PermissionDecision::Granted);
        let decision_b = caching.evaluate(req_b).await.expect("evaluate ok");
        assert_eq!(
            decision_b,
            PermissionDecision::Denied {
                reason: "role order".into()
            }
        );
        assert_eq!(inner.count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn order_sensitive_evaluator_does_not_reuse_grant_across_claims_key_order() {
        let inner = Arc::new(ClaimsOrderEvaluator {
            count: AtomicUsize::new(0),
        });
        let mut caching = CachingPermissionEvaluator::new(inner.clone(), default_opts());
        caching.clock = Arc::new(|| tokio::time::Instant::now().into_std());

        let mut principal_a = test_principal();
        principal_a.claims = json!({"b": 2, "a": 1});
        let mut principal_b = test_principal();
        principal_b.claims = json!({"a": 1, "b": 2});
        let req_a = request_with_principal(principal_a, "/orders", json!({}));
        let req_b = request_with_principal(principal_b, "/orders", json!({}));

        let decision_a = caching.evaluate(req_a).await.expect("evaluate ok");
        assert_eq!(decision_a, PermissionDecision::Granted);
        let decision_b = caching.evaluate(req_b).await.expect("evaluate ok");
        assert_eq!(
            decision_b,
            PermissionDecision::Denied {
                reason: "claims order".into()
            }
        );
        assert_eq!(inner.count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn cache_key_preserves_requested_scope_and_claims_array_order() {
        let mut req_a = test_request("/orders", json!({}));
        req_a.requested_scopes = vec!["a".into(), "b".into()];
        let mut req_b = test_request("/orders", json!({}));
        req_b.requested_scopes = vec!["b".into(), "a".into()];
        let key_a = CachingPermissionEvaluator::cache_key(&req_a).expect("cache key serializes");
        let key_b = CachingPermissionEvaluator::cache_key(&req_b).expect("cache key serializes");
        assert_ne!(key_a, key_b, "requested scope order must be preserved");

        let mut principal_a = test_principal();
        principal_a.claims = json!({"ids": [1, 2]});
        let mut principal_b = test_principal();
        principal_b.claims = json!({"ids": [2, 1]});
        let req_a = request_with_principal(principal_a, "/orders", json!({}));
        let req_b = request_with_principal(principal_b, "/orders", json!({}));
        let key_a = CachingPermissionEvaluator::cache_key(&req_a).expect("cache key serializes");
        let key_b = CachingPermissionEvaluator::cache_key(&req_b).expect("cache key serializes");
        assert_ne!(key_a, key_b, "claims array order must be preserved");
    }

    #[tokio::test(start_paused = true)]
    async fn same_full_principal_hits_cache() {
        let inner = Arc::new(CountingEvaluator {
            count: AtomicUsize::new(0),
            decision: PermissionDecision::Granted,
        });
        let mut caching = CachingPermissionEvaluator::new(inner.clone(), default_opts());
        caching.clock = Arc::new(|| tokio::time::Instant::now().into_std());

        let req = test_request("/orders/123", json!({}));
        let d1 = caching.evaluate(req.clone()).await.expect("evaluate ok");
        let d2 = caching.evaluate(req).await.expect("evaluate ok");
        assert_eq!(d1, PermissionDecision::Granted);
        assert_eq!(d2, PermissionDecision::Granted);
        assert_eq!(inner.count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn cache_key_and_debug_do_not_leak_claims() {
        let inner = Arc::new(CountingEvaluator {
            count: AtomicUsize::new(0),
            decision: PermissionDecision::Granted,
        });
        let caching = CachingPermissionEvaluator::new(inner, default_opts());
        let mut principal = test_principal();
        principal.claims = json!({"secret": "SENTINEL_CLAIM_VALUE_9kq2"});
        let req = request_with_principal(principal, "/orders/123", json!({}));

        let decision = caching.evaluate(req.clone()).await.expect("evaluate ok");
        assert_eq!(decision, PermissionDecision::Granted);

        let key = CachingPermissionEvaluator::cache_key(&req).expect("cache key serializes");
        let debug = format!("{caching:?}");
        assert_eq!(key.len(), 64, "SHA-256 hex digest is 64 chars");
        assert!(
            key.bytes().all(|b| b.is_ascii_hexdigit()),
            "cache key must be ASCII hex"
        );
        assert!(
            !key.contains("SENTINEL_CLAIM_VALUE_9kq2"),
            "cache key must not leak claims"
        );
        assert!(
            !debug.contains("SENTINEL_CLAIM_VALUE_9kq2"),
            "Debug must not leak claims"
        );
    }

    #[test]
    fn options_default_values() {
        let opts = PermissionCacheOptions::default();
        assert_eq!(opts.positive_ttl, Duration::from_secs(30));
        assert_eq!(opts.negative_ttl, Duration::from_secs(5));
        assert_eq!(opts.max_entries, 10_000);
    }

    #[test]
    fn debug_does_not_leak_inner_state() {
        let inner = Arc::new(CountingEvaluator {
            count: AtomicUsize::new(0),
            decision: PermissionDecision::Granted,
        });
        let caching = CachingPermissionEvaluator::new(inner, default_opts());
        let debug = format!("{caching:?}");
        assert!(debug.contains("CachingPermissionEvaluator"));
        assert!(debug.contains("positive_ttl"));
        assert!(debug.contains("negative_ttl"));
    }

    #[tokio::test]
    async fn concurrent_same_request_dedup_preserved() {
        let inner = Arc::new(CountingEvaluator {
            count: AtomicUsize::new(0),
            decision: PermissionDecision::Granted,
        });
        let caching = Arc::new(CachingPermissionEvaluator::new(
            inner.clone(),
            default_opts(),
        ));

        let req = test_request("/orders/123", json!({}));
        let c1 = caching.clone();
        let c2 = caching.clone();
        let req1 = req.clone();
        let req2 = req;

        let (d1, d2) = tokio::join!(c1.evaluate(req1), c2.evaluate(req2));

        assert_eq!(inner.count.load(Ordering::SeqCst), 1);
        assert!(d1.is_ok());
        assert!(d2.is_ok());
    }

    #[tokio::test]
    async fn concurrent_different_requests_no_head_of_line_blocking() {
        let inner = Arc::new(SlowCountingEvaluator {
            count: AtomicUsize::new(0),
            decision: PermissionDecision::Granted,
            delay: Duration::from_millis(500),
        });
        let caching = Arc::new(CachingPermissionEvaluator::new(
            inner.clone(),
            default_opts(),
        ));

        let req_a = test_request("/orders/123", json!({}));
        let req_b = test_request("/orders/456", json!({}));

        let c_a = caching.clone();
        let c_b = caching.clone();

        let start = tokio::time::Instant::now();
        let (d1, d2) = tokio::join!(c_a.evaluate(req_a), c_b.evaluate(req_b));
        let elapsed = start.elapsed();

        assert!(
            elapsed < Duration::from_millis(800),
            "expected < 800 ms but took {elapsed:?}"
        );
        assert_eq!(inner.count.load(Ordering::SeqCst), 2);
        assert!(d1.is_ok());
        assert!(d2.is_ok());
    }
}
