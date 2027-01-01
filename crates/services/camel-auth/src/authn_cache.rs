//! Authn result cache: provider-local caching of successful authentication.
//!
//! Mirrors [`CachingPermissionEvaluator`](crate::permission_cache::CachingPermissionEvaluator)'s
//! backend shape — `RwLock<HashMap>` with lazy eviction, no moka, no new
//! dependency — but caches AUTHENTICATION results (minted
//! [`AuthenticatedPrincipal`]s) keyed by provider + request constraints +
//! token hash. Denials are never cached. This is a different plane from
//! `CachingPermissionEvaluator` (which caches authorization decisions) and is
//! purely additive.

use std::collections::HashMap;
use std::fmt;
use std::time::Duration;

use sha2::{Digest, Sha256};

use camel_api::clock;
use camel_api::security_policy::{AudienceBinding, AuthPrincipal, TransportId};

use crate::kernel::AuthenticatedPrincipal;

/// Configuration for [`AuthnCache`].
#[derive(Debug, Clone)]
pub struct AuthnCacheOptions {
    /// TTL for cached authentication results. Default 30 s — matches
    /// [`PermissionCacheOptions::positive_ttl`](crate::permission_cache::PermissionCacheOptions::positive_ttl).
    /// The effective entry lifetime is `min(ttl, token_exp - now)`: a cached
    /// authentication never outlives its token.
    pub ttl: Duration,
    /// Maximum number of cache entries before eviction kicks in.
    pub max_entries: usize,
}

impl Default for AuthnCacheOptions {
    fn default() -> Self {
        Self {
            ttl: Duration::from_secs(30),
            max_entries: 10_000,
        }
    }
}

/// Cache key for an authentication result.
///
/// The token is stored only as a SHA-256 hash — the raw token never appears in
/// the key. `Debug` redacts the hash to `[hash]` (ExtractedToken precedent).
///
/// `provider_generation` identifies the registered provider entry that minted
/// the cached result. It is part of the key so replacing a provider under the
/// same name never hits a principal minted by the replaced entry.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct AuthnCacheKey {
    provider: String,
    provider_generation: u64,
    audiences: Vec<String>,
    issuers: Vec<String>,
    binding_present: bool,
    transport: TransportId,
    token_hash: String,
}

impl AuthnCacheKey {
    /// Build a key from the request-scoped authn inputs, hashing the token.
    ///
    /// The key carries provider generation `0`, which no registered provider
    /// entry ever has (see
    /// [`ProviderRegistry::resolve_with_generation`](crate::registry::ProviderRegistry::resolve_with_generation));
    /// it is a standalone request key and never collides with a key
    /// [`kernel_authenticate`](crate::kernel::kernel_authenticate) derives
    /// for a registered entry.
    pub fn new(
        provider: &str,
        audiences: &[String],
        issuers: &[String],
        transport: TransportId,
        token: &str,
    ) -> Self {
        Self {
            provider: provider.to_string(),
            provider_generation: 0,
            audiences: audiences.to_vec(),
            issuers: issuers.to_vec(),
            binding_present: true,
            transport,
            token_hash: token_hash(token),
        }
    }

    /// Build a key from the plan's audience binding and the resolved provider
    /// entry's generation.
    ///
    /// An absent binding (`None`) and an explicit binding with empty
    /// audiences/issuers (`Some`) are distinct identities: `binding_present`
    /// is part of the key so the two never collide. `provider_generation` is
    /// the generation returned by
    /// [`ProviderRegistry::resolve_with_generation`](crate::registry::ProviderRegistry::resolve_with_generation)
    /// for this request: a provider replaced under the same name resolves to a
    /// new generation, so entries cached under the earlier generation — warm
    /// hits as well as inserts by in-flight authentication — are never read
    /// for the replacement.
    pub fn for_binding(
        provider: &str,
        binding: Option<&AudienceBinding>,
        provider_generation: u64,
        transport: TransportId,
        token: &str,
    ) -> Self {
        let (audiences, issuers) = match binding {
            Some(b) => (b.audiences.clone(), b.issuers.clone()),
            None => (Vec::new(), Vec::new()),
        };
        Self {
            provider: provider.to_string(),
            provider_generation,
            audiences,
            issuers,
            binding_present: binding.is_some(),
            transport,
            token_hash: token_hash(token),
        }
    }
}

impl fmt::Debug for AuthnCacheKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthnCacheKey")
            .field("provider", &self.provider)
            .field("provider_generation", &self.provider_generation)
            .field("audiences", &self.audiences)
            .field("issuers", &self.issuers)
            .field("binding_present", &self.binding_present)
            .field("transport", &self.transport)
            .field("token_hash", &"[hash]")
            .finish()
    }
}

/// SHA-256 hex digest of a token (same utility as
/// `CachingTokenIntrospector::token_hash` (crate::introspection::CachingTokenIntrospector)).
fn token_hash(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

struct CacheEntry {
    principal: AuthenticatedPrincipal,
    expires_at: clock::Instant,
}

/// Provider-local cache of successful authentication results.
///
/// Backed by `std::sync::RwLock<HashMap>` with lazy eviction, mirroring
/// [`CachingPermissionEvaluator`](crate::permission_cache::CachingPermissionEvaluator).
/// Entries never outlive their token: the effective lifetime is
/// `min(configured TTL, token_exp - now)`, and hits re-check `now < expires_at`.
pub struct AuthnCache {
    cache: std::sync::RwLock<HashMap<AuthnCacheKey, CacheEntry>>,
    options: AuthnCacheOptions,
    clock: crate::clock_seam::MonotonicClock,
}

impl AuthnCache {
    pub fn new(options: AuthnCacheOptions) -> Self {
        Self {
            cache: std::sync::RwLock::new(HashMap::new()),
            options,
            clock: crate::clock_seam::monotonic_clock(),
        }
    }

    /// Look up a cached authentication result.
    ///
    /// Returns `None` on miss OR when the entry's token has expired (hits
    /// re-check `now < expires_at`).
    pub fn get(&self, key: &AuthnCacheKey) -> Option<AuthenticatedPrincipal> {
        let cache = self
            .cache
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = cache.get(key)?;
        if (self.clock)() < entry.expires_at {
            Some(entry.principal.clone())
        } else {
            None
        }
    }

    /// Insert a minted principal, returning `false` when it is not stored.
    ///
    /// The effective lifetime is `min(configured TTL, token_exp - now)`; a
    /// token whose `exp` has already passed (≤ 0 remaining) is NOT stored.
    /// Tokens without an `exp` claim (e.g. static native tokens) use the
    /// configured TTL.
    pub fn insert(&self, key: AuthnCacheKey, principal: AuthenticatedPrincipal) -> bool {
        let now = (self.clock)();
        let lifetime = match token_remaining(&principal) {
            Some(remaining) => {
                if remaining.is_zero() {
                    return false;
                }
                remaining.min(self.options.ttl)
            }
            None => self.options.ttl,
        };

        self.evict_if_needed();

        let mut cache = self
            .cache
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.insert(
            key,
            CacheEntry {
                principal,
                expires_at: now + lifetime,
            },
        );
        true
    }

    pub fn len(&self) -> usize {
        let cache = self
            .cache
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Lazy eviction: drop expired entries, then evict the oldest when still
    /// over capacity (mirrors `CachingPermissionEvaluator::evict_if_needed`).
    fn evict_if_needed(&self) {
        let mut cache = self
            .cache
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if cache.len() < self.options.max_entries {
            return;
        }
        let now = (self.clock)();
        cache.retain(|_, entry| now < entry.expires_at);
        if cache.len() >= self.options.max_entries {
            let oldest_key = cache
                .iter()
                .min_by_key(|(_, e)| e.expires_at)
                .map(|(k, _)| k.clone());
            if let Some(key) = oldest_key {
                cache.remove(&key);
            }
        }
    }
}

impl fmt::Debug for AuthnCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthnCache")
            .field("ttl", &self.options.ttl)
            .field("max_entries", &self.options.max_entries)
            .finish_non_exhaustive()
    }
}

/// Remaining token lifetime derived from the `exp` claim (unix seconds) on the
/// minted principal's claims. `None` when the token carries no `exp` claim;
/// `Some(0)` when `exp` has already passed (saturating — never cached).
fn token_remaining(principal: &AuthenticatedPrincipal) -> Option<Duration> {
    let exp = principal.principal().claims.get("exp")?.as_u64()?;
    let now_wall = clock::wall_now()
        .duration_since(clock::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    Some(Duration::from_secs(exp.saturating_sub(now_wall)))
}

#[cfg(test)]
#[path = "authn_cache_tests.rs"]
mod tests;
