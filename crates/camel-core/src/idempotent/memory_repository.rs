//! In-memory idempotent repository backed by `DashMap`.
//!
//! Uses interior mutability (DashMap) so all `&self` methods work without
//! a lock at the repository level for READS. Writes are serialized by a
//! per-instance `write_guard` mutex (see below).
//!
//! # State model
//!
//! Each key holds exactly one of `Committed` or
//! `Claimed { token, expiry }`. A claim is expired once
//! `expiry <= clock()` and an expired claim is treated as absent by every
//! operation. The monotonic clock is injectable via `new_with_clock` so
//! tests advance time instead of sleeping; production uses `clock::now`.
//!
//! # Cap and eviction
//!
//! Every repo carries a `max_entries` cap (default
//! `DEFAULT_MAX_ENTRIES = 100_000`). New inserts from `add` and `claim`
//! at the cap evict one entry, chosen in order: the oldest expired claim,
//! then the oldest committed record, then the oldest live claim — a live
//! claim is never evicted before a committed record. Deterministic and
//! sleep-free: one O(n) scan per insert-at-cap.
//!
//! # Semantics: bounded at-most-once
//!
//! Eviction trades at-most-once strength for a memory bound: once a key
//! is evicted at cap, a duplicate of that key is re-admitted as new and
//! would be REPROCESSED. Under a unique-key flood larger than
//! `max_entries`, the oldest keys lose dedup protection first. Upgrade
//! path for stronger guarantees: TTL-based or persistent repository.
//!
//! # Concurrency
//!
//! The cap check + evict + insert sequence is not atomic on a bare
//! DashMap. Every mutating operation holds `write_guard` across its
//! critical section (no `.await` inside) so the `len <= max_entries`
//! invariant holds under concurrent writers and each fenced transition
//! decides and writes atomically. Reads stay lock-free.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use camel_api::clock;
use camel_api::{
    CamelError, ClaimOutcome, CommitOutcome, IdempotentRepository, ReleaseOutcome,
    ReservationToken, TakeOverOutcome, validate_reservation_ttl,
};
use dashmap::DashMap;

/// Default cap on the number of keys the repo may hold. A malicious
/// caller flooding unique keys can grow the map up to this size before
/// the write path begins evicting entries. 100_000 is large enough to be
/// invisible to legitimate workloads and small enough to bound memory to
/// a few MB at most. Tunable via `new_with_max_entries`.
pub const DEFAULT_MAX_ENTRIES: usize = 100_000;

/// Injectable monotonic clock for claim expiry and deterministic tests.
///
/// Mirrors `OffloadClock` in `crate::cache::offload`, but monotonic.
pub type MemoryClock = Arc<dyn Fn() -> clock::Instant + Send + Sync>;

/// The default production clock: [`camel_api::clock::now`].
pub fn default_memory_clock() -> MemoryClock {
    Arc::new(clock::now)
}

#[derive(Debug)]
struct Entry {
    /// Monotonically increasing insertion-order counter. Lower = older.
    seq: u64,
    state: EntryState,
}

#[derive(Debug)]
enum EntryState {
    Committed,
    Claimed {
        token: String,
        expiry: clock::Instant,
    },
}

impl EntryState {
    /// A claim is expired once its expiry has been reached; committed
    /// records never expire.
    fn is_expired(&self, now: clock::Instant) -> bool {
        match self {
            Self::Committed => false,
            Self::Claimed { expiry, .. } => *expiry <= now,
        }
    }
}

pub struct MemoryIdempotentRepository {
    name: String,
    keys: DashMap<String, Entry>,
    max_entries: usize,
    /// Per-instance monotonic insertion-order counter. `fetch_add` with
    /// `Relaxed` is enough: writers are serialized by `write_guard`, and
    /// u64 wrap (2^64 inserts) is unreachable in practice.
    next_seq: AtomicU64,
    /// Serializes the write path (cap check + evict + insert) so the
    /// `len <= max_entries` invariant holds under concurrent writers.
    /// The `()` payload cannot be corrupted, so a poisoned guard is
    /// recovered with `into_inner()` — no panic, no `.expect(`.
    write_guard: Mutex<()>,
    /// Monotonic clock used for claim expiry.
    clock: MemoryClock,
}

impl MemoryIdempotentRepository {
    /// Create a new repository with the diagnostic name and the default
    /// cap (`DEFAULT_MAX_ENTRIES`). Production-safe.
    pub fn new(name: impl Into<String>) -> Self {
        Self::new_with_max_entries(name, DEFAULT_MAX_ENTRIES)
    }

    /// Create a new repository with a custom cap. Operators may tune the
    /// cap per deployment. A cap of 0 would deny every `add`; the cap is
    /// validated at construction (panics for 0 — programmer error, the
    /// production `new` path never passes 0).
    pub fn new_with_max_entries(name: impl Into<String>, max_entries: usize) -> Self {
        Self::new_with_clock(name, max_entries, default_memory_clock())
    }

    /// Create a new repository with a custom cap and an injected
    /// monotonic clock. The clock drives claim expiry only; tests use it
    /// to advance time without sleeping.
    pub fn new_with_clock(name: impl Into<String>, max_entries: usize, clock: MemoryClock) -> Self {
        assert!(max_entries > 0, "max_entries must be > 0");
        Self {
            name: name.into(),
            keys: DashMap::new(),
            max_entries,
            next_seq: AtomicU64::new(0),
            write_guard: Mutex::new(()),
            clock,
        }
    }

    /// Current cap. Public so callers (and tests) can inspect it.
    pub fn max_entries(&self) -> usize {
        self.max_entries
    }

    /// Current key count. Claims count as stored entries.
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// True if no keys are stored.
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    fn now(&self) -> clock::Instant {
        (self.clock)()
    }

    /// Acquire the write path. The `()` payload cannot be corrupted, so a
    /// poisoned guard is recovered rather than panicked on.
    fn write_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.write_guard.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `now + ttl`, rejecting clock overflow as a configuration error.
    fn expiry_after(
        &self,
        now: clock::Instant,
        ttl: Duration,
    ) -> Result<clock::Instant, CamelError> {
        now.checked_add(ttl).ok_or_else(|| {
            CamelError::Config(format!(
                "reservation TTL {ttl:?} overflows the monotonic clock"
            ))
        })
    }

    /// At cap: evict one entry for a key that is not stored yet. Victim
    /// order is oldest expired claim, then oldest committed record, then
    /// oldest live claim.
    fn make_room_for_new_key(&self, key: &str, now: clock::Instant) {
        if self.keys.contains_key(key) || self.keys.len() < self.max_entries {
            return;
        }
        if let Some(victim) = self.eviction_victim(now) {
            self.keys.remove(&victim);
        }
    }

    fn eviction_victim(&self, now: clock::Instant) -> Option<String> {
        let mut expired_claim: Option<(u64, String)> = None;
        let mut committed: Option<(u64, String)> = None;
        let mut live_claim: Option<(u64, String)> = None;
        for entry in self.keys.iter() {
            let slot = match &entry.state {
                EntryState::Committed => &mut committed,
                EntryState::Claimed { .. } if entry.state.is_expired(now) => &mut expired_claim,
                EntryState::Claimed { .. } => &mut live_claim,
            };
            let is_older = match slot {
                Some((seq, _)) => entry.seq < *seq,
                None => true,
            };
            if is_older {
                *slot = Some((entry.seq, entry.key().clone()));
            }
        }
        expired_claim
            .or(committed)
            .or(live_claim)
            .map(|(_, key)| key)
    }

    /// Store `state` under a fresh insertion-order sequence.
    fn insert_state(&self, key: &str, state: EntryState) {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        self.keys.insert(key.to_string(), Entry { seq, state });
    }
}

impl std::fmt::Debug for MemoryIdempotentRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryIdempotentRepository")
            .field("name", &self.name)
            .field("len", &self.keys.len())
            .field("max_entries", &self.max_entries)
            .finish()
    }
}

#[async_trait::async_trait]
impl IdempotentRepository for MemoryIdempotentRepository {
    fn name(&self) -> &str {
        &self.name
    }

    async fn contains(&self, key: &str) -> Result<bool, CamelError> {
        Ok(self
            .keys
            .get(key)
            .is_some_and(|entry| matches!(entry.state, EntryState::Committed)))
    }

    async fn add(&self, key: &str) -> Result<bool, CamelError> {
        // H10: enforce the cap. The whole check→evict→insert sequence runs
        // under `write_guard` so concurrent writers cannot overshoot the cap
        // (non-atomic check-then-act on a bare DashMap). No `.await` while
        // the guard is held.
        let _w = self.write_lock();
        let now = self.now();
        // An expired claim is absent: the slot may be overwritten.
        let occupied = match self.keys.get(key) {
            None => false,
            Some(entry) => !entry.state.is_expired(now),
        };
        if occupied {
            return Ok(false);
        }
        self.make_room_for_new_key(key, now);
        self.insert_state(key, EntryState::Committed);
        Ok(true)
    }

    async fn remove(&self, key: &str) -> Result<(), CamelError> {
        // Membership only shrinks — cannot violate the cap; no guard.
        // `remove` deletes any state, claims included.
        self.keys.remove(key);
        Ok(())
    }

    async fn clear(&self) -> Result<(), CamelError> {
        self.keys.clear();
        Ok(())
    }

    async fn claim(
        &self,
        key: &str,
        token: &ReservationToken,
        ttl: Duration,
    ) -> Result<ClaimOutcome, CamelError> {
        validate_reservation_ttl(ttl)?;
        let _w = self.write_lock();
        let now = self.now();
        let expiry = self.expiry_after(now, ttl)?;
        let holder = match self.keys.get(key) {
            None => None,
            Some(entry) => match &entry.state {
                EntryState::Committed => return Ok(ClaimOutcome::Committed),
                EntryState::Claimed { .. } if entry.state.is_expired(now) => None,
                EntryState::Claimed { token, .. } => Some(token.clone()),
            },
        };
        if let Some(holder) = holder {
            return Ok(ClaimOutcome::HeldBy(ReservationToken::new(holder)?));
        }
        self.make_room_for_new_key(key, now);
        self.insert_state(
            key,
            EntryState::Claimed {
                token: token.as_str().to_string(),
                expiry,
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
        let _w = self.write_lock();
        let now = self.now();
        let expiry = self.expiry_after(now, ttl)?;
        let holder = match self.keys.get(key) {
            None => return Ok(TakeOverOutcome::Absent),
            Some(entry) => match &entry.state {
                EntryState::Committed => return Ok(TakeOverOutcome::Committed),
                EntryState::Claimed { .. } if entry.state.is_expired(now) => {
                    return Ok(TakeOverOutcome::Absent);
                }
                EntryState::Claimed { token, .. } => token.clone(),
            },
        };
        if holder != old_token.as_str() {
            return Ok(TakeOverOutcome::HeldBy(ReservationToken::new(holder)?));
        }
        self.insert_state(
            key,
            EntryState::Claimed {
                token: new_token.as_str().to_string(),
                expiry,
            },
        );
        Ok(TakeOverOutcome::TakenOver)
    }

    async fn commit(
        &self,
        key: &str,
        token: &ReservationToken,
    ) -> Result<CommitOutcome, CamelError> {
        let _w = self.write_lock();
        let now = self.now();
        // A commit is not an insert: reuse the stored sequence so the
        // insertion order (and therefore eviction order) is preserved.
        let held_seq = match self.keys.get(key) {
            None => None,
            Some(entry) => match &entry.state {
                EntryState::Committed => None,
                EntryState::Claimed { token: holder, .. }
                    if holder == token.as_str() && !entry.state.is_expired(now) =>
                {
                    Some(entry.seq)
                }
                EntryState::Claimed { .. } => None,
            },
        };
        let Some(seq) = held_seq else {
            return Ok(CommitOutcome::LostLease);
        };
        self.keys.insert(
            key.to_string(),
            Entry {
                seq,
                state: EntryState::Committed,
            },
        );
        Ok(CommitOutcome::Committed)
    }

    async fn release(
        &self,
        key: &str,
        token: &ReservationToken,
    ) -> Result<ReleaseOutcome, CamelError> {
        let _w = self.write_lock();
        let now = self.now();
        let held = match self.keys.get(key) {
            None => false,
            Some(entry) => match &entry.state {
                EntryState::Committed => false,
                EntryState::Claimed { token: holder, .. } => {
                    holder == token.as_str() && !entry.state.is_expired(now)
                }
            },
        };
        if !held {
            return Ok(ReleaseOutcome::NotHeld);
        }
        self.keys.remove(key);
        Ok(ReleaseOutcome::Released)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_repo() -> MemoryIdempotentRepository {
        MemoryIdempotentRepository::new("test")
    }

    #[tokio::test]
    async fn add_then_contains() {
        let repo = new_repo();
        repo.add("key-1").await.unwrap();
        assert!(repo.contains("key-1").await.unwrap());
    }

    #[tokio::test]
    async fn second_add_returns_false() {
        let repo = new_repo();
        assert!(repo.add("key-1").await.unwrap(), "first add should be true");
        assert!(
            !repo.add("key-1").await.unwrap(),
            "second add should be false"
        );
    }

    #[tokio::test]
    async fn remove_then_contains_false() {
        let repo = new_repo();
        repo.add("key-1").await.unwrap();
        repo.remove("key-1").await.unwrap();
        assert!(!repo.contains("key-1").await.unwrap());
    }

    #[tokio::test]
    async fn clear_removes_all() {
        let repo = new_repo();
        repo.add("a").await.unwrap();
        repo.add("b").await.unwrap();
        repo.clear().await.unwrap();
        assert!(!repo.contains("a").await.unwrap());
        assert!(!repo.contains("b").await.unwrap());
    }

    #[tokio::test]
    async fn contains_returns_false_for_missing_key() {
        let repo = new_repo();
        assert!(!repo.contains("nonexistent").await.unwrap());
    }

    #[tokio::test]
    async fn remove_nonexistent_is_ok() {
        let repo = new_repo();
        // Removing a key that was never added should be a no-op success.
        repo.remove("never-added").await.unwrap();
    }

    #[test]
    fn name_returns_configured_name() {
        let repo = MemoryIdempotentRepository::new("my-cache");
        assert_eq!(repo.name(), "my-cache");
    }

    // ── H10 Batch 1: max_entries cap (evict-oldest) on in-mem idempotent repo ──

    /// H10: when the repo is at `max_entries`, the next `add` with a new
    /// key evicts the OLDEST entry (insertion-order) and inserts the new
    /// one. The map size stays `<= max_entries` forever. This bounds a
    /// write-only unique-key flood without a clock (O(1) amortized under
    /// the cap; one O(n) scan per insert-at-cap).
    ///
    /// Determinism: real time, no `start_paused`, no `Instant` math.
    #[tokio::test]
    async fn test_idempotent_repo_caps_at_max_entries_evicting_oldest() {
        let repo = MemoryIdempotentRepository::new_with_max_entries("test", 4);
        for i in 0..4 {
            repo.add(&format!("k{i}")).await.unwrap();
        }
        assert_eq!(repo.len(), 4);
        // The first inserted is "k0"; it MUST be evicted by the 5th add.
        repo.add("k4").await.unwrap();
        assert_eq!(repo.len(), 4, "cap must be enforced");
        assert!(
            !repo.contains("k0").await.unwrap(),
            "oldest (k0) must be evicted"
        );
        // The remaining 4 are the most recently inserted.
        for i in 1..=4 {
            assert!(
                repo.contains(&format!("k{i}")).await.unwrap(),
                "k{i} must be present after eviction"
            );
        }
    }

    /// H10 semantics ceiling (documented trade-off, review fix I-2):
    /// eviction opens a DUPLICATE window. Once a key is evicted at cap,
    /// re-`add`ing it succeeds as if new — that exchange would be
    /// REPROCESSED. The cap bounds memory, NOT the at-most-once
    /// guarantee, under a >cap unique-key flood. Upgrade path for
    /// stronger dedup: persistent repository (out of Batch 1 scope).
    #[tokio::test]
    async fn test_idempotent_evicted_key_readmitted_as_new() {
        let repo = MemoryIdempotentRepository::new_with_max_entries("test", 2);
        repo.add("k0").await.unwrap();
        repo.add("k1").await.unwrap();
        repo.add("k2").await.unwrap(); // evicts k0
        assert!(!repo.contains("k0").await.unwrap(), "k0 must be evicted");
        // The duplicate window: the evicted key re-admits as "new".
        assert!(
            repo.add("k0").await.unwrap(),
            "evicted key must re-admit as new (documented at-most-once ceiling)"
        );
    }

    /// The default `new` constructor uses the safe production cap
    /// (`DEFAULT_MAX_ENTRIES = 100_000`). Operators tune it via
    /// `new_with_max_entries(name, cap)`.
    #[test]
    fn test_idempotent_repo_default_max_entries_is_100_000() {
        let repo = MemoryIdempotentRepository::new("test");
        assert_eq!(repo.max_entries(), DEFAULT_MAX_ENTRIES);
    }

    /// `max_entries` is plumbed through `new_with_max_entries`.
    #[test]
    fn test_idempotent_repo_new_with_max_entries_sets_cap() {
        let repo = MemoryIdempotentRepository::new_with_max_entries("test", 7);
        assert_eq!(repo.max_entries(), 7);
    }

    // ── Fenced reservation contract ──────────────────────────────────

    use camel_api::{
        ClaimOutcome, CommitOutcome, ReleaseOutcome, ReservationToken, TakeOverOutcome,
    };
    use std::time::{Duration, Instant};

    fn token(value: &str) -> ReservationToken {
        ReservationToken::new(value).expect("test token is non-empty")
    }

    /// Build a mutable fake monotonic clock plus the reader the repository
    /// takes. Advancing the mutex moves repository time; no wall-clock
    /// sleeps are involved.
    fn fake_clock(start: Instant) -> (Arc<Mutex<Instant>>, Arc<dyn Fn() -> Instant + Send + Sync>) {
        let clock = Arc::new(Mutex::new(start));
        let reader = Arc::clone(&clock);
        (
            clock,
            Arc::new(move || *reader.lock().expect("clock mutex poisoned")),
        )
    }

    fn advance(clock: &Arc<Mutex<Instant>>, by: Duration) {
        *clock.lock().expect("clock mutex poisoned") += by;
    }

    #[tokio::test]
    async fn claim_then_held_then_commit_by_owner() {
        let repo = new_repo();
        let a = token("token-a");
        let b = token("token-b");
        let ttl = Duration::from_secs(60);

        assert_eq!(
            repo.claim("k", &a, ttl).await.expect("claim a"),
            ClaimOutcome::Claimed
        );
        assert!(
            !repo.contains("k").await.expect("contains claimed key"),
            "a live claim must not read as committed"
        );
        assert_eq!(
            repo.claim("k", &b, ttl).await.expect("claim b"),
            ClaimOutcome::HeldBy(a.clone())
        );
        assert_eq!(
            repo.commit("k", &b).await.expect("commit b"),
            CommitOutcome::LostLease
        );
        assert_eq!(
            repo.commit("k", &a).await.expect("commit a"),
            CommitOutcome::Committed
        );
        assert!(
            repo.contains("k").await.expect("contains committed key"),
            "owner commit must mark the key committed"
        );
    }

    #[tokio::test]
    async fn late_commit_and_release_after_takeover_both_orderings() {
        let repo = new_repo();
        let a = token("token-a");
        let b = token("token-b");
        let ttl = Duration::from_secs(60);

        // Ordering 1: the dead owner's late commit and release run first.
        assert_eq!(
            repo.claim("key1", &a, ttl).await.expect("claim key1"),
            ClaimOutcome::Claimed
        );
        assert_eq!(
            repo.take_over("key1", &a, &b, ttl)
                .await
                .expect("take over key1"),
            TakeOverOutcome::TakenOver
        );
        assert_eq!(
            repo.commit("key1", &a).await.expect("late commit key1"),
            CommitOutcome::LostLease
        );
        assert_eq!(
            repo.release("key1", &a).await.expect("late release key1"),
            ReleaseOutcome::NotHeld
        );
        assert_eq!(
            repo.commit("key1", &b).await.expect("owner commit key1"),
            CommitOutcome::Committed
        );

        // Ordering 2: the successor commits before the dead owner's write.
        assert_eq!(
            repo.claim("key2", &a, ttl).await.expect("claim key2"),
            ClaimOutcome::Claimed
        );
        assert_eq!(
            repo.take_over("key2", &a, &b, ttl)
                .await
                .expect("take over key2"),
            TakeOverOutcome::TakenOver
        );
        assert_eq!(
            repo.commit("key2", &b).await.expect("owner commit key2"),
            CommitOutcome::Committed
        );
        assert_eq!(
            repo.commit("key2", &a).await.expect("late commit key2"),
            CommitOutcome::LostLease
        );
    }

    #[tokio::test]
    async fn expiry_through_injected_clock() {
        let (clock, reader) = fake_clock(Instant::now());
        let repo = MemoryIdempotentRepository::new_with_clock("test", DEFAULT_MAX_ENTRIES, reader);
        let a = token("token-a");
        let b = token("token-b");
        let ttl = Duration::from_secs(60);

        assert_eq!(
            repo.claim("k", &a, ttl).await.expect("claim a"),
            ClaimOutcome::Claimed
        );
        advance(&clock, Duration::from_secs(3600));
        assert_eq!(
            repo.commit("k", &a).await.expect("expired commit"),
            CommitOutcome::LostLease
        );
        assert_eq!(
            repo.claim("k", &b, ttl).await.expect("claim b"),
            ClaimOutcome::Claimed
        );
        assert!(
            !repo.add("k").await.expect("add over live claim"),
            "add must not displace a live claim"
        );
    }

    #[tokio::test]
    async fn eviction_prefers_committed_over_live_claim() {
        let repo = MemoryIdempotentRepository::new_with_max_entries("test", 2);
        let a = token("token-a");
        let b = token("token-b");

        assert!(repo.add("old").await.expect("add old"));
        assert!(repo.contains("old").await.expect("old is committed"));
        assert_eq!(
            repo.claim("live", &a, Duration::from_secs(3600))
                .await
                .expect("claim live"),
            ClaimOutcome::Claimed
        );

        assert!(
            repo.add("new").await.expect("add new at cap"),
            "a new key must be admitted at cap"
        );
        assert!(
            !repo.contains("old").await.expect("contains old"),
            "the committed record must be evicted before the live claim"
        );
        assert_eq!(
            repo.claim("live", &b, Duration::from_secs(3600))
                .await
                .expect("claim live again"),
            ClaimOutcome::HeldBy(a.clone()),
            "the live claim must survive eviction"
        );
        assert!(repo.contains("new").await.expect("new is committed"));
    }

    /// Tier 1 of the eviction order: an expired claim is evicted before a
    /// committed record, even when the committed record has an older
    /// insertion sequence.
    #[tokio::test]
    async fn eviction_prefers_expired_claim_over_committed() {
        let (clock, reader) = fake_clock(Instant::now());
        let repo = MemoryIdempotentRepository::new_with_clock("test", 2, reader);
        let a = token("token-a");
        let b = token("token-b");
        let c = token("token-c");

        assert_eq!(
            repo.claim("e1", &a, Duration::from_secs(60))
                .await
                .expect("claim e1"),
            ClaimOutcome::Claimed
        );
        assert!(repo.add("old").await.expect("add old"));
        assert_eq!(
            repo.len(),
            2,
            "the claim and the committed record fill the cap"
        );

        advance(&clock, Duration::from_secs(3600));
        // At cap: this insert must evict the expired claim, not the older
        // committed record.
        assert_eq!(
            repo.claim("live", &b, Duration::from_secs(3600))
                .await
                .expect("claim live"),
            ClaimOutcome::Claimed
        );

        assert!(
            repo.contains("old").await.expect("contains old"),
            "the committed record must survive while an expired claim exists"
        );
        assert_eq!(
            repo.claim("live", &c, Duration::from_secs(3600))
                .await
                .expect("claim live again"),
            ClaimOutcome::HeldBy(b.clone()),
            "the live claim must survive eviction"
        );
        assert_eq!(
            repo.claim("e1", &c, Duration::from_secs(60))
                .await
                .expect("claim e1 again"),
            ClaimOutcome::Claimed,
            "the expired claim must have been evicted"
        );
    }

    #[tokio::test]
    async fn ttl_validation_rejects_submillisecond() {
        let repo = new_repo();
        let a = token("token-a");

        let err = repo
            .claim("k", &a, Duration::from_micros(500))
            .await
            .expect_err("sub-millisecond ttl must be rejected");
        assert!(matches!(err, CamelError::Config(_)), "got {err:?}");
        assert!(!repo.contains("k").await.expect("contains after reject"));
        assert_eq!(repo.len(), 0, "a rejected claim must not store a record");
    }
}
