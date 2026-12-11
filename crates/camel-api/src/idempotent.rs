//! IdempotentRepository trait — pluggable key store for Idempotent Consumer EIP.
//!
//! Contract C1: every read and write returns `Result<_, CamelError>` (NOT a
//! bare value) because backends (Redis, redb, JDBC) can have transient
//! failures. The Idempotent Consumer propagates `Err`, never treats a failed
//! read as "not a duplicate."
//!
//! Contract C2: every backend stores one state per key —
//! `Absent | Claimed(token, expiry) | Committed` — and exposes fenced
//! reservation operations (`claim`, `take_over`, `commit`, `release`) so a
//! dead owner can never resurrect a claim, delete a successor's claim, or
//! create a false duplicate.

use std::time::Duration;

use uuid::Uuid;

use crate::CamelError;

/// Owner token for a fenced reservation.
///
/// The token identifies the current owner of a claim. It is carried verbatim
/// by the backend and compared by exact string equality, so an owner can only
/// mutate a claim it still holds.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReservationToken(String);

impl ReservationToken {
    /// Build a token from `token`.
    ///
    /// # Errors
    ///
    /// Returns [`CamelError::Config`] when `token` is empty.
    pub fn new(token: impl Into<String>) -> Result<Self, CamelError> {
        let token = token.into();
        if token.is_empty() {
            return Err(CamelError::Config(
                "reservation token must not be empty".to_string(),
            ));
        }
        Ok(Self(token))
    }

    /// Borrow the token as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Generate a distinct random 128-bit token.
    #[must_use]
    pub fn generate() -> Self {
        Self(Uuid::new_v4().to_string())
    }
}

/// Result of [`IdempotentRepository::claim`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClaimOutcome {
    /// The caller now holds the claim until the TTL elapses.
    Claimed,
    /// The key is already committed; nothing changed.
    Committed,
    /// Another owner holds a live claim; nothing changed.
    HeldBy(ReservationToken),
}

/// Result of [`IdempotentRepository::take_over`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TakeOverOutcome {
    /// The claim moved from `old_token` to `new_token`.
    TakenOver,
    /// The key is already committed; nothing changed.
    Committed,
    /// A different owner holds a live claim; nothing changed.
    HeldBy(ReservationToken),
    /// The key is absent (or its claim expired); nothing changed.
    Absent,
}

/// Result of [`IdempotentRepository::commit`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CommitOutcome {
    /// The key is now committed (processed).
    Committed,
    /// The caller no longer holds the claim; nothing changed.
    LostLease,
}

/// Result of [`IdempotentRepository::release`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReleaseOutcome {
    /// The caller's claim was deleted.
    Released,
    /// The caller did not hold the claim; nothing changed.
    NotHeld,
}

/// Shared implementor validation for reservation TTLs.
///
/// Every backend MUST call this before writing `now + ttl`, so all backends
/// reject the same inputs with the same error shape. It rejects TTLs below
/// one millisecond (including zero and sub-millisecond values) and TTLs whose
/// millisecond count does not fit an `i64` (the Redis `PX` and redb
/// encoding range).
///
/// # Errors
///
/// Returns [`CamelError::Config`] naming the offending TTL.
pub fn validate_reservation_ttl(ttl: Duration) -> Result<(), CamelError> {
    let millis = ttl.as_millis();
    if millis == 0 {
        return Err(CamelError::Config(format!(
            "reservation TTL must be at least 1 millisecond, got {ttl:?}"
        )));
    }
    if millis > i64::MAX as u128 {
        return Err(CamelError::Config(format!(
            "reservation TTL must not exceed i64::MAX milliseconds, got {ttl:?}"
        )));
    }
    Ok(())
}

/// Pluggable key store for the Idempotent Consumer EIP (and similar patterns).
///
/// # Contract (C1): results, not bare values
///
/// - Every operation returns `Result<_, CamelError>`. A transient backend
///   failure MUST propagate as `Err(CamelError)`, NOT as "absent" or
///   "not held". A failed operation MUST NOT be retried by the backend.
///
/// # Contract (C2): state model
///
/// Each key holds exactly one of:
///
/// - `Absent` — no record, or a claim whose expiry has elapsed;
/// - `Claimed(token, expiry)` — an owner holds a reservation until `expiry`;
/// - `Committed` — the key was processed.
///
/// Consequences:
///
/// - `contains` reports `Ok(true)` only for `Committed`. A live claim and an
///   expired claim both report `Ok(false)`.
/// - An expired claim is treated as `Absent` by EVERY operation: `claim` may
///   replace it, `commit`/`release` by its old owner report `LostLease` /
///   `NotHeld`, and `take_over` naming its token reports `Absent`.
/// - `add` inserts `Committed` only when the key is absent (or its claim has
///   expired) and reports `Ok(true)`; over a live claim or a committed record
///   it reports `Ok(false)` and changes nothing.
/// - `remove` deletes any state unconditionally and succeeds when absent;
///   `clear` removes every record, claims included.
///
/// # Fencing
///
/// `claim`, `take_over`, `commit`, and `release` are required: no backend can
/// opt out of fencing with a default implementation. Each one decides and
/// writes atomically, so a detached write carries its token check with it.
#[async_trait::async_trait]
pub trait IdempotentRepository: Send + Sync + std::fmt::Debug + 'static {
    /// Human-readable name for diagnostics.
    fn name(&self) -> &str;

    /// Check whether `key` is committed.
    ///
    /// Returns `Ok(true)` only for `Committed`; claims (live or expired)
    /// report `Ok(false)`. Returns `Err` on transient backend failure
    /// (contract C1).
    async fn contains(&self, key: &str) -> Result<bool, CamelError>;

    /// Insert `key` as committed if absent (or its claim expired).
    ///
    /// Returns `Ok(true)` if newly added, `Ok(false)` over a live claim or a
    /// committed record. Changes nothing in the `Ok(false)` case.
    async fn add(&self, key: &str) -> Result<bool, CamelError>;

    /// Remove `key` in any state. Succeeds even if the key does not exist.
    async fn remove(&self, key: &str) -> Result<(), CamelError>;

    /// Remove all keys from the repository, claims included.
    async fn clear(&self) -> Result<(), CamelError>;

    /// Atomically claim `key` for `token` until `now + ttl`.
    ///
    /// Reports [`ClaimOutcome::Claimed`] only when the key is absent or its
    /// claim expired; [`ClaimOutcome::Committed`] over a committed record; and
    /// [`ClaimOutcome::HeldBy`] over another live claim, changing nothing.
    ///
    /// # Errors
    ///
    /// Rejects TTLs via [`validate_reservation_ttl`] and surfaces backend
    /// failures as `Err`.
    async fn claim(
        &self,
        key: &str,
        token: &ReservationToken,
        ttl: Duration,
    ) -> Result<ClaimOutcome, CamelError>;

    /// Atomically replace `Claimed(old_token)` with `Claimed(new_token)`
    /// until `now + ttl`.
    ///
    /// Reports [`TakeOverOutcome::TakenOver`] only when the record carries
    /// `old_token` and has not expired; otherwise reports the current state
    /// (absent, committed, or held by another token) and changes nothing.
    ///
    /// # Errors
    ///
    /// Rejects TTLs via [`validate_reservation_ttl`] and surfaces backend
    /// failures as `Err`.
    async fn take_over(
        &self,
        key: &str,
        old_token: &ReservationToken,
        new_token: &ReservationToken,
        ttl: Duration,
    ) -> Result<TakeOverOutcome, CamelError>;

    /// Atomically replace `Claimed(token)` with `Committed`.
    ///
    /// Reports [`CommitOutcome::Committed`] only when the record carries
    /// `token`; in every other state reports
    /// [`CommitOutcome::LostLease`] and changes nothing.
    async fn commit(
        &self,
        key: &str,
        token: &ReservationToken,
    ) -> Result<CommitOutcome, CamelError>;

    /// Atomically delete `Claimed(token)`.
    ///
    /// Reports [`ReleaseOutcome::Released`] only when the record carries
    /// `token`; otherwise reports [`ReleaseOutcome::NotHeld`], succeeds, and
    /// changes nothing. Never deletes a committed record or another owner's
    /// claim.
    async fn release(
        &self,
        key: &str,
        token: &ReservationToken,
    ) -> Result<ReleaseOutcome, CamelError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::Mutex;

    /// In-memory fenced stub.
    ///
    /// Test-only double: it implements the token rules but ignores expiry
    /// entirely, after `validate_reservation_ttl` has accepted the TTL. It is
    /// not a reference implementation — real backends must compare expiry.
    #[derive(Debug, Default)]
    struct StubRepo {
        state: Mutex<HashMap<String, StubState>>,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum StubState {
        Committed,
        Claimed(String),
    }

    #[async_trait::async_trait]
    impl IdempotentRepository for StubRepo {
        fn name(&self) -> &str {
            "stub"
        }

        async fn contains(&self, key: &str) -> Result<bool, CamelError> {
            let state = self.state.lock().expect("stub state poisoned");
            Ok(matches!(state.get(key), Some(StubState::Committed)))
        }

        async fn add(&self, key: &str) -> Result<bool, CamelError> {
            let mut state = self.state.lock().expect("stub state poisoned");
            if state.contains_key(key) {
                return Ok(false);
            }
            state.insert(key.to_string(), StubState::Committed);
            Ok(true)
        }

        async fn remove(&self, key: &str) -> Result<(), CamelError> {
            let mut state = self.state.lock().expect("stub state poisoned");
            state.remove(key);
            Ok(())
        }

        async fn clear(&self) -> Result<(), CamelError> {
            let mut state = self.state.lock().expect("stub state poisoned");
            state.clear();
            Ok(())
        }

        async fn claim(
            &self,
            key: &str,
            token: &ReservationToken,
            ttl: Duration,
        ) -> Result<ClaimOutcome, CamelError> {
            validate_reservation_ttl(ttl)?;
            let mut state = self.state.lock().expect("stub state poisoned");
            match state.get(key) {
                None => {
                    state.insert(
                        key.to_string(),
                        StubState::Claimed(token.as_str().to_string()),
                    );
                    Ok(ClaimOutcome::Claimed)
                }
                Some(StubState::Committed) => Ok(ClaimOutcome::Committed),
                Some(StubState::Claimed(holder)) => Ok(ClaimOutcome::HeldBy(
                    ReservationToken::new(holder.clone())
                        .expect("stored holder token is never empty"),
                )),
            }
        }

        async fn take_over(
            &self,
            key: &str,
            old_token: &ReservationToken,
            new_token: &ReservationToken,
            ttl: Duration,
        ) -> Result<TakeOverOutcome, CamelError> {
            validate_reservation_ttl(ttl)?;
            let mut state = self.state.lock().expect("stub state poisoned");
            match state.get(key) {
                None => Ok(TakeOverOutcome::Absent),
                Some(StubState::Committed) => Ok(TakeOverOutcome::Committed),
                Some(StubState::Claimed(holder)) => {
                    if holder == old_token.as_str() {
                        state.insert(
                            key.to_string(),
                            StubState::Claimed(new_token.as_str().to_string()),
                        );
                        Ok(TakeOverOutcome::TakenOver)
                    } else {
                        Ok(TakeOverOutcome::HeldBy(
                            ReservationToken::new(holder.clone())
                                .expect("stored holder token is never empty"),
                        ))
                    }
                }
            }
        }

        async fn commit(
            &self,
            key: &str,
            token: &ReservationToken,
        ) -> Result<CommitOutcome, CamelError> {
            let mut state = self.state.lock().expect("stub state poisoned");
            match state.get(key) {
                Some(StubState::Claimed(holder)) if holder == token.as_str() => {
                    state.insert(key.to_string(), StubState::Committed);
                    Ok(CommitOutcome::Committed)
                }
                _ => Ok(CommitOutcome::LostLease),
            }
        }

        async fn release(
            &self,
            key: &str,
            token: &ReservationToken,
        ) -> Result<ReleaseOutcome, CamelError> {
            let mut state = self.state.lock().expect("stub state poisoned");
            match state.get(key) {
                Some(StubState::Claimed(holder)) if holder == token.as_str() => {
                    state.remove(key);
                    Ok(ReleaseOutcome::Released)
                }
                _ => Ok(ReleaseOutcome::NotHeld),
            }
        }
    }

    /// Stub compiles and can be stored as `Arc<dyn IdempotentRepository>`.
    #[test]
    fn stub_is_object_safe() {
        let repo: Arc<dyn IdempotentRepository> = Arc::new(StubRepo::default());
        assert_eq!(repo.name(), "stub");
    }

    #[tokio::test]
    async fn stub_contains_returns_false() {
        let repo = StubRepo::default();
        let result = repo.contains("any-key").await.unwrap();
        assert!(!result);
    }

    #[tokio::test]
    async fn stub_add_returns_true() {
        let repo = StubRepo::default();
        let result = repo.add("any-key").await.unwrap();
        assert!(result);
    }

    #[test]
    fn reservation_token_rejects_empty() {
        let err = ReservationToken::new("").expect_err("empty token must be rejected");
        assert!(matches!(err, CamelError::Config(_)), "got {err:?}");
        assert!(
            err.to_string().contains("empty"),
            "message must name the empty token: {err}"
        );
    }

    #[test]
    fn generated_tokens_are_distinct_and_nonempty() {
        let first = ReservationToken::generate();
        let second = ReservationToken::generate();
        assert!(!first.as_str().is_empty());
        assert!(!second.as_str().is_empty());
        assert_ne!(first, second);
    }

    #[test]
    fn validate_ttl_rejects_zero_submillisecond_and_overflow() {
        let rejected = [
            Duration::ZERO,
            Duration::from_micros(500),
            Duration::from_millis(i64::MAX as u64) + Duration::from_millis(1),
        ];
        for ttl in rejected {
            let err = validate_reservation_ttl(ttl).expect_err("ttl must be rejected");
            assert!(
                matches!(err, CamelError::Config(_)),
                "ttl {ttl:?} -> {err:?}"
            );
        }
        assert!(validate_reservation_ttl(Duration::from_millis(1)).is_ok());
    }

    #[tokio::test]
    async fn stub_fenced_roundtrip() {
        let repo = StubRepo::default();
        let a = ReservationToken::new("token-a").unwrap();
        let b = ReservationToken::new("token-b").unwrap();
        let ttl = Duration::from_secs(60);

        assert_eq!(
            repo.claim("k", &a, ttl).await.unwrap(),
            ClaimOutcome::Claimed
        );
        assert!(!repo.contains("k").await.unwrap());
        assert_eq!(
            repo.commit("k", &b).await.unwrap(),
            CommitOutcome::LostLease
        );
        assert_eq!(
            repo.commit("k", &a).await.unwrap(),
            CommitOutcome::Committed
        );
        assert!(repo.contains("k").await.unwrap());
        assert_eq!(
            repo.release("k", &a).await.unwrap(),
            ReleaseOutcome::NotHeld
        );
    }
}
