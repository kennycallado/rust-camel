//! Redb-backed persistent idempotent repository.
//!
//! # Schema
//!
//! One table: `idempotent_reservations` (`&str → &[u8]`), one row per key.
//!
//! # Value encoding
//!
//! - `Committed`: the single byte `0`.
//! - `Claimed`: the byte `1`, followed by the expiry as Unix milliseconds
//!   (`u64`, big-endian), followed by the owner token UTF-8 bytes.
//!
//! An unknown tag, an empty value, or a truncated claimed value is a
//! decode failure surfaced as [`CamelError::Io`] — never a silent miss.
//!
//! Expiry uses an injected wall clock (`new_with_clock`, default
//! [`SystemTime::now`]). A claim is expired once
//! `expiry_ms <= now_millis()`, and an expired claim is treated as
//! absent by every operation.
//!
//! # Migration
//!
//! Version 1 stored membership in `idempotent_keys` (`&str → ()`). The
//! first open of a legacy database copies every legacy row into
//! `idempotent_reservations` as `Committed` (never overwriting an
//! existing row) and drops the legacy table, all inside the single write
//! transaction that creates the new table. The migration is one-way:
//! there is no downgrade path and no compatibility shim. Reopening a
//! migrated database is a no-op.
//!
//! # Atomicity
//!
//! Every mutating operation decides and writes inside one write
//! transaction, so a detached write carries its token check with it.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use camel_api::{
    CamelError, ClaimOutcome, CommitOutcome, IdempotentRepository, ReleaseOutcome,
    ReservationToken, TakeOverOutcome, validate_reservation_ttl,
};
use redb::{Durability, ReadableDatabase, ReadableTable, TableDefinition, TableHandle};

use crate::lifecycle::adapters::redb_journal::JournalDurability;

// ── Table definitions ─────────────────────────────────────────────────────────

/// Reservation table: one encoded state per key.
const RESERVATIONS_TABLE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("idempotent_reservations");

/// Legacy v1 membership table. Only the one-way migration reads or drops
/// it — never opened unconditionally, because `open_table` would create it.
const LEGACY_KEYS_TABLE: TableDefinition<&str, ()> = TableDefinition::new(LEGACY_TABLE_NAME);
const LEGACY_TABLE_NAME: &str = "idempotent_keys";

const COMMITTED_TAG: u8 = 0;
const CLAIMED_TAG: u8 = 1;
/// `1` tag byte + `8` expiry bytes.
const CLAIMED_HEADER_LEN: usize = 9;

/// Injectable wall clock for claim expiry and deterministic tests.
///
/// Mirrors `OffloadClock` in `crate::cache::offload`.
pub type RedbClock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// The default production clock: [`SystemTime::now`].
pub fn default_redb_clock() -> RedbClock {
    Arc::new(SystemTime::now)
}

/// Decoded row payload.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StoredState {
    Committed,
    Claimed { expiry_ms: u64, token: String },
}

impl StoredState {
    /// A claim is expired once its expiry has been reached; committed
    /// records never expire.
    fn is_expired(&self, now_ms: u64) -> bool {
        match self {
            Self::Committed => false,
            Self::Claimed { expiry_ms, .. } => *expiry_ms <= now_ms,
        }
    }
}

/// Encode a state for the reservation table.
fn encode_value(state: &StoredState) -> Vec<u8> {
    match state {
        StoredState::Committed => vec![COMMITTED_TAG],
        StoredState::Claimed { expiry_ms, token } => {
            let mut raw = Vec::with_capacity(CLAIMED_HEADER_LEN + token.len());
            raw.push(CLAIMED_TAG);
            raw.extend_from_slice(&expiry_ms.to_be_bytes());
            raw.extend_from_slice(token.as_bytes());
            raw
        }
    }
}

/// Decode a reservation-table value.
///
/// # Errors
///
/// Returns [`CamelError::Io`] naming the decode failure for an empty or
/// truncated value, an unknown tag, an over-long committed value, or a
/// claimed token that is not UTF-8.
fn decode_value(raw: &[u8]) -> Result<StoredState, CamelError> {
    match raw.split_first() {
        None => Err(CamelError::Io(
            "redb idempotent decode: empty value".to_string(),
        )),
        Some((&COMMITTED_TAG, [])) => Ok(StoredState::Committed),
        Some((&COMMITTED_TAG, rest)) => Err(CamelError::Io(format!(
            "redb idempotent decode: committed value has {} trailing bytes",
            rest.len()
        ))),
        Some((&CLAIMED_TAG, rest)) => {
            if rest.len() < CLAIMED_HEADER_LEN - 1 {
                return Err(CamelError::Io(format!(
                    "redb idempotent decode: truncated claimed value ({} bytes, need at least {})",
                    raw.len(),
                    CLAIMED_HEADER_LEN
                )));
            }
            let (expiry, token) = rest.split_at(CLAIMED_HEADER_LEN - 1);
            let mut expiry_bytes = [0u8; 8];
            expiry_bytes.copy_from_slice(expiry);
            let token = std::str::from_utf8(token).map_err(|e| {
                CamelError::Io(format!(
                    "redb idempotent decode: claimed value is not UTF-8: {e}"
                ))
            })?;
            Ok(StoredState::Claimed {
                expiry_ms: u64::from_be_bytes(expiry_bytes),
                token: token.to_string(),
            })
        }
        Some((tag, _)) => Err(CamelError::Io(format!(
            "redb idempotent decode: unknown state tag {tag}"
        ))),
    }
}

/// Wrap a decoded holder string back into a token.
fn holder_token(holder: String) -> Result<ReservationToken, CamelError> {
    ReservationToken::new(holder).map_err(|_| {
        CamelError::Io("redb idempotent decode: stored claim token is empty".to_string())
    })
}

// ── Repository ────────────────────────────────────────────────────────────────

/// Redb-backed implementation of `IdempotentRepository`.
///
/// `Arc<Database>` allows cheap cloning — all clones share the same
/// underlying redb file handle. `redb::Database` is `Send + Sync`.
pub struct RedbIdempotentRepository {
    name: String,
    path: PathBuf,
    /// Shared redb database handle. `Arc<Database>` is `Send + Sync` and clones
    /// cheaply so each `spawn_blocking` closure can take its own reference.
    db: Arc<redb::Database>,
    durability: JournalDurability,
    /// Wall clock used for claim expiry.
    clock: RedbClock,
}

impl RedbIdempotentRepository {
    /// Open (or create) the redb database at `path`, migrate any legacy
    /// `idempotent_keys` rows, and create the reservations table.
    ///
    /// Parent directories are created if they do not exist. The whole
    /// open sequence is offloaded to `tokio::task::spawn_blocking` because
    /// `redb::Database::create` is blocking.
    pub async fn new(
        name: impl Into<String>,
        path: impl Into<PathBuf>,
        durability: JournalDurability,
    ) -> Result<Self, CamelError> {
        Self::new_with_clock(name, path, durability, default_redb_clock()).await
    }

    /// [`Self::new`] with an injected wall clock. The clock drives claim
    /// expiry only; tests advance it instead of sleeping.
    pub async fn new_with_clock(
        name: impl Into<String>,
        path: impl Into<PathBuf>,
        durability: JournalDurability,
        clock: RedbClock,
    ) -> Result<Self, CamelError> {
        let name = name.into();
        let path: PathBuf = path.into();
        let path_for_db = path.clone();
        let db = tokio::task::spawn_blocking(move || {
            if let Some(parent) = path_for_db.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| CamelError::Io(format!("redb create_dir_all: {e}")))?;
            }
            let db = redb::Database::create(&path_for_db)
                .map_err(|e| CamelError::Io(format!("redb open: {e}")))?;
            let wtx = db
                .begin_write()
                .map_err(|e| CamelError::Io(format!("redb begin_write: {e}")))?;
            // Detect the legacy table BEFORE opening any table: `open_table`
            // CREATES a missing table, and a fresh database must not gain an
            // empty legacy table.
            let legacy_exists = {
                let mut tables = wtx
                    .list_tables()
                    .map_err(|e| CamelError::Io(format!("redb list_tables: {e}")))?;
                tables.any(|handle| handle.name() == LEGACY_TABLE_NAME)
            };
            let legacy_keys: Vec<String> = if legacy_exists {
                let table = wtx
                    .open_table(LEGACY_KEYS_TABLE)
                    .map_err(|e| CamelError::Io(format!("redb open_table (legacy): {e}")))?;
                table
                    .iter()
                    .map_err(|e| CamelError::Io(format!("redb iter (legacy): {e}")))?
                    .map(|row| row.map(|(key, _)| key.value().to_string()))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| CamelError::Io(format!("redb iter item (legacy): {e}")))?
            } else {
                Vec::new()
            };
            // Create the new table and copy legacy rows as committed. Rows
            // already present in the new table win (never overwritten).
            {
                let mut table = wtx
                    .open_table(RESERVATIONS_TABLE)
                    .map_err(|e| CamelError::Io(format!("redb open_table: {e}")))?;
                let committed = encode_value(&StoredState::Committed);
                for key in &legacy_keys {
                    let present = table
                        .get(key.as_str())
                        .map_err(|e| CamelError::Io(format!("redb get (migration): {e}")))?
                        .is_some();
                    if !present {
                        table
                            .insert(key.as_str(), committed.as_slice())
                            .map_err(|e| CamelError::Io(format!("redb insert (migration): {e}")))?;
                    }
                }
            }
            if legacy_exists {
                wtx.delete_table(LEGACY_KEYS_TABLE)
                    .map_err(|e| CamelError::Io(format!("redb delete_table (legacy): {e}")))?;
            }
            wtx.commit()
                .map_err(|e| CamelError::Io(format!("redb commit: {e}")))?;
            Ok::<_, CamelError>(db)
        })
        .await
        .map_err(|e| CamelError::Io(format!("spawn_blocking join: {e}")))??;

        Ok(Self {
            name,
            path,
            db: Arc::new(db),
            durability,
            clock,
        })
    }

    /// Map our domain `JournalDurability` onto redb's `Durability` knob.
    /// Mirrors `RedbRuntimeEventJournal::redb_durability` so write-txn
    /// durability is consistent across the runtime.
    fn redb_durability(&self) -> Durability {
        match self.durability {
            JournalDurability::Immediate => Durability::Immediate,
            JournalDurability::Eventual => Durability::None,
        }
    }

    /// Current wall-clock time in Unix milliseconds. Pre-epoch reads
    /// saturate to 0.
    fn now_millis(&self) -> u64 {
        (self.clock)()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as u64)
            .unwrap_or(0)
    }

    /// `now_ms + ttl` as Unix milliseconds.
    fn expiry_millis(now_ms: u64, ttl: Duration) -> u64 {
        now_ms.saturating_add(ttl.as_millis() as u64)
    }

    /// Test-only range probe: collects the keys in `[start, end)` in table
    /// order. Pins the range semantics the production code relies on.
    #[cfg(test)]
    fn test_range_keys(
        &self,
        start: std::ops::Bound<&str>,
        end: std::ops::Bound<&str>,
    ) -> Result<Vec<String>, CamelError> {
        let rtx = self
            .db
            .begin_read()
            .map_err(|e| CamelError::Io(format!("redb begin_read: {e}")))?;
        let table = rtx
            .open_table(RESERVATIONS_TABLE)
            .map_err(|e| CamelError::Io(format!("redb open_table: {e}")))?;
        let mut keys = Vec::new();
        for row in table
            .range((start, end))
            .map_err(|e| CamelError::Io(format!("redb range: {e}")))?
        {
            let (k, _v) = row.map_err(|e| CamelError::Io(format!("redb range item: {e}")))?;
            keys.push(k.value().to_string());
        }
        Ok(keys)
    }
}

// ── IdempotentRepository impl ─────────────────────────────────────────────────

#[async_trait]
impl IdempotentRepository for RedbIdempotentRepository {
    fn name(&self) -> &str {
        &self.name
    }

    async fn contains(&self, key: &str) -> Result<bool, CamelError> {
        let db = Arc::clone(&self.db);
        let key = key.to_string();
        tokio::task::spawn_blocking(move || {
            let rtx = db
                .begin_read()
                .map_err(|e| CamelError::Io(format!("redb begin_read: {e}")))?;
            let table = rtx
                .open_table(RESERVATIONS_TABLE)
                .map_err(|e| CamelError::Io(format!("redb open_table: {e}")))?;
            let raw = table
                .get(key.as_str())
                .map_err(|e| CamelError::Io(format!("redb get: {e}")))?;
            match raw {
                None => Ok(false),
                Some(raw) => Ok(matches!(decode_value(raw.value())?, StoredState::Committed)),
            }
        })
        .await
        .map_err(|e| CamelError::Io(format!("spawn_blocking join: {e}")))?
    }

    async fn add(&self, key: &str) -> Result<bool, CamelError> {
        let db = Arc::clone(&self.db);
        let key = key.to_string();
        let durability = self.redb_durability();
        let now_ms = self.now_millis();
        tokio::task::spawn_blocking(move || {
            let mut wtx = db
                .begin_write()
                .map_err(|e| CamelError::Io(format!("redb begin_write: {e}")))?;
            wtx.set_durability(durability)
                .map_err(|e| CamelError::Io(format!("redb set_durability: {e}")))?;
            // The write table borrows `wtx`, so it must be dropped before
            // `wtx.commit()` is called.
            let was_new = {
                let mut table = wtx
                    .open_table(RESERVATIONS_TABLE)
                    .map_err(|e| CamelError::Io(format!("redb open_table: {e}")))?;
                let current = {
                    let raw = table
                        .get(key.as_str())
                        .map_err(|e| CamelError::Io(format!("redb get: {e}")))?;
                    match raw {
                        None => None,
                        Some(raw) => Some(decode_value(raw.value())?),
                    }
                };
                // A live claim or a committed record keeps the slot.
                if current
                    .as_ref()
                    .is_some_and(|state| !state.is_expired(now_ms))
                {
                    false
                } else {
                    let value = encode_value(&StoredState::Committed);
                    table
                        .insert(key.as_str(), value.as_slice())
                        .map_err(|e| CamelError::Io(format!("redb insert: {e}")))?;
                    true
                }
            };
            wtx.commit()
                .map_err(|e| CamelError::Io(format!("redb commit: {e}")))?;
            Ok(was_new)
        })
        .await
        .map_err(|e| CamelError::Io(format!("spawn_blocking join: {e}")))?
    }

    async fn remove(&self, key: &str) -> Result<(), CamelError> {
        let db = Arc::clone(&self.db);
        let key = key.to_string();
        let durability = self.redb_durability();
        tokio::task::spawn_blocking(move || {
            let mut wtx = db
                .begin_write()
                .map_err(|e| CamelError::Io(format!("redb begin_write: {e}")))?;
            wtx.set_durability(durability)
                .map_err(|e| CamelError::Io(format!("redb set_durability: {e}")))?;
            {
                let mut table = wtx
                    .open_table(RESERVATIONS_TABLE)
                    .map_err(|e| CamelError::Io(format!("redb open_table: {e}")))?;
                // The returned `Option` is intentionally ignored — `remove` is
                // idempotent per the trait contract and deletes any state.
                let _ = table
                    .remove(key.as_str())
                    .map_err(|e| CamelError::Io(format!("redb remove: {e}")))?;
            }
            wtx.commit()
                .map_err(|e| CamelError::Io(format!("redb commit: {e}")))?;
            Ok(())
        })
        .await
        .map_err(|e| CamelError::Io(format!("spawn_blocking join: {e}")))?
    }

    async fn clear(&self) -> Result<(), CamelError> {
        let db = Arc::clone(&self.db);
        let durability = self.redb_durability();
        tokio::task::spawn_blocking(move || {
            let mut wtx = db
                .begin_write()
                .map_err(|e| CamelError::Io(format!("redb begin_write: {e}")))?;
            wtx.set_durability(durability)
                .map_err(|e| CamelError::Io(format!("redb set_durability: {e}")))?;
            {
                let mut table = wtx
                    .open_table(RESERVATIONS_TABLE)
                    .map_err(|e| CamelError::Io(format!("redb open_table: {e}")))?;
                // Collect keys into a Vec first, then drop the iterator before
                // calling `remove` — `table.iter()` borrows the table mutably
                // and would conflict with `remove` otherwise.
                let keys: Vec<String> = table
                    .iter()
                    .map_err(|e| CamelError::Io(format!("redb iter: {e}")))?
                    .map(|r| r.map(|(k, _v)| k.value().to_string()))
                    .collect::<Result<_, _>>()
                    .map_err(|e| CamelError::Io(format!("redb iter item: {e}")))?;
                for k in &keys {
                    let _ = table
                        .remove(k.as_str())
                        .map_err(|e| CamelError::Io(format!("redb remove: {e}")))?;
                }
            }
            wtx.commit()
                .map_err(|e| CamelError::Io(format!("redb commit: {e}")))?;
            Ok(())
        })
        .await
        .map_err(|e| CamelError::Io(format!("spawn_blocking join: {e}")))?
    }

    async fn claim(
        &self,
        key: &str,
        token: &ReservationToken,
        ttl: Duration,
    ) -> Result<ClaimOutcome, CamelError> {
        validate_reservation_ttl(ttl)?;
        let db = Arc::clone(&self.db);
        let key = key.to_string();
        let durability = self.redb_durability();
        let now_ms = self.now_millis();
        let expiry_ms = Self::expiry_millis(now_ms, ttl);
        let token = token.as_str().to_string();
        tokio::task::spawn_blocking(move || {
            let mut wtx = db
                .begin_write()
                .map_err(|e| CamelError::Io(format!("redb begin_write: {e}")))?;
            wtx.set_durability(durability)
                .map_err(|e| CamelError::Io(format!("redb set_durability: {e}")))?;
            let outcome = {
                let mut table = wtx
                    .open_table(RESERVATIONS_TABLE)
                    .map_err(|e| CamelError::Io(format!("redb open_table: {e}")))?;
                let current = {
                    let raw = table
                        .get(key.as_str())
                        .map_err(|e| CamelError::Io(format!("redb get: {e}")))?;
                    match raw {
                        None => None,
                        Some(raw) => Some(decode_value(raw.value())?),
                    }
                };
                match current {
                    Some(state) if !state.is_expired(now_ms) => match state {
                        StoredState::Committed => ClaimOutcome::Committed,
                        StoredState::Claimed { token, .. } => {
                            ClaimOutcome::HeldBy(holder_token(token)?)
                        }
                    },
                    _ => {
                        let value = encode_value(&StoredState::Claimed { expiry_ms, token });
                        table
                            .insert(key.as_str(), value.as_slice())
                            .map_err(|e| CamelError::Io(format!("redb insert: {e}")))?;
                        ClaimOutcome::Claimed
                    }
                }
            };
            wtx.commit()
                .map_err(|e| CamelError::Io(format!("redb commit: {e}")))?;
            Ok(outcome)
        })
        .await
        .map_err(|e| CamelError::Io(format!("spawn_blocking join: {e}")))?
    }

    async fn take_over(
        &self,
        key: &str,
        old_token: &ReservationToken,
        new_token: &ReservationToken,
        ttl: Duration,
    ) -> Result<TakeOverOutcome, CamelError> {
        validate_reservation_ttl(ttl)?;
        let db = Arc::clone(&self.db);
        let key = key.to_string();
        let durability = self.redb_durability();
        let now_ms = self.now_millis();
        let expiry_ms = Self::expiry_millis(now_ms, ttl);
        let old_token = old_token.as_str().to_string();
        let new_token = new_token.as_str().to_string();
        tokio::task::spawn_blocking(move || {
            let mut wtx = db
                .begin_write()
                .map_err(|e| CamelError::Io(format!("redb begin_write: {e}")))?;
            wtx.set_durability(durability)
                .map_err(|e| CamelError::Io(format!("redb set_durability: {e}")))?;
            let outcome = {
                let mut table = wtx
                    .open_table(RESERVATIONS_TABLE)
                    .map_err(|e| CamelError::Io(format!("redb open_table: {e}")))?;
                let current = {
                    let raw = table
                        .get(key.as_str())
                        .map_err(|e| CamelError::Io(format!("redb get: {e}")))?;
                    match raw {
                        None => None,
                        Some(raw) => Some(decode_value(raw.value())?),
                    }
                };
                match current {
                    None => TakeOverOutcome::Absent,
                    Some(state) if state.is_expired(now_ms) => TakeOverOutcome::Absent,
                    Some(StoredState::Committed) => TakeOverOutcome::Committed,
                    Some(StoredState::Claimed { token, .. }) if token == old_token => {
                        let value = encode_value(&StoredState::Claimed {
                            expiry_ms,
                            token: new_token,
                        });
                        table
                            .insert(key.as_str(), value.as_slice())
                            .map_err(|e| CamelError::Io(format!("redb insert: {e}")))?;
                        TakeOverOutcome::TakenOver
                    }
                    Some(StoredState::Claimed { token, .. }) => {
                        TakeOverOutcome::HeldBy(holder_token(token)?)
                    }
                }
            };
            wtx.commit()
                .map_err(|e| CamelError::Io(format!("redb commit: {e}")))?;
            Ok(outcome)
        })
        .await
        .map_err(|e| CamelError::Io(format!("spawn_blocking join: {e}")))?
    }

    async fn commit(
        &self,
        key: &str,
        token: &ReservationToken,
    ) -> Result<CommitOutcome, CamelError> {
        let db = Arc::clone(&self.db);
        let key = key.to_string();
        let durability = self.redb_durability();
        let now_ms = self.now_millis();
        let token = token.as_str().to_string();
        tokio::task::spawn_blocking(move || {
            let mut wtx = db
                .begin_write()
                .map_err(|e| CamelError::Io(format!("redb begin_write: {e}")))?;
            wtx.set_durability(durability)
                .map_err(|e| CamelError::Io(format!("redb set_durability: {e}")))?;
            let outcome = {
                let mut table = wtx
                    .open_table(RESERVATIONS_TABLE)
                    .map_err(|e| CamelError::Io(format!("redb open_table: {e}")))?;
                let current = {
                    let raw = table
                        .get(key.as_str())
                        .map_err(|e| CamelError::Io(format!("redb get: {e}")))?;
                    match raw {
                        None => None,
                        Some(raw) => Some(decode_value(raw.value())?),
                    }
                };
                match current {
                    Some(StoredState::Claimed {
                        expiry_ms,
                        token: holder,
                    }) if holder == token && expiry_ms > now_ms => {
                        let value = encode_value(&StoredState::Committed);
                        table
                            .insert(key.as_str(), value.as_slice())
                            .map_err(|e| CamelError::Io(format!("redb insert: {e}")))?;
                        CommitOutcome::Committed
                    }
                    _ => CommitOutcome::LostLease,
                }
            };
            wtx.commit()
                .map_err(|e| CamelError::Io(format!("redb commit: {e}")))?;
            Ok(outcome)
        })
        .await
        .map_err(|e| CamelError::Io(format!("spawn_blocking join: {e}")))?
    }

    async fn release(
        &self,
        key: &str,
        token: &ReservationToken,
    ) -> Result<ReleaseOutcome, CamelError> {
        let db = Arc::clone(&self.db);
        let key = key.to_string();
        let durability = self.redb_durability();
        let now_ms = self.now_millis();
        let token = token.as_str().to_string();
        tokio::task::spawn_blocking(move || {
            let mut wtx = db
                .begin_write()
                .map_err(|e| CamelError::Io(format!("redb begin_write: {e}")))?;
            wtx.set_durability(durability)
                .map_err(|e| CamelError::Io(format!("redb set_durability: {e}")))?;
            let outcome = {
                let mut table = wtx
                    .open_table(RESERVATIONS_TABLE)
                    .map_err(|e| CamelError::Io(format!("redb open_table: {e}")))?;
                let current = {
                    let raw = table
                        .get(key.as_str())
                        .map_err(|e| CamelError::Io(format!("redb get: {e}")))?;
                    match raw {
                        None => None,
                        Some(raw) => Some(decode_value(raw.value())?),
                    }
                };
                match current {
                    Some(StoredState::Claimed {
                        expiry_ms,
                        token: holder,
                    }) if holder == token && expiry_ms > now_ms => {
                        let _ = table
                            .remove(key.as_str())
                            .map_err(|e| CamelError::Io(format!("redb remove: {e}")))?;
                        ReleaseOutcome::Released
                    }
                    _ => ReleaseOutcome::NotHeld,
                }
            };
            wtx.commit()
                .map_err(|e| CamelError::Io(format!("redb commit: {e}")))?;
            Ok(outcome)
        })
        .await
        .map_err(|e| CamelError::Io(format!("spawn_blocking join: {e}")))?
    }
}

impl fmt::Debug for RedbIdempotentRepository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedbIdempotentRepository")
            .field("name", &self.name)
            .field("path", &self.path)
            .field("durability", &self.durability)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use camel_api::{
        CamelError, Exchange, IdempotentRepository, Message, OutcomePipeline, OutcomeSegment,
        PipelineOutcome, Value,
    };
    use camel_processor::{IdempotentConsumerSegment, MessageIdSource};
    use tempfile::{TempDir, tempdir};

    use crate::idempotent::RedbIdempotentRepository;
    use crate::lifecycle::adapters::redb_journal::JournalDurability;

    /// Open a repo at `<tmp>/idempotent.redb` with `Immediate` durability.
    async fn new_repo(tmp: &TempDir) -> RedbIdempotentRepository {
        let path = tmp.path().join("idempotent.redb");
        RedbIdempotentRepository::new("redb", path, JournalDurability::Immediate)
            .await
            .expect("open redb repo")
    }

    #[tokio::test]
    async fn redb_repo_construct_opens_database_and_creates_parent() {
        let dir = tempdir().expect("tempdir");
        let path = dir
            .path()
            .join("nested")
            .join("dir")
            .join("idempotent.redb");
        // Parent does not exist yet — `new` must create it.
        assert!(!path.parent().expect("parent").exists());

        let result =
            RedbIdempotentRepository::new("redb", path.clone(), JournalDurability::Immediate).await;

        assert!(result.is_ok(), "expected Ok, got {result:?}");
        assert!(path.exists(), "redb file must exist after construct");
    }

    #[tokio::test]
    async fn redb_repo_construct_fails_when_parent_is_a_regular_file() {
        let dir = tempdir().expect("tempdir");
        let blocker = dir.path().join("blocker");
        // A regular file, not a directory — `create_dir_all` must fail.
        std::fs::write(&blocker, b"not a dir").expect("write blocker");
        let path = blocker.join("idempotent.redb");

        let result =
            RedbIdempotentRepository::new("redb", path, JournalDurability::Immediate).await;

        assert!(
            matches!(result, Err(CamelError::Io(_))),
            "expected Err(CamelError::Io(_)), got {result:?}"
        );
    }

    #[tokio::test]
    async fn redb_repo_debug_impl_does_not_require_database_debug() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("idempotent.redb");
        let repo = RedbIdempotentRepository::new("redb", path, JournalDurability::Immediate)
            .await
            .expect("construct");

        let dbg = format!("{repo:?}");
        assert!(
            dbg.contains("RedbIdempotentRepository"),
            "Debug output must contain struct name, got: {dbg}"
        );
        assert!(
            dbg.contains("redb"),
            "Debug output must contain name, got: {dbg}"
        );
    }

    #[tokio::test]
    async fn redb_repo_add_new_key_returns_true_duplicate_returns_false() {
        let dir = tempdir().expect("tempdir");
        let repo = new_repo(&dir).await;

        let first = repo.add("msg-1").await.expect("first add");
        let second = repo.add("msg-1").await.expect("second add");

        assert!(first, "first add of new key must return Ok(true)");
        assert!(!second, "second add of same key must return Ok(false)");
    }

    #[tokio::test]
    async fn redb_repo_contains_reflects_add_and_remove() {
        let dir = tempdir().expect("tempdir");
        let repo = new_repo(&dir).await;
        repo.add("msg-1").await.expect("setup add");

        let before = repo.contains("msg-1").await.expect("contains before");
        repo.remove("msg-1").await.expect("remove");
        let after = repo.contains("msg-1").await.expect("contains after");

        assert!(before, "contains must report present after add");
        assert!(!after, "contains must report absent after remove");
    }

    #[tokio::test]
    async fn redb_repo_clear_removes_all_keys() {
        let dir = tempdir().expect("tempdir");
        let repo = new_repo(&dir).await;
        for k in ["a", "b", "c"] {
            repo.add(k).await.expect("setup add");
        }

        repo.clear().await.expect("clear");

        for k in ["a", "b", "c"] {
            let present = repo.contains(k).await.expect("contains after clear");
            assert!(!present, "key {k} must be gone after clear");
        }
    }

    #[tokio::test]
    async fn redb_repository_range_semantics_unchanged() {
        let dir = tempdir().expect("tempdir");
        let repo = new_repo(&dir).await;
        repo.add("a").await.expect("add a");
        repo.add("b").await.expect("add b");
        repo.add("c").await.expect("add c");

        let keys = repo
            .test_range_keys(
                std::ops::Bound::Included("a"),
                std::ops::Bound::Excluded("c"),
            )
            .expect("range");

        // Pins redb 5's inclusive-lower/exclusive-upper tuple-`KeyRange`
        // semantics: identical to the redb 4 `range::<&str>` call.
        assert_eq!(keys, vec!["a".to_string(), "b".to_string()]);
    }

    #[tokio::test]
    async fn redb_repo_keys_persist_across_reopened_handle() {
        let dir = tempdir().expect("tempdir");
        {
            let repo_a = new_repo(&dir).await;
            repo_a.add("msg-1").await.expect("setup add");
            // repo_a dropped here, closing the underlying redb file handle.
        }
        let repo_b = new_repo(&dir).await;
        let present = repo_b
            .contains("msg-1")
            .await
            .expect("contains after reopen");
        assert!(
            present,
            "key added by repo A must be visible to repo B after reopen"
        );
    }

    #[tokio::test]
    async fn redb_repo_concurrent_add_same_key_yields_one_success() {
        let dir = tempdir().expect("tempdir");
        let repo = new_repo(&dir).await;

        let (a, b) = tokio::join!(repo.add("k"), repo.add("k"));

        // `CamelError` does not implement `PartialEq`, so use `.as_ref().is_ok_and`
        // to extract the success value rather than `Result == Ok(...)`. Semantics
        // are identical to the spec's `(a == Ok(true)) ^ (b == Ok(true))`.
        // Exactly one writer must observe the slot as empty.
        assert!(
            a.as_ref().is_ok_and(|v| *v) ^ b.as_ref().is_ok_and(|v| *v),
            "exactly one branch must report Ok(true); got a={a:?}, b={b:?}"
        );
        // The other branch must report Ok(false) (already present).
        assert!(
            a.as_ref().is_ok_and(|v| !*v) ^ b.as_ref().is_ok_and(|v| !*v),
            "the other branch must report Ok(false); got a={a:?}, b={b:?}"
        );
    }

    #[tokio::test]
    async fn redb_repo_eventual_durability_commits_without_fsync() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("idempotent.redb");
        let repo = RedbIdempotentRepository::new("redb", path, JournalDurability::Eventual)
            .await
            .expect("open eventual repo");

        let added = repo.add("x").await.expect("add with eventual durability");
        assert!(added, "eventual-durability add must succeed for a new key");
    }

    // ── Apache-Camel-IdempotentRepository contract hardening ──

    /// `clear()` on an empty repository must succeed (no panic, no error).
    /// Mirrors Apache Camel's `AbstractIdempotentRepositoryTest.clearIsEmpty`
    /// contract edge: clear-when-empty is a valid no-op.
    #[tokio::test]
    async fn redb_repo_clear_on_empty_returns_ok() {
        let dir = tempdir().expect("tempdir");
        let repo = new_repo(&dir).await;

        let result = repo.clear().await;
        assert!(
            result.is_ok(),
            "clear on an empty repo must succeed, got {result:?}"
        );
    }

    /// `remove()` of a key that was never added must succeed (idempotent remove).
    /// The `IdempotentRepository` trait contract states: "Succeeds even if the
    /// key does not exist." Verifies post-condition: the key remains absent.
    #[tokio::test]
    async fn redb_repo_remove_nonexistent_key_returns_ok() {
        let dir = tempdir().expect("tempdir");
        let repo = new_repo(&dir).await;

        let result = repo.remove("ghost").await;
        assert!(
            result.is_ok(),
            "remove of absent key must succeed, got {result:?}"
        );
        let present = repo
            .contains("ghost")
            .await
            .expect("contains after remove-of-absent");
        assert!(
            !present,
            "absent key must remain absent after a no-op remove"
        );
    }

    // ── Test helpers for the end-to-end dedup test below ──

    /// `ScriptedChild` records a single invocation and returns a configurable
    /// `PipelineOutcome`. Mirrors the helper of the same name in
    /// `camel-processor::idempotent_consumer::tests`, but scoped to this
    /// test module so the test does not depend on private types.
    struct ScriptedChild {
        outcome: PipelineOutcome,
        invoked: Arc<AtomicBool>,
    }

    impl OutcomePipeline for ScriptedChild {
        fn clone_box(&self) -> Box<dyn OutcomePipeline> {
            // The test never clones the segment that owns this child.
            unreachable!("clone_box not used in redb_repo dedup test")
        }

        fn run<'a>(
            &'a mut self,
            exchange: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            self.invoked
                .store(true, std::sync::atomic::Ordering::SeqCst);
            let outcome = std::mem::replace(
                &mut self.outcome,
                PipelineOutcome::Completed(Exchange::new(Message::new(""))),
            );
            Box::pin(async move { outcome_with_exchange(outcome, exchange) })
        }
    }

    /// Replace the placeholder exchange inside a scripted outcome with the
    /// real exchange passed to `run`. Keeps the variant, swaps the payload.
    fn outcome_with_exchange(outcome: PipelineOutcome, exchange: Exchange) -> PipelineOutcome {
        match outcome {
            PipelineOutcome::Completed(_) => PipelineOutcome::Completed(exchange),
            PipelineOutcome::Stopped(_) => PipelineOutcome::Stopped(exchange),
            PipelineOutcome::Failed(e) => PipelineOutcome::Failed(e),
        }
    }

    /// Key extractor that reads the `id` header and returns its string value.
    fn header_id_extractor() -> MessageIdSource {
        MessageIdSource::Sync(Arc::new(|ex: &Exchange| {
            ex.input
                .header("id")
                .and_then(|v| v.as_str().map(|s| s.to_string()))
        }))
    }

    /// Build a non-eager `IdempotentConsumerSegment` with the supplied repo
    /// and a `ScriptedChild` returning `child_outcome`. Returns the segment
    /// plus a shared `AtomicBool` that flips to `true` iff the child runs.
    fn build_redb_segment(
        repo: Arc<dyn IdempotentRepository>,
        child_outcome: PipelineOutcome,
    ) -> (IdempotentConsumerSegment, Arc<AtomicBool>) {
        let invoked = Arc::new(AtomicBool::new(false));
        let child = ScriptedChild {
            outcome: child_outcome,
            invoked: invoked.clone(),
        };
        let segment = IdempotentConsumerSegment::new(
            repo,
            header_id_extractor(),
            OutcomeSegment::new(Box::new(child)),
            false, // non-eager: key added after child Completed
            false, // remove_on_failure: keep key even if child fails
            camel_processor::OnMissingKey::Fail,
            None, // namespace
            Arc::new(camel_component_api::test_support::NoopRuntimeObservability),
            camel_processor::DEFAULT_RESERVATION_TTL,
        )
        .expect("valid namespace");
        (segment, invoked)
    }

    fn exchange_with_header_id(id: &str) -> Exchange {
        let mut ex = Exchange::new(Message::new("payload"));
        ex.input.set_header("id", Value::String(id.into()));
        ex
    }

    // ── End-to-end dedup test (Apache Camel `FileIdempotentConsumerTest`) ──
    // Proves the redb repository actually deduplicates when driven by the
    // `IdempotentConsumerSegment`, with a real persistent backend and the
    // real outcome pipeline — not a `MockRepo`.
    #[tokio::test]
    async fn redb_repo_drives_idempotent_consumer_dedup_e2e() {
        let dir = tempdir().expect("tempdir");
        let repo: Arc<dyn IdempotentRepository> = Arc::new(new_repo(&dir).await);

        // Run #1: new key "X" → child MUST run, repo MUST record "X".
        let (mut seg1, invoked1) = build_redb_segment(
            repo.clone(),
            PipelineOutcome::Completed(Exchange::new(Message::new(""))),
        );
        let outcome1 = seg1.run(exchange_with_header_id("X")).await;
        assert!(
            matches!(outcome1, PipelineOutcome::Completed(_)),
            "first X delivery must produce Completed, got {outcome1:?}"
        );
        assert!(
            invoked1.load(std::sync::atomic::Ordering::SeqCst),
            "child MUST run for new key X"
        );
        assert!(
            repo.contains("X").await.expect("contains X after run 1"),
            "X must be present in redb after first successful run"
        );

        // Run #2: duplicate "X" → child MUST NOT run; segment short-circuits.
        // Configure the child to return Failed so any accidental invocation
        // is doubly visible (the outcome assertion below also fails).
        let (mut seg2, invoked2) = build_redb_segment(
            repo.clone(),
            PipelineOutcome::Failed(CamelError::ProcessorError(
                "duplicate must not reach the child".into(),
            )),
        );
        let outcome2 = seg2.run(exchange_with_header_id("X")).await;
        assert!(
            matches!(outcome2, PipelineOutcome::Completed(_)),
            "duplicate X MUST short-circuit to Completed, got {outcome2:?}"
        );
        assert!(
            !invoked2.load(std::sync::atomic::Ordering::SeqCst),
            "child MUST NOT run for duplicate X (idempotent filter)"
        );

        // Run #3: new key "Y" → child MUST run, repo MUST record "Y".
        let (mut seg3, invoked3) = build_redb_segment(
            repo.clone(),
            PipelineOutcome::Completed(Exchange::new(Message::new(""))),
        );
        let outcome3 = seg3.run(exchange_with_header_id("Y")).await;
        assert!(
            matches!(outcome3, PipelineOutcome::Completed(_)),
            "first Y delivery must produce Completed, got {outcome3:?}"
        );
        assert!(
            invoked3.load(std::sync::atomic::Ordering::SeqCst),
            "child MUST run for new key Y"
        );
        assert!(
            repo.contains("Y").await.expect("contains Y after run 3"),
            "Y must be present in redb after third successful run"
        );
        // X must still be present from run #1 (clear on dup did not happen).
        assert!(
            repo.contains("X").await.expect("contains X after run 3"),
            "X must still be present after duplicate was filtered"
        );
    }

    // ── Fenced reservations and one-way migration ────────────────────

    use camel_api::{ClaimOutcome, CommitOutcome, ReleaseOutcome, ReservationToken};
    use redb::{ReadableDatabase, TableHandle};
    use std::sync::Mutex;
    use std::time::{Duration, SystemTime};

    const LEGACY_TABLE_NAME: &str = "idempotent_keys";

    fn token(value: &str) -> ReservationToken {
        ReservationToken::new(value).expect("test token is non-empty")
    }

    /// Write a pre-change database: legacy `idempotent_keys` rows with no
    /// reservations table.
    fn seed_legacy_database(path: &std::path::Path, keys: &[&str]) {
        let db = redb::Database::create(path).expect("create legacy db");
        let wtx = db.begin_write().expect("legacy begin_write");
        {
            let mut table = wtx
                .open_table(redb::TableDefinition::<&str, ()>::new(LEGACY_TABLE_NAME))
                .expect("open legacy table");
            for key in keys {
                table.insert(*key, ()).expect("insert legacy row");
            }
        }
        wtx.commit().expect("legacy commit");
        drop(db);
    }

    /// Raw table names in a database file, read outside the repository.
    fn table_names(path: &std::path::Path) -> Vec<String> {
        let db = redb::Database::create(path).expect("reopen raw db");
        let rtx = db.begin_read().expect("raw begin_read");
        rtx.list_tables()
            .expect("list_tables")
            .map(|handle| handle.name().to_string())
            .collect()
    }

    #[tokio::test]
    async fn redb_reservation_fencing_roundtrip() {
        let dir = tempdir().expect("tempdir");
        let repo = new_repo(&dir).await;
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
    async fn redb_legacy_rows_migrate_as_committed_in_one_open() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("idempotent.redb");
        seed_legacy_database(&path, &["legacy-1", "legacy-2"]);

        let repo =
            RedbIdempotentRepository::new("redb", path.clone(), JournalDurability::Immediate)
                .await
                .expect("open migrated repo");

        for key in ["legacy-1", "legacy-2"] {
            assert!(
                repo.contains(key).await.expect("contains migrated key"),
                "legacy row {key} must read as committed after migration"
            );
        }
        assert_eq!(
            repo.claim("legacy-1", &token("token-a"), Duration::from_secs(60))
                .await
                .expect("claim migrated key"),
            ClaimOutcome::Committed
        );
        assert_eq!(
            repo.release("legacy-1", &token("token-a"))
                .await
                .expect("release migrated key"),
            ReleaseOutcome::NotHeld
        );
        assert!(
            repo.contains("legacy-1")
                .await
                .expect("contains after release"),
            "release must never delete a committed record"
        );
        drop(repo);

        let names = table_names(&path);
        assert!(
            !names.iter().any(|name| name == LEGACY_TABLE_NAME),
            "legacy table must be deleted by the migration, tables: {names:?}"
        );
        assert!(
            names.iter().any(|name| name == "idempotent_reservations"),
            "reservations table must exist after migration, tables: {names:?}"
        );
    }

    #[tokio::test]
    async fn redb_migration_is_idempotent_on_reopen() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("idempotent.redb");
        seed_legacy_database(&path, &["legacy-1"]);

        {
            let repo =
                RedbIdempotentRepository::new("redb", path.clone(), JournalDurability::Immediate)
                    .await
                    .expect("first open migrates");
            assert!(repo.contains("legacy-1").await.expect("contains once"));
        }
        let repo = RedbIdempotentRepository::new("redb", path, JournalDurability::Immediate)
            .await
            .expect("second open is a no-op migration");
        assert!(
            repo.contains("legacy-1").await.expect("contains twice"),
            "a second open must preserve migrated records"
        );
        assert_eq!(
            repo.claim("legacy-1", &token("token-a"), Duration::from_secs(60))
                .await
                .expect("claim after reopen"),
            ClaimOutcome::Committed
        );
    }

    #[tokio::test]
    async fn redb_expiry_through_injected_clock() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("idempotent.redb");
        let start = SystemTime::now();
        let clock = Arc::new(Mutex::new(start));
        let reader = Arc::clone(&clock);
        let repo = RedbIdempotentRepository::new_with_clock(
            "redb",
            path,
            JournalDurability::Immediate,
            Arc::new(move || *reader.lock().expect("clock mutex poisoned")),
        )
        .await
        .expect("open repo with injected clock");

        let a = token("token-a");
        let b = token("token-b");
        assert_eq!(
            repo.claim("k", &a, Duration::from_secs(60))
                .await
                .expect("claim a"),
            ClaimOutcome::Claimed
        );
        *clock.lock().expect("clock mutex poisoned") = start + Duration::from_secs(3600);
        assert_eq!(
            repo.commit("k", &a).await.expect("expired commit"),
            CommitOutcome::LostLease
        );
        assert_eq!(
            repo.claim("k", &b, Duration::from_secs(60))
                .await
                .expect("claim b"),
            ClaimOutcome::Claimed
        );
    }
}
