//! Shared in-memory fenced repository double for the `IdempotentRepository`
//! contract.
//!
//! Test-only: this module compiles under `any(test, feature = "test-support")`
//! and is never part of a production build. It is the single fenced-map
//! implementation used by camel-api's own unit tests and by the downstream
//! wrapper doubles (camel-core, camel-mail, camel-processor), so the contract
//! lives in one place instead of four copies drifting apart. The in-crate
//! conformance drift guard in [`crate::test_support::conformance`] runs the
//! shared suite against this type.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::Duration;
use std::time::Instant;

use crate::CamelError;
use crate::ClaimOutcome;
use crate::CommitOutcome;
use crate::IdempotentRepository;
use crate::ReleaseOutcome;
use crate::ReservationToken;
use crate::TakeOverOutcome;
use crate::validate_reservation_ttl;

/// One stored key state: committed, or a live-or-expired fenced claim.
#[derive(Debug)]
enum Entry {
    Committed,
    Claimed { token: String, expires_at: Instant },
}

/// In-memory implementation of the fenced reservation contract.
///
/// The clock is injectable so expiry is driven by tests, never by sleeping.
/// All operations decide and write under one `std::sync::Mutex`, so each is
/// atomic with respect to the others.
pub struct FencedMapRepository {
    name: String,
    keys: Mutex<HashMap<String, Entry>>,
    clock: Arc<dyn Fn() -> Instant + Send + Sync>,
}

// Hand-written because the clock closure is not `Debug`; the trait requires
// `Debug` for diagnostics.
impl std::fmt::Debug for FencedMapRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let entries = self.lock().len();
        f.debug_struct("FencedMapRepository")
            .field("name", &self.name)
            .field("entries", &entries)
            .finish_non_exhaustive()
    }
}

impl FencedMapRepository {
    /// Create a repository with a real monotonic clock.
    ///
    /// Claims with a normal TTL outlive any test run, so this is the right
    /// constructor for tests that do not exercise expiry.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self::new_with_clock(name, Arc::new(Instant::now))
    }

    /// Create a repository whose clock is `now`.
    ///
    /// Tests inject a fixed or manually advanced clock to drive claim expiry
    /// without sleeping.
    #[must_use]
    pub fn new_with_clock(
        name: impl Into<String>,
        now: Arc<dyn Fn() -> Instant + Send + Sync>,
    ) -> Self {
        Self {
            name: name.into(),
            keys: Mutex::new(HashMap::new()),
            clock: now,
        }
    }

    /// Expire the live claim on `key` by moving its deadline to the current
    /// clock reading.
    ///
    /// Because the expiry predicate is `clock() >= expires_at`, the entry
    /// reads as absent under any clock (frozen, virtual, or real). Only a
    /// claimed entry is touched; committed and absent keys are unchanged.
    ///
    /// Stays `async fn` so callers awaiting it keep their call shape.
    pub async fn expire_claim(&self, key: &str) {
        let now = self.now();
        let mut keys = self.lock();
        if let Some(Entry::Claimed { expires_at, .. }) = keys.get_mut(key) {
            *expires_at = now;
        }
    }

    fn now(&self) -> Instant {
        (self.clock)()
    }

    /// Recover from a poisoned mutex: the map payload stays consistent enough
    /// to keep serving a test double.
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Entry>> {
        self.keys
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// `now + ttl`, rejecting clock overflow as a configuration error.
    fn expiry_after(&self, now: Instant, ttl: Duration) -> Result<Instant, CamelError> {
        now.checked_add(ttl).ok_or_else(|| {
            CamelError::Config(format!(
                "reservation TTL {ttl:?} overflows the monotonic clock"
            ))
        })
    }
}

#[async_trait::async_trait]
impl IdempotentRepository for FencedMapRepository {
    fn name(&self) -> &str {
        &self.name
    }

    async fn contains(&self, key: &str) -> Result<bool, CamelError> {
        let keys = self.lock();
        Ok(matches!(keys.get(key), Some(Entry::Committed)))
    }

    async fn add(&self, key: &str) -> Result<bool, CamelError> {
        let now = self.now();
        let mut keys = self.lock();
        match keys.get(key) {
            Some(Entry::Committed) => Ok(false),
            Some(Entry::Claimed { expires_at, .. }) if now < *expires_at => Ok(false),
            _ => {
                keys.insert(key.to_string(), Entry::Committed);
                Ok(true)
            }
        }
    }

    async fn remove(&self, key: &str) -> Result<(), CamelError> {
        let mut keys = self.lock();
        keys.remove(key);
        Ok(())
    }

    async fn clear(&self) -> Result<(), CamelError> {
        let mut keys = self.lock();
        keys.clear();
        Ok(())
    }

    async fn claim(
        &self,
        key: &str,
        token: &ReservationToken,
        ttl: Duration,
    ) -> Result<ClaimOutcome, CamelError> {
        validate_reservation_ttl(ttl)?;
        let now = self.now();
        let expires_at = self.expiry_after(now, ttl)?;
        let mut keys = self.lock();
        let holder = match keys.get(key) {
            None => None,
            Some(Entry::Committed) => return Ok(ClaimOutcome::Committed),
            Some(Entry::Claimed { expires_at, .. }) if now >= *expires_at => None,
            Some(Entry::Claimed { token: holder, .. }) => Some(holder.clone()),
        };
        if let Some(holder) = holder {
            return Ok(ClaimOutcome::HeldBy(ReservationToken::new(holder)?));
        }
        keys.insert(
            key.to_string(),
            Entry::Claimed {
                token: token.as_str().to_string(),
                expires_at,
            },
        );
        Ok(ClaimOutcome::Claimed)
    }

    async fn take_over(
        &self,
        key: &str,
        old_token: &ReservationToken,
        new_token: &ReservationToken,
        ttl: Duration,
    ) -> Result<TakeOverOutcome, CamelError> {
        validate_reservation_ttl(ttl)?;
        let now = self.now();
        let expires_at = self.expiry_after(now, ttl)?;
        let mut keys = self.lock();
        let holder = match keys.get(key) {
            None => return Ok(TakeOverOutcome::Absent),
            Some(Entry::Committed) => return Ok(TakeOverOutcome::Committed),
            Some(Entry::Claimed { expires_at, .. }) if now >= *expires_at => {
                return Ok(TakeOverOutcome::Absent);
            }
            Some(Entry::Claimed { token, .. }) => token.clone(),
        };
        if holder != old_token.as_str() {
            return Ok(TakeOverOutcome::HeldBy(ReservationToken::new(holder)?));
        }
        keys.insert(
            key.to_string(),
            Entry::Claimed {
                token: new_token.as_str().to_string(),
                expires_at,
            },
        );
        Ok(TakeOverOutcome::TakenOver)
    }

    async fn commit(
        &self,
        key: &str,
        token: &ReservationToken,
    ) -> Result<CommitOutcome, CamelError> {
        let now = self.now();
        let mut keys = self.lock();
        let held = matches!(
            keys.get(key),
            Some(Entry::Claimed { token: holder, expires_at })
                if holder == token.as_str() && now < *expires_at
        );
        if !held {
            return Ok(CommitOutcome::LostLease);
        }
        keys.insert(key.to_string(), Entry::Committed);
        Ok(CommitOutcome::Committed)
    }

    async fn release(
        &self,
        key: &str,
        token: &ReservationToken,
    ) -> Result<ReleaseOutcome, CamelError> {
        let now = self.now();
        let mut keys = self.lock();
        let held = matches!(
            keys.get(key),
            Some(Entry::Claimed { token: holder, expires_at })
                if holder == token.as_str() && now < *expires_at
        );
        if !held {
            return Ok(ReleaseOutcome::NotHeld);
        }
        keys.remove(key);
        Ok(ReleaseOutcome::Released)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::FencedMapRepository;
    use crate::IdempotentRepository;

    #[test]
    fn fenced_map_is_object_safe_and_names_itself() {
        let repo: Arc<dyn IdempotentRepository> = Arc::new(FencedMapRepository::new("double"));
        assert_eq!(repo.name(), "double");
    }
}
