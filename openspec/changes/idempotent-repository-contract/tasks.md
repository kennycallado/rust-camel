# Tasks: idempotent-repository-contract

Execution environment for every cargo command below: run from the worktree
`/home/shared/rust-camel-worktrees/idempotent-repository-contract` with
`CARGO_TARGET_DIR=/home/shared/tmp/idempotent-repository-contract/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G`.
Worker prompt for every task also requires: write the listed tests first,
verify they fail (or the crate fails to compile against the new trait),
then implement until they pass; run `cargo fmt --check` and
`cargo clippy -p <touched-crate> --all-targets -- -D warnings` on touched
crates before reporting back. No wall-clock sleeps in any test
(`lint-test-sleep`); expiry uses injected clocks or forced deletion.
Spec: `specs/idempotent/spec.md` (requirements cited per task).

## camel-api — trait contract

### Task 1.1: Add fenced reservation operations to the trait

**Files:**
- `crates/camel-api/src/idempotent.rs` (modified)
- `crates/camel-api/src/lib.rs` (modified)

**Steps:**
1. Add `ReservationToken` (newtype over `String`, `#[derive(Debug, Clone, PartialEq, Eq, Hash)]`): `new(token: impl Into<String>) -> Result<Self, CamelError>` returning `Err(CamelError::Config("reservation token must not be empty"))` for empty input; `as_str(&self) -> &str`; `generate() -> Self` building from `uuid::Uuid::new_v4().to_string()`.
2. Add outcome enums, each `#[non_exhaustive]` with payload `ReservationToken` where a holder is named: `ClaimOutcome::{Claimed, Committed, HeldBy(ReservationToken)}`, `TakeOverOutcome::{TakenOver, Committed, HeldBy(ReservationToken), Absent}`, `CommitOutcome::{Committed, LostLease}`, `ReleaseOutcome::{Released, NotHeld}`.
3. Add `pub fn validate_reservation_ttl(ttl: Duration) -> Result<(), CamelError>`: reject `ttl.as_millis() == 0` and `ttl.as_millis() > i64::MAX as u128` with `CamelError::Config` naming the TTL value; document it as the shared implementor validation.
4. Extend trait `IdempotentRepository` with required (no default) async methods: `claim(&self, key: &str, token: &ReservationToken, ttl: Duration) -> Result<ClaimOutcome, CamelError>`, `take_over(&self, key: &str, old_token: &ReservationToken, new_token: &ReservationToken, ttl: Duration) -> Result<TakeOverOutcome, CamelError>`, `commit(&self, key: &str, token: &ReservationToken) -> Result<CommitOutcome, CamelError>`, `release(&self, key: &str, token: &ReservationToken) -> Result<ReleaseOutcome, CamelError>`. Rewrite the trait doc contract: state model `Absent | Claimed(token, expiry) | Committed`, `contains` = Committed only, expired claim = Absent in every operation, `add` over live claim = `Ok(false)`.
5. Re-export `ReservationToken`, `ClaimOutcome`, `TakeOverOutcome`, `CommitOutcome`, `ReleaseOutcome`, `validate_reservation_ttl` from `crates/camel-api/src/lib.rs` beside the existing `IdempotentRepository` re-export.
6. Replace the stateless `StubRepo` test double with a stateful fenced map: `Mutex<std::collections::HashMap<String, StubState>>` where `StubState::{Committed, Claimed(String)}`; `contains` true only for `Committed`; `add` inserts `Committed` only when absent; new ops implement the token rules with expiry ignored after `validate_reservation_ttl` passes (documented test-only).

**Tests:** (in `idempotent.rs` `#[cfg(test)]`)
- `reservation_token_rejects_empty`: `ReservationToken::new("")` → `Err(CamelError::Config(_))` whose message contains "empty".
- `generated_tokens_are_distinct_and_nonempty`: two `generate()` calls → both `as_str()` non-empty and unequal.
- `validate_ttl_rejects_zero_submillisecond_and_overflow`: `Duration::ZERO`, `Duration::from_micros(500)`, `Duration::from_millis(i64::MAX as u64) + Duration::from_millis(1)` → each `Err(CamelError::Config(_))`; `Duration::from_millis(1)` → `Ok(())`.
- `stub_fenced_roundtrip`: stub `claim(k, A, 60s)` → `Claimed`; `contains(k)` → false; `commit(k, B)` → `LostLease`; `commit(k, A)` → `Committed`; `contains(k)` → true; `release(k, A)` → `NotHeld`.
- Existing `stub_is_object_safe`, `stub_contains_returns_false`, `stub_add_returns_true` keep passing.

**Acceptance:**
- `cargo test -p camel-api` exits 0 (all tests above pass).
- `cargo clippy -p camel-api --all-targets -- -D warnings` exits 0.
- No method on `IdempotentRepository` has a default body: extracting the trait block (`sed -n '/pub trait IdempotentRepository/,/^}/p' crates/camel-api/src/idempotent.rs`) contains no `default` keyword and no method body.

- [x] 1.1

## camel-core — memory and redb backends

### Task 1.2: Implement fenced operations in memory and redb, with redb migration

**Files:**
- `crates/camel-core/src/idempotent/memory_repository.rs` (modified)
- `crates/camel-core/src/idempotent/redb_repository.rs` (modified)

**Steps:**
1. Memory: change `Entry` to `{ seq: u64, state: EntryState }` with private `EntryState::{Committed, Claimed { token: String, expiry: Instant }}`. Add field `clock: Arc<dyn Fn() -> Instant + Send + Sync>`; `new`/`new_with_max_entries` use `Arc::new(Instant::now)`; add `pub fn new_with_clock(name: impl Into<String>, max_entries: usize, clock: Arc<dyn Fn() -> Instant + Send + Sync>) -> Self` (existing constructors delegate to it).
2. Memory: an entry is expired iff `Claimed` and `expiry <= clock.now()`; expired is treated as absent by every operation. Implement `contains` (Committed only), `add` (insert Committed only when absent/expired, else `Ok(false)`), `claim`, `take_over`, `commit`, `release` — all mutating ops hold `write_guard` with no `.await` inside, mirroring the current `add`. `claim`/`take_over` call `validate_reservation_ttl` first and compute `expiry = now + ttl` (`checked_add` on `Instant`; overflow → `Err(CamelError::Config)` naming the TTL).
3. Memory eviction (new inserts from `add`/`claim` at cap): choose victim in order oldest expired claim (min `seq`), else oldest `Committed`, else oldest live claim. `len()`/`is_empty()` keep counting stored entries.
4. Redb: replace `KEYS_TABLE` usage with new table `RESERVATIONS_TABLE: TableDefinition<&str, &[u8]>` named `idempotent_reservations`. Value encoding: `Committed` = `[0u8]`; `Claimed` = `[1u8]` + expiry Unix-ms `u64` big-endian + token UTF-8 bytes. Private `decode_value(&[u8]) -> Result<StoredState, CamelError>`; unknown tag or truncated claimed value → `Err(CamelError::Io(..))` naming the decode failure.
5. Redb clock: field `clock: Arc<dyn Fn() -> SystemTime + Send + Sync>`; `new` delegates with `Arc::new(SystemTime::now)`; add `pub fn new_with_clock(name, path, durability, clock)`. `now_millis()` = `clock().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)`. Expiry comparison: claimed is expired iff `expiry_ms <= now_millis()`.
6. Redb migration in the open `spawn_blocking` closure, inside the existing single write transaction: `let old_exists = wtx.list_tables()` contains a handle named `idempotent_keys`. Only when `old_exists` is true, open the legacy table (`TableDefinition<&str, ()>`) and collect its keys — never open it unconditionally, because redb `open_table` creates a missing table and a fresh database must not gain an empty legacy table. Open the new table, insert each collected key missing from it as `[0u8]` (skip keys already present), drop both tables, then if `old_exists` call `wtx.delete_table(KEYS_TABLE)`, then commit. Fresh databases just create the new table.
7. Redb ops: `contains` read-txn Committed-only; `add`/`claim`/`take_over`/`commit`/`release`/`remove`/`clear` each decide inside one write transaction with `set_durability`, `validate_reservation_ttl` first for claim/take_over, expired = absent. `test_range_keys` helper switches to the new table. Update module doc: schema, encoding, one-way migration, no downgrade.
8. Keep all existing redb/memory tests passing (note: `redb_repository_range_semantics_unchanged`, cap/eviction tests, concurrent-add test, e2e dedup test exercise `add`/`contains` which still return Committed semantics).

**Tests:** (in the two files' `#[cfg(test)]` modules)
- Memory `claim_then_held_then_commit_by_owner`: claim A → `Claimed`, `contains` false; claim B → `HeldBy(A)`; commit B → `LostLease`; commit A → `Committed`, `contains` true.
- Memory `late_commit_and_release_after_takeover_both_orderings`: key1: A claim, B take_over(A→B) `TakenOver`, A commit → `LostLease`, A release → `NotHeld`, B commit → `Committed`. key2: A claim, B take_over, B commit → `Committed`, A commit → `LostLease`.
- Memory `expiry_through_injected_clock`: `Arc<Mutex<Instant>>` fake clock via `new_with_clock`; A claim ttl 60s; advance fake clock +3600s; A commit → `LostLease`; B claim → `Claimed`; `add` over live claim → `Ok(false)`.
- Memory `eviction_prefers_committed_over_live_claim`: cap 2; `add("old")` (committed, oldest), claim "live" ttl 3600s; `add("new")` → "old" evicted (`contains` false before it was true), "live" claim survives (second claim by other token → `HeldBy`), "new" present.
- Memory `ttl_validation_rejects_submillisecond`: claim with `Duration::from_micros(500)` → `Err(CamelError::Config(_))`, key still absent.
- Redb `redb_reservation_fencing_roundtrip`: mirrors memory roundtrip against a tempdir redb repo (claim/held/lost-lease/commit/contains).
- Redb `redb_legacy_rows_migrate_as_committed_in_one_open`: create legacy DB directly with `redb::Database::create`, table `TableDefinition::<&str, ()>::new("idempotent_keys")`, insert "legacy-1"/"legacy-2", commit, drop Db; open `RedbIdempotentRepository::new`; assert `contains` true for both, `claim` → `Committed`, `release(any)` → `NotHeld` and `contains` still true; drop repo, reopen raw `redb::Database`, read-txn `list_tables()` contains no `idempotent_keys` and contains `idempotent_reservations`.
- Redb `redb_migration_is_idempotent_on_reopen`: open migrated repo again, keys still contained, claim still `Committed`.
- Redb `redb_expiry_through_injected_clock`: fake `Arc<Mutex<SystemTime>>` clock via `new_with_clock`; A claim ttl 60s; advance +3600s; A commit → `LostLease`; B claim → `Claimed`.

**Acceptance:**
- `cargo test -p camel-core --lib` exits 0.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- `rg -n "idempotent_keys" crates/camel-core/src/idempotent/redb_repository.rs` shows the legacy table only in the migration path and tests.

- [x] 1.2

## camel-redis-repo — script-fenced Redis backend

### Task 1.3: Implement fenced operations with Lua CAS scripts; capability check at connect

**Files:**
- `crates/services/camel-redis-repo/src/idempotent_repo.rs` (modified)

**Steps:**
1. Add `const CLAIMED_PREFIX: &str = "claimed:";` and script constants with exactly these bodies (single `EVAL`, `numkeys=1`; Lua `ARGV` is 1-indexed, so the first user argument is `ARGV[1]`): `CLAIM_SCRIPT`: `local v = redis.call('GET', KEYS[1]) if v == false then redis.call('SET', KEYS[1], ARGV[1], 'PX', ARGV[2]) return 'claimed' end if v == '1' then return 'committed' end return 'held:' .. v`; `TAKE_OVER_SCRIPT`: `local v = redis.call('GET', KEYS[1]) if v == false then return 'absent' end if v == '1' then return 'committed' end if v == ARGV[1] then redis.call('SET', KEYS[1], ARGV[2], 'PX', ARGV[3]) return 'taken' end return 'held:' .. v`; `COMMIT_SCRIPT`: `if redis.call('GET', KEYS[1]) == ARGV[1] then redis.call('SET', KEYS[1], '1') return 1 end return 0`; `RELEASE_SCRIPT`: `if redis.call('GET', KEYS[1]) == ARGV[1] then return redis.call('DEL', KEYS[1]) end return 0`.
2. Add private helper `eval_once(&self, op: &'static str, script: &str, key: &str, args: &[String]) -> Result<redis::Value, CamelError>` issuing one `EVAL` via `self.executor.execute`; on transient error (`is_transient_redis_error`) it bumps `transient_refreshes`, calls `self.metrics.observe(op, true)`, best-effort `refresh()`, and returns the `Err` — never re-issues. Add helper `value_to_string(redis::Value) -> Result<String, CamelError>` accepting `BulkString`/`SimpleString` (and `Okay` → "OK") and erroring `Io` otherwise.
3. `claim`: validate TTL (`validate_reservation_ttl`, then `ttl.as_millis()` as the `PX` arg); EVAL claim script with `ARGV = [claimed:{token}, {millis}]`; parse reply: `"claimed"` → `ClaimOutcome::Claimed`, `"committed"` → `Committed`, `"held:claimed:{tok}"` → `HeldBy(ReservationToken::new(tok))`; `held:` payload not starting with `CLAIMED_PREFIX`, or any other reply → `Err(Io)` naming the unexpected reply.
4. `take_over`: EVAL with `ARGV = [claimed:{old}, claimed:{new}, {millis}]`; parse `"taken"` → `TakenOver`, `"absent"` → `Absent`, `"committed"` → `Committed`, `"held:claimed:{tok}"` → `HeldBy(tok)`, else `Err(Io)`.
5. `commit`: EVAL with `ARGV = [claimed:{token}]`, `Int(1)` → `CommitOutcome::Committed`, `Int(0)` → `LostLease`, else `Err(Io)`. `release`: EVAL with `ARGV = [claimed:{token}]`, `Int(1)` → `ReleaseOutcome::Released`, `Int(0)` → `NotHeld`, else `Err(Io)`.
6. `contains`: replace `EXISTS` with `GET` via `execute_retry_safe`: `BulkString(b"1")` → true; `Nil` → false; bulk string starting with `CLAIMED_PREFIX` → false; any other value → `Err(Io)` naming the unexpected value. `add` (`SET 1 NX`) and `remove` (`UNLINK`) unchanged.
7. Add `pub(crate) async fn verify_script_capability(&self) -> Result<(), CamelError>`: one `EVAL` of `return 1` with `numkeys=0` through `execute_retry_safe` (metrics op `"script_check"`); on success `Ok(())`; on `Err(e)` return `Err(CamelError::Io(format!("redis script capability check failed at connect (EVAL denied by server or ACL?): {e}")))`. Call it in `connect()` after `with_executor(...)` and propagate failure (no fallback). Update `with_executor` doc: capability check runs in `connect`, the sync test seam skips it.
8. Update module doc: committed encoding unchanged, claimed encoding + `PX`, scripts single-attempt, contains=GET==`1`.

**Tests:** (in `idempotent_repo.rs` `#[cfg(test)]`, using `FakeRepoExecutor` + `test_support::cmd_args`)
- `claim_script_ok_reports_claimed_and_sends_px`: push `Ok(BulkString(b"claimed"))`; `claim("k", tokA, 60s)` → `ClaimOutcome::Claimed`; assert the exact recorded EVAL frame via `cmd_args`: `[b"EVAL", CLAIM_SCRIPT bytes (contains `ARGV[1]` and `ARGV[2]`), b"1", b"camel:idem:default:k", b"claimed:{tokA}", b"60000"]` — the wire layout is locked, not substring-matched.
- `claim_held_reply_parses_holder_token`: push `Ok(BulkString(format!("held:claimed:{tokA}").as_bytes()))`; claim by B → `HeldBy` with token A.
- `commit_script_int_replies_map_to_outcomes`: push `Int(1)` → `Committed`; push `Int(0)` → `LostLease`.
- `release_script_int_replies_map_to_outcomes`: push `Int(1)` → `Released`; push `Int(0)` → `NotHeld`.
- `fenced_op_transient_failure_is_never_reissued`: push `Err(Io("connection reset by peer"))`; `commit` → `Err`; `fake.execute_count() == 1`; `fake.refresh_count() == 1`.
- `contains_uses_get_and_claimed_value_is_false`: push `Ok(BulkString(b"claimed:abc"))` → `contains` false; push `Ok(BulkString(b"1"))` → true; first recorded command starts with `GET`.
- `contains_unexpected_value_is_err`: push `Ok(BulkString(b"bogus"))` → `Err(CamelError::Io(_))`.
- `script_capability_check_failure_is_loud`: push `Err(Io("NOPERM no permissions"))` twice (retry-safe path executes twice: initial + one retry) → `verify_script_capability()` returns `Err(Io)` containing "script capability".
- Existing tests (`add_is_atomic_insert_if_absent`, transient-add C1 tests, clear scoping) keep passing; update `contains_remove_roundtrip` and `contains_retries_once_retry_safe` scripted replies from `EXISTS` Int replies to `GET` BulkString/`Nil` replies (`Int(1)` → `BulkString(b"1")`, `Int(0)` → `Nil` for the absent case), and their doc comments from EXISTS to GET.

**Acceptance:**
- `cargo test -p camel-redis-repo` exits 0.
- `cargo clippy -p camel-redis-repo --all-targets -- -D warnings` exits 0.
- `rg -n "EXISTS" crates/services/camel-redis-repo/src/idempotent_repo.rs` has no hits in `contains`.
- `verify_script_capability` is called from `connect()` (pinned by source inspection in review: the call site sits in the `connect` body before the repository is returned, so dropping it is visible in diff review).

- [x] 1.3

## Test doubles — processor and mail (test code only)

### Task 1.4: Conform MockRepo and TestRepo to the fenced contract

**Files:**
- `crates/camel-processor/src/idempotent_consumer_tests.rs` (modified, test code only)
- `crates/components/camel-mail/src/consumer/tests.rs` (modified, test code only)
- `crates/components/camel-mail/src/polling/tests.rs` (modified, test code only — struct literals if the `seen` field type changes)

**Steps:**
1. `MockRepo`: replace `keys: Mutex<HashSet<String>>` with `Mutex<HashMap<String, MockState>>`, private `MockState::{Committed, Claimed(String)}`. `contains` = Committed only; `add` inserts Committed only when absent (keep `force_add_duplicate`/`fail_add` semantics on the legacy ops); `remove` deletes any state; `clear` clears map. `pre_add` inserts `Committed`; `contains_key` helper keeps its meaning (committed). New ops: validate TTL, then token rules with no expiry (claimed never expires in the mock; document). Keep all existing knobs (`fail_contains`, gates, op recording) working for the legacy ops exactly as before.
2. `TestRepo` (mail): same state change — `seen: Mutex<HashMap<String, TestState>>` with private `TestState::{Committed, Claimed(String)}`, `pub(crate)` visibility kept; `contains` Committed-only (keep `fail_contains`); `add` Committed-only-when-absent (keep `fail_add` and the `adds` log); new ops token-fenced, no expiry, TTL validated. Update the struct literals in `polling/tests.rs` (and any in `consumer/tests.rs`) to the new field type.
3. Do not touch any production file in `camel-processor` or `camel-mail` (`idempotent_consumer.rs`, `consumer.rs`, `poll.rs`).

**Tests:** (existing suites are the executable spec; add one fenced test per double)
- Processor `mock_repo_fenced_ops_roundtrip` (in `idempotent_consumer_tests.rs`): claim A → `Claimed`; commit B → `LostLease`; take_over A→B → `TakenOver`; release A → `NotHeld`; commit B → `Committed`; `contains_key` true. Command: `cargo test -p camel-processor --lib mock_repo_fenced` → pass.
- Mail `test_repo_fenced_ops_roundtrip` (in `consumer/tests.rs`): same sequence against `TestRepo`. Command: `cargo test -p camel-component-mail --lib test_repo_fenced` → pass.
- All pre-existing processor/mail tests pass unchanged (later delivery/eager/rollback suites exercise the legacy ops through the segment).

**Acceptance:**
- `cargo test -p camel-processor --lib` exits 0.
- `cargo test -p camel-component-mail` exits 0.
- `git diff --stat` for this task shows only the three listed test files.

- [x] 1.4

## Shared conformance suite

### Task 1.5: Add the conformance suite in camel-core test-support and run it locally

**Files:**
- `crates/camel-core/src/idempotent/conformance.rs` (new)
- `crates/camel-core/src/idempotent/mod.rs` (modified)
- `AGENTS.md` (modified — one COMPONENT LANES row)

**Steps:**
1. In `conformance.rs`: `#[cfg(feature = "test-support")] pub async fn run_idempotent_reservation_conformance(repo: Arc<dyn IdempotentRepository>, expire_claim: Arc<dyn Fn(&str) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>)`. Helper closures inside mint tokens `tok_a`/`tok_b` via `ReservationToken::new("token-a")` etc. and use `Duration::from_secs(60)` as the standard TTL. Assert with `expect(...)` messages naming each case. Cases, each on a fresh key: (1) claim absent → `Claimed`, `contains` false; second claim B → `HeldBy(A)`. (2) commit wrong token → `LostLease`, then owner commit → `Committed`, `contains` true. (3) release wrong token → `NotHeld`, owner commit still `Committed`. (4) release owner → `Released`, fresh claim → `Claimed`. (5) `add` key, claim → `Committed`, release any → `NotHeld`, `contains` true. (6) takeover: A claim, B take_over(A→B) → `TakenOver`; A commit → `LostLease`; A release → `NotHeld`; B commit → `Committed`. (7) ordering variant: A claim, B take_over, B commit → `Committed`, A commit → `LostLease`, A claim retry → `Committed`. (8) late claim: A claim, B take_over, A claim (same token) → `HeldBy(B)`. (9) take_over wrong old → `HeldBy(A)`; take_over absent key → `Absent`; take_over committed → `Committed`. (10) `add` over live claim → `Ok(false)`, owner commit → `Committed`. (11) expiry: A claim ttl 60s, `expire_claim(key).await`, A commit → `LostLease`, B claim → `Claimed`. (12) add over expired: C claim ttl 60s, expire, `add` → `Ok(true)`, `contains` true. (13) `remove` deletes a claim (`contains` false after). (14) concurrent: `tokio::join!` two claims with different tokens on one key → exactly one `Claimed`, the other `HeldBy(winner_token)`. (15) TTL validation: claim with `Duration::ZERO` and `Duration::from_micros(500)` → `Err(CamelError::Config(_))`.
2. Register in `mod.rs`: `#[cfg(feature = "test-support")] pub mod conformance;` — no new cargo feature.
3. Add `#[cfg(test)]` lane tests inside `conformance.rs`: `memory_conformance_with_injected_clock` builds `MemoryIdempotentRepository::new_with_clock("conf", 1_000, clock)` over `Arc<Mutex<Instant>>` starting at `Instant::now()`, expire closure advances the mutex instant by 3600s; `redb_conformance_with_injected_clock` builds `RedbIdempotentRepository::new_with_clock("conf", tempdir/idempotent.redb, JournalDurability::Immediate, clock)` over `Arc<Mutex<SystemTime>>` starting at `SystemTime::now()`, expire advances +3600s. Both call the suite with `Arc::new(repo)`. These tests compile only under `--features test-support` (the module cfg), so every test command for this task MUST carry that feature — a plain `--lib` run compiles zero conformance tests and would pass vacuously.
4. Add one COMPONENT LANES row to `AGENTS.md` beside the existing camel-core rows: `camel-core | local | cargo test -p camel-core --lib --features test-support`, so the gates sweep executes the suite's lane tests.

**Tests:**
- `memory_conformance_with_injected_clock`: setup as step 3 → suite completes without panic. Command: `cargo test -p camel-core --lib --features test-support conformance` → pass (both lane tests run; `--features test-support` is mandatory or zero tests compile).
- `redb_conformance_with_injected_clock`: same → pass.
- Pre-implementation expectation: suite fails on case 1 `contains` (false claim read) against a pre-change backend; after Tasks 1.2–1.3 it passes.

**Acceptance:**
- `cargo test -p camel-core --lib --features test-support` exits 0 and its output shows both conformance lane tests ran (guard against the vacuous-green trap: `cargo test -p camel-core --lib --features test-support conformance 2>&1 | grep -c "test result: ok"` with 2+ tests listed).
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0 (also with `--features test-support`).
- `rg -n "sleep" crates/camel-core/src/idempotent/conformance.rs` has no hits.

- [x] 1.5

## Redis docker lane and final verification

### Task 1.6: Run the conformance suite against live Redis; record lane outcome

**Files:**
- `crates/camel-test/tests/redis_repositories_test.rs` (modified)

**Steps:**
1. Add `#[tokio::test(flavor = "multi_thread")] async fn idempotent_reservation_conformance_live()` following the file's existing pattern: `let (_container, url) = own_redis().await;`, connect directly with `RedisIdempotentRepository::connect("default", &redis_endpoint(&url), "camel:idem", test_facade)` (use the file's existing lever-off `ComponentMetrics` construction), wrap in `Arc<dyn IdempotentRepository>`, run `camel_core::idempotent::conformance::run_idempotent_reservation_conformance(repo, expire)` where `expire` calls `repo.remove(key).await` (forced deletion stands in for server expiry). Add the needed imports (`camel_api::IdempotentRepository`, `std::sync::Arc` already present, `camel_redis_repo::RedisIdempotentRepository`).
2. Verify the raw `Committed` encoding in the same test: after a suite-driven `add`, read the namespaced key `camel:idem:default:<key>` (raw connection via existing `raw_connection` helper) and assert the value is exactly `"1"`; after a claim, assert the value starts with `claimed:`.
3. Run the local gates for the touched crates; if Docker is unavailable in this environment, record that and leave the test declared for CI (the AGENTS.md docker lane row for `camel-redis-repo` already triggers this suite). Do not weaken or ignore the test to make it pass locally.

**Tests:**
- `idempotent_reservation_conformance_live`: own Redis container → suite passes end-to-end (both orderings, forced-deletion expiry, concurrent claim) and raw-value assertions hold. Command: `cargo test -p camel-test --features integration-tests --test redis_repositories_test idempotent_reservation_conformance_live` → pass under Docker; compile-only verification (`--no-run`) passes regardless.

**Acceptance:**
- `cargo test -p camel-test --features integration-tests --no-run` exits 0 (doubles + lane compile).
- Docker outcome recorded in the task report: ran-and-passed, or "not run — CI-owned docker lane" with the command that CI will execute.
- `cargo test -p camel-api && cargo test -p camel-core --lib && cargo test -p camel-redis-repo && cargo test -p camel-processor --lib && cargo test -p camel-component-mail` all exit 0.

- [x] 1.6
