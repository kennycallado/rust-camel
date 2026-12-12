# Tasks: shared-fenced-double

Single-phase change (design.md has no `## Phases` section). Execute tasks in
order; each builds on the previous. Every worker runs
`export CARGO_TARGET_DIR=/home/shared/tmp/shared-fenced-double/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G`
before any cargo command, and never runs cargo in
the main checkout.

### Task 1: Move the M1 conformance suite into `camel-api::test_support` and rewire importers

**Files:**
- `crates/camel-api/Cargo.toml` (modified): extend the existing `[features]` table (`schema = []` lives at lines 51-52) with `test-support = ["tokio/macros"]` (the moved suite's case 14 uses `tokio::join!`, and camel-api's tokio dep at `Cargo.toml:26` lacks the `macros` feature).
- `crates/camel-api/src/lib.rs` (modified): add `#[cfg(any(test, feature = "test-support"))] pub mod test_support;` (place near the other module declarations).
- `crates/camel-api/src/test_support.rs` (new): module root — `pub mod conformance;` AND `pub use conformance::{ExpireClaim, run_idempotent_reservation_conformance};` (both required NOW so the Task-1 import swaps in camel-core/camel-test compile). Only `pub mod fenced_map;` + `pub use fenced_map::FencedMapRepository;` wait for Task 2. Module doc: "Test-only support surface for downstream crates' dev builds. Off by default; enabled only via dev-dependency feature activation (ADR-0055 non-cyclic pattern)."
- `crates/camel-api/src/test_support/conformance.rs` (new): MOVE the suite verbatim from `crates/camel-core/src/idempotent/conformance.rs` lines 1-511: `pub type ExpireClaim`, `const TTL`, `pub async fn run_idempotent_reservation_conformance`, `run_case`, `token`/`tok_a`/`tok_b`/`tok_c`, and the 15 `case_*` functions with their assertion messages byte-identical. Only the `use` block changes (`crate::IdempotentRepository`, `crate::CamelError` etc. instead of `camel_api::…`) and the module doc is updated for the new home: replace the stale "at the bottom of this file" sentence (old lines 4-6) with "memory and redb run it from camel-core's lane tests; Redis from camel-test's live suite; the fenced-map drift guard lives in this module's tests", and change the `[camel_api::IdempotentRepository]` doc link (old line 9) to `[crate::IdempotentRepository]`.
- `crates/camel-core/src/idempotent/conformance.rs` (modified): keep ONLY the bottom `#[cfg(all(test, feature = "test-support"))] mod tests` (memory + redb cases, lines 512-576); delete the moved runner/cases; the tests module drops `use super::*;` and imports explicitly: `use std::sync::{Arc, Mutex}; use std::time::{Duration, Instant, SystemTime};` (SystemTime — the redb case's clock at old line 551) plus `use camel_api::test_support::{ExpireClaim, run_idempotent_reservation_conformance};` and the unchanged `crate::JournalDurability`, `crate::idempotent::memory_repository::MemoryIdempotentRepository`, `crate::idempotent::redb_repository::RedbIdempotentRepository` imports; keep `EXPIRY_JUMP` and both test bodies byte-identical. (Leaving `use super::*;` would fail clippy `unused_imports` once the parent items move.)
- `crates/camel-core/src/idempotent/mod.rs` (modified): replace lines 3-4 (`#[cfg(feature = "test-support")] pub mod conformance;`) with `#[cfg(test)] mod conformance;` (private — camel-core exports no empty public shell).
- `crates/camel-core/Cargo.toml` (modified): in `[dev-dependencies]` add `camel-api = { workspace = true, features = ["test-support"] }` (normal dep already at line 17).
- `crates/camel-test/Cargo.toml` (modified): in `[dev-dependencies]` add `camel-api = { workspace = true, features = ["test-support"] }` (normal dep already at line 16).
- `crates/camel-test/tests/redis_repositories_test.rs` (modified): swap lines 55-56 to `use camel_api::test_support::ExpireClaim;` / `use camel_api::test_support::run_idempotent_reservation_conformance;`; update the two doc comments referencing `camel_core::idempotent::conformance` (lines 16 and 470) to `camel_api::test_support`.

**Steps:**
1. Extend the existing `[features]` table in `crates/camel-api/Cargo.toml` with `test-support = ["tokio/macros"]`; keep `default` absent (off by default). Leave `test-support = []` in `crates/camel-core/Cargo.toml` (line 57) UNTOUCHED — the AGENTS.md lane `cargo test -p camel-core --lib --features test-support` passes that feature flag; deleting it would break the lane with an unknown-feature error.
2. Create `crates/camel-api/src/test_support.rs` and `crates/camel-api/src/test_support/conformance.rs`; move the suite per Files above (verify with `git diff` that case bodies are unchanged apart from imports/docs).
3. Add the gated `pub mod test_support;` declaration to `crates/camel-api/src/lib.rs`.
4. Strip `crates/camel-core/src/idempotent/conformance.rs` to the backend tests module with the explicit new imports (no `use super::*;`); flip `mod.rs` to `#[cfg(test)] mod conformance;`.
5. Add the two `[dev-dependencies]` entries (camel-core, camel-test) and swap the redis test imports + doc comments.
6. `cargo fmt` on touched crates.

**Tests:**
- `memory_conformance_with_injected_clock` (existing, camel-core): setup: none (self-contained) → action: runs the moved suite against `MemoryIdempotentRepository` with the injected clock → assert: completes without panicking (all 15 cases) → command: `cargo test -p camel-core --lib --features test-support memory_conformance_with_injected_clock` → expected: passes before AND after (no behaviour change; only the import path moved).
- `redb_conformance_with_injected_clock` (existing, camel-core): setup: tempdir → action: runs the moved suite against `RedbIdempotentRepository` → assert: completes without panicking → command: `cargo test -p camel-core --lib --features test-support redb_conformance_with_injected_clock` → expected: passes before AND after.
- `idempotent_reservation_conformance_live` (existing, `redis_repositories_test.rs:480`): compiles before AND after (import-path swap only) → command (compile-only locally): `cargo test -p camel-test --features integration-tests --test redis_repositories_test --no-run` → expected: compiles green; live container run stays CI's (docker lane).

**Acceptance:**
- `cargo test -p camel-core --lib --features test-support` exits 0.
- `cargo test -p camel-api` exits 0 (StubRepo site untouched yet).
- `cargo test -p camel-test --features integration-tests --no-run` exits 0.
- `cargo clippy -p camel-api -p camel-core -p camel-test --all-targets -- -D warnings` exits 0 (workspace excludes per AGENTS.md still apply — run the touched-crate subset).
- `cargo fmt --check --all` exits 0.
- `git diff` on the moved suite shows only import-path and doc changes (no assertion edits).

- [x] 1

### Task 2: Add `FencedMapRepository` and the in-crate conformance drift guard

**Files:**
- `crates/camel-api/src/test_support/fenced_map.rs` (new): the double.
- `crates/camel-api/src/test_support.rs` (modified): add `pub mod fenced_map;` and extend the re-exports with `FencedMapRepository`.
- `crates/camel-api/src/test_support/conformance.rs` (modified): append `#[cfg(test)] mod guard_tests` with the drift-guard test.

**Steps:**
1. Write `fenced_map.rs`: `pub struct FencedMapRepository` with `name: String`, `keys: std::sync::Mutex<HashMap<String, Entry>>` (guard via `.unwrap_or_else(std::sync::PoisonError::into_inner)` — `lint-unwrap` bans `unwrap()`), `clock: Arc<dyn Fn() -> Instant + Send + Sync>`; `enum Entry { Committed, Claimed { token: String, expires_at: Instant } }`. Add a MANUAL `impl std::fmt::Debug for FencedMapRepository` (print name + entry count; elide the clock) — `#[derive(Debug)]` cannot compile (the clock closure is not `Debug`) and `IdempotentRepository` requires `Debug + Send + Sync + 'static` (`idempotent.rs:164`); the Task 4/5 wrappers derive `Debug` over this type.
2. Constructors: `pub fn new(name: impl Into<String>) -> Self` = `new_with_clock(name, Arc::new(Instant::now))`; `pub fn new_with_clock(name: impl Into<String>, now: Arc<dyn Fn() -> Instant + Send + Sync>) -> Self`.
3. `pub async fn expire_claim(&self, key: &str)`: lock, if the entry is `Claimed` set `expires_at = (self.clock)()` (already-expired under any clock; no `Instant::now()` arithmetic, no `checked_sub`). Stays `async fn` so MockRepo's unchanged `.await` call sites (idempotent_consumer_tests.rs:2567, :2650) keep compiling.
4. `#[async_trait::async_trait] impl IdempotentRepository for FencedMapRepository`, semantics per design.md §The double: `validate_reservation_ttl(ttl)?` first in `claim`/`take_over`; deadline `now.checked_add(ttl)` with overflow → `Err(CamelError::Config(format!("reservation TTL {ttl:?} overflows the monotonic clock")))` (mirrors `camel-core/src/idempotent/memory_repository.rs:163-171`); expiry predicate `clock() >= expires_at` reads a `Claimed` entry as absent in EVERY operation; `contains` true only for `Committed`; `add` inserts `Committed` only over absent/expired, `Ok(false)` over live claim or committed, changes nothing; `remove` deletes any state, `clear` empties; `claim` wins on absent/expired → `Claimed(token, now+ttl)`, `HeldBy(holder)` on live foreign claim — reconstruct via `ReservationToken::new(holder.clone())?` (NOT `.expect(...)` — `fenced_map.rs` is production-source to `lint-unwrap`'s scanner, which only exempts test-named files; same reason `camel-component-api/src/test_support/{http,log_capture}.rs` carry `// allow-unwrap`), `Committed` on committed; `take_over` → `TakenOver` only for the live holder (renews deadline), else `Absent`/`Committed`/`HeldBy`; `commit`/`release` fenced by exact token match (`Committed`/`Released` vs `LostLease`/`NotHeld`).
5. Append the drift-guard test module to `test_support/conformance.rs`.
6. `cargo fmt` the crate.

**Tests:**
- `conformance_guard_fenced_map_repository` (new, `#[tokio::test]`): setup: `let repo = Arc::new(FencedMapRepository::new_with_clock("guard", reader));` (Arc-wrap BEFORE any closure captures it), `Mutex<Instant>` clock, `let expirer = Arc::clone(&repo);` → action: build `ExpireClaim` as `Arc::new(move |key: &str| { let expirer = Arc::clone(&expirer); let key = key.to_string(); Box::pin(async move { expirer.expire_claim(&key).await }) })`, then `run_idempotent_reservation_conformance(repo, expire_claim).await` (coerces to `Arc<dyn IdempotentRepository>`) → assert: returns normally (the suite panics with the case label on any violated rule) → command: `cargo test -p camel-api conformance_guard_fenced_map_repository` → expected: does not compile before this task (struct missing), passes after.
- `fenced_map_is_object_safe_and_names_itself` (new): setup: none → action: `let repo: Arc<dyn IdempotentRepository> = Arc::new(FencedMapRepository::new("double"));` → assert: `repo.name() == "double"` → command: `cargo test -p camel-api fenced_map_is_object_safe` → expected: passes after, compile error before.

**Acceptance:**
- `cargo test -p camel-api` exits 0 (guard + object-safety + all pre-existing camel-api tests).
- `cargo clippy -p camel-api --features test-support --all-targets -- -D warnings` exits 0 (the feature-gated surface compiles clean, not just the default build).
- `cargo xtask lint-unwrap` exits 0 (`fenced_map.rs` is scanned as production source).
- `cargo fmt --check --all` exits 0.

- [x] 2

### Task 3: Migrate camel-api's `StubRepo` to the shared double

**Files:**
- `crates/camel-api/src/idempotent.rs` (modified): delete `StubRepo` and `StubState` (lines 254-384); rewrite ONLY the four `stub_*` tests — `stub_is_object_safe` (:388), `stub_contains_returns_false` (:394), `stub_add_returns_true` (:401), `stub_fenced_roundtrip` (:444) — onto `crate::test_support::FencedMapRepository`. The three non-stub tests between them (`reservation_token_rejects_empty` :408, `generated_tokens_are_distinct_and_nonempty` :418, `validate_ttl_rejects_zero_submillisecond_and_overflow` :427) stay byte-untouched.

**Steps:**
1. Replace `StubRepo::default()` with `FencedMapRepository::new("stub")` in the four stub tests; delete the struct + enum + their `impl IdempotentRepository` block. No assertion text changes; `stub_is_object_safe` keeps asserting `repo.name() == "stub"`.
2. Drop now-unused imports (`std::collections::HashMap`, `std::sync::Mutex` if nothing else in the module uses them).

**Tests:** (all pre-existing — kept with identical names, setups, actions, and assertions)
- `stub_is_object_safe`: setup: none → action: `Arc<dyn IdempotentRepository>` from `FencedMapRepository::new("stub")` → assert: `repo.name() == "stub"` → command: `cargo test -p camel-api stub_is_object_safe` → expected: passes before AND after.
- `stub_contains_returns_false`: fresh double → `contains("any-key")` → assert `Ok(false)` → same command pattern → passes before AND after.
- `stub_add_returns_true`: fresh double → `add("any-key")` → assert `Ok(true)` → passes before AND after.
- `stub_fenced_roundtrip`: fresh double, tokens a/b, ttl 60s → claim/commit-by-b/commit-by-a/release-by-a sequence → asserts `Claimed`, `!contains`, `LostLease`, `Committed`, `contains`, `NotHeld` → passes before AND after.

**Acceptance:**
- `cargo test -p camel-api` exits 0; no `StubRepo` symbol remains in the idempotent module (`grep -rn StubRepo crates/camel-api/src/idempotent.rs` finds nothing — do NOT grep the whole `src/` tree: `claim_check.rs:64-129` has an unrelated `StubRepo` for `ClaimCheckRepository` that must not be touched).
- `cargo clippy -p camel-api --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 3

### Task 4: Migrate camel-mail's `TestRepo` to a thin wrapper over the double

**Files:**
- `crates/components/camel-mail/Cargo.toml` (modified): in `[dev-dependencies]` add `camel-api = { workspace = true, features = ["test-support"] }` (normal dep already present).
- `crates/components/camel-mail/src/consumer/tests.rs` (modified): `TestRepo` becomes a thin wrapper keeping ONLY `fail_contains`, `fail_add`, `adds`; delete `TestState`; fenced ops + `remove`/`clear` delegate to `inner`.
- `crates/components/camel-mail/src/polling/tests.rs` (modified): drop the `TestState` import (line 11 keeps only `TestRepo`); replace the `repo.seen…insert("A@x", TestState::Committed)` surgery (lines 213-216) with `repo.add("A@x").await.expect("pre-commit A@x");`.

**Steps:**
1. Rewrite `TestRepo` in `consumer/tests.rs`: `#[derive(Debug)] pub(crate) struct TestRepo { pub(crate) inner: camel_api::test_support::FencedMapRepository, pub(crate) fail_contains: bool, pub(crate) fail_add: bool, pub(crate) adds: Mutex<Vec<String>> }` — EVERY field must be `pub(crate)` because `polling/tests.rs:171-174` uses cross-module struct-update syntax `TestRepo { fail_contains: true, ..TestRepo::default() }`, which fails with E0451 if `inner`/`adds` are private. Implement `Default` manually (`inner: FencedMapRepository::new("test-repo")`); keep `#[derive(Debug)]` (drop `Default` from the derive list). `name()` keeps returning `"test-repo"`.
2. Method bodies: `contains` → `if self.fail_contains { Err }` then `self.inner.contains(key)`; `add` → `if self.fail_add { Err }` then push to `adds` then `self.inner.add(key)`; `claim`, `take_over`, `commit`, `release`, `remove`, `clear` → pure delegation to `self.inner` (NO duplicate `validate_reservation_ttl` — the double already validates); keep `added()` unchanged. Poison handling uses `std::sync::PoisonError::into_inner` as today. Drop the now-unused `HashMap` and `validate_reservation_ttl` imports (consumer/tests.rs lines 1, 8) if nothing else in the file uses them.
3. Update `polling/tests.rs` imports and the one surgery site per Files above.
4. `cargo fmt` the crate.

**Tests:** (all pre-existing — names, setups, actions, assertions unchanged)
- `polling_duplicate_marked_seen_then_next_candidate`: setup: two mailbox messages + `TestRepo::default()` → action: pre-commit "A@x" via `repo.add`, receive → assert: exchange carries uid 2 and `MarkSeen(1)` was called → command: `cargo test -p camel-component-mail polling_duplicate_marked_seen_then_next_candidate` → expected: passes before AND after.
- `polling_message_without_id_returned_and_not_added`: assert `repo.added().is_empty()` → passes before AND after.
- `polling_adds_on_hand_over_even_if_disposition_fails`: asserts `repo.added() == ["A@x"]` in both arms → passes before AND after.
- All consumer/tests.rs repo-touching tests (fail_contains / fail_add paths): same command `cargo test -p camel-component-mail` → passes before AND after.

**Acceptance:**
- `cargo test -p camel-component-mail` exits 0.
- `grep -rn "TestState" crates/components/camel-mail/src` finds nothing.
- `cargo clippy -p camel-component-mail --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 4

### Task 5: Migrate camel-processor's `MockRepo` to delegate its state machine to the double

**Files:**
- `crates/camel-processor/Cargo.toml` (modified): in `[dev-dependencies]` add `camel-api = { workspace = true, features = ["test-support"] }` (normal dep already at line 16).
- `crates/camel-processor/src/idempotent_consumer_tests.rs` (modified): `MockRepo` keeps every injection/log field and gains `inner: Arc<FencedMapRepository>` (`camel_api::test_support::FencedMapRepository`); delete `MockState`.

**Steps:**
1. Add `inner: Arc<FencedMapRepository>` to `MockRepo`; keep `#[derive(Debug)]` and implement `Default` manually (`FencedMapRepository::new("mock")`) — the existing `failing_add()`/`failing_contains()`/`failing_remove_once()` struct-update constructors (`..Self::default()`) must keep compiling; keep `name()`'s return string verbatim (line 362).
2. Rewrite each trait method preserving its CURRENT early-return order verbatim: `validate_reservation_ttl(ttl)?` before injection checks in `claim`/`take_over` (as at lines 444-454, 514 today); then keep these injection arms unchanged in behaviour: `fail_contains`, `fail_add`, `fail_remove`, `fail_remove_once` (atomic counter), `force_add_duplicate` (line 34, checked at :386), `claim_lost_response_armed`, `release_failure_armed`, `commit_lost_lease_armed`, `forced_committed`; the pure state-machine bodies (the match over `MockState`, lines ~361-600) become delegation to `self.inner`: `contains`/`add`/`remove`/`clear`/`claim`/`take_over`/`commit`/`release`.
3. `expire_claim` (line 278) becomes `self.inner.expire_claim(key).await`.
4. `gated_write` call sites (lines 391, 460, 522): the closure now captures an `Arc::clone(&self.inner)` and awaits `inner.add/claim/take_over` inside the detached task (the `'static` spawn bound is why `inner` is `Arc`). Because the delegated call returns `Result<_, CamelError>`, the gated closures' return type shifts: drop the outer `Ok(...)` wrappers in the `add`/`take_over` arms and propagate with `?` before the `if lost_response` check in the claim arm; clone tokens via `.clone()` where the closure moves them. Op-log entries, `entered`/`release`/`settled` handshakes, and the detached-write semantics stay byte-identical.
5. `pre_add` and `contains_key` helpers (lines 309-318) delegate directly to `inner`, still bypassing op logs and failure arms.
6. Delete `MockState`; drop unused imports (`std::collections::HashMap` at line 10 if unused; `Instant` stays — other tests use it, e.g. `AbandonedTokenRegistry::new(Instant::now)` at line 767); `cargo fmt`.

**Tests:** (all pre-existing — the whole file must pass with identical assertions)
- Reservation-gate interleaving test (uses `repo.arm_reservation_gate()`, line ~2462): setup: armed gate → action: park, release, observe detached landing → assert: unchanged assertions → command: `cargo test -p camel-processor idempotent` (full file) → expected: passes before AND after.
- Take-over-gate test (uses `repo.arm_take_over_gate()`, line ~3100): same pattern → passes before AND after.
- Forced-expiry tests (call `repo.expire_claim(KEY)` at lines 2567, 2650): expired claim reads absent → passes before AND after.
- Lost-response / forced-committed / fail-arm tests: unchanged arms → passes before AND after.

**Acceptance:**
- `cargo test -p camel-processor` exits 0.
- `grep -rn "MockState" crates/camel-processor/src` finds nothing.
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 5

### Task 6: Workspace-wide verification pass

**Files:** none (verification only; fix any fallout in the files above).

**Steps:**
1. `cargo test --workspace --lib` (with the Task-env exports) — full local unit surface.
2. `cargo test -p camel-api -p camel-processor -p camel-component-mail -p camel-core --lib --features test-support` — the mission's touched-crate set together (feature unification check: camel-api/test-support + camel-core/test-support on at once).
3. `cargo clippy --workspace --all-features --exclude camel-cli --exclude camel-component-kafka --exclude security-keycloak --exclude security-wasm-policy --all-targets -- -D warnings`; `cargo clippy -p camel-component-kafka --all-targets -- -D warnings`; `cargo clippy -p camel-cli -- -D warnings`; `cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec --all-targets -- -D warnings` — all four AGENTS.md clippy commands (full parity; step 6's sweep re-checks them).
4. `cargo fmt --check --all`.
5. `cargo xtask lint-unwrap && cargo xtask lint-component-deps && cargo xtask lint-publish-cycles && cargo xtask lint-single-source` — the lints this design could plausibly touch.
6. `bash scripts/gates-local.sh` under a transient systemd unit (`systemd-run --user --unit=fleet-gates-shared-fenced-double --collect ...`), polled to completion IN THE SAME TURN, with `TMPDIR=/home/shared/tmp` and `SCCACHE_CACHE_SIZE=12G` — the mission's merge-gate precondition (also re-run at park time by the conductor).

**Tests:**
- No new tests; this task verifies the whole set stays green.

**Acceptance:**
- Every command above exits 0.
- Any failure is fixed in the responsible task's files before this checkbox is marked.

- [x] 6
