# Tasks: clock-call-sites

<!--
Single-phase change: design.md has no `## Phases` section; tasks run in order 1.1 → 1.7.
Global invariants for EVERY task (each worker restates them in its report):
- No behaviour change: `camel_api::clock` re-exports the exact same std/tokio items on
  native; swaps are type- and semantics-identical.
- Do NOT edit `crates/camel-api/src/clock.rs`, anything under `crates/camel-core/` or
  `crates/components/camel-component-api/`, or any file under `openspec/specs/` (the
  landed "Target-neutral clock seam" requirement's bytes are frozen).
- Do NOT rewire test code: a test's own clock reads, injected clocks, and sleeps are not
  production time use. Existing tests must keep compiling and passing unchanged (their own
  `use` lines stay).
- Call style in production code: add `use camel_api::clock;` at the file top, then
  `clock::now()`, `clock::wall_now()`, `clock::sleep(...)`, `clock::timeout(...)`. Where a
  file's tests also use file-level `Instant`, keep it in the `use std::time::{...}` list —
  the compiler + `cargo clippy -- -D warnings` decide per file (unused imports fail the
  gate).
- Affected-crate lanes before reporting done: run the full `cargo test -p <crate>` of every
  crate you touched, plus `cargo fmt --check --all` and
  `cargo clippy -p <crate> --all-targets -- -D warnings`.
-->

## camel-processor (rewire)

### Task 1.1: Rewire throttler + delayer onto camel_api::clock

**Files:**
- `crates/camel-processor/src/throttler.rs` (modified)
- `crates/camel-processor/src/delayer.rs` (modified)

**Steps:**
1. `throttler.rs`: add `use camel_api::clock;`. Change the `last_refill` field type
   (line 12) from `Instant` to `clock::Instant` (audit annotation anchor throttler.rs:12).
2. `throttler.rs:22` and `throttler.rs:27` (audit anchors): replace `Instant::now()` with
   `clock::now()` in `RateLimiter::new` and `try_acquire`.
3. `throttler.rs:142` (audit anchor): replace `tokio::time::sleep(wait_time).await;` with
   `clock::sleep(wait_time).await;`.
4. `delayer.rs`: add `use camel_api::clock;`. Replace
   `tokio::time::sleep(Duration::from_millis(delay_ms)).await;` at delayer.rs:51 (audit
   anchor) with `clock::sleep(Duration::from_millis(delay_ms)).await;`.
5. Import handling (explicit, compiler-confirmed): after the rewire the file-level
   `use std::time::{Duration, Instant};` in `throttler.rs` becomes `use std::time::Duration;`
   plus `#[cfg(test)] use std::time::Instant;` — its test module still calls bare
   `Instant::now()` (throttler.rs:213 in the wall-clock timing test), so the import stays
   test-only. The comment at delayer.rs:28 mentioning `Instant::now()` overflow is prose,
   not a call site — leave it untouched.
6. Do not change any test in either file; existing tests must compile and pass unchanged.

**Tests:** (existing suites must stay green)
- `test_delayer_fixed_delay`, `test_delayer_dynamic_from_header`, `test_delayer_zero_delay`,
  `test_delayer_zero_from_header`, `throttle_segment_zero_period_returns_err`,
  `throttle_segment_allows_under_limit` and the rest of both files' existing test modules:
  unchanged code, all passing.

**Acceptance:**
- `cargo test -p camel-processor` exits 0.
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `grep -n "tokio::time::sleep\|Instant::now" crates/camel-processor/src/throttler.rs
  crates/camel-processor/src/delayer.rs` returns only test-region or comment lines.

- [x] 1.1

### Task 1.2: Rewire circuit_breaker + aggregator onto camel_api::clock

**Files:**
- `crates/camel-processor/src/circuit_breaker.rs` (modified)
- `crates/camel-processor/src/aggregator.rs` (modified)

**Steps:**
1. `circuit_breaker.rs`: add `use camel_api::clock;`. Change the `opened_at` field type
   (line 32, audit annotation anchor) to `Mutex<Option<clock::Instant>>` and the
   `with_transition` signature (line 59) to `&mut Option<clock::Instant>`.
2. Replace the four `*opened_at = Some(Instant::now());` at circuit_breaker.rs:353, 380,
   612, 638 (audit anchors) with `*opened_at = Some(clock::now());`.
3. Replace the implicit monotonic read at circuit_breaker.rs:72 (audit anchor):
   `.map(|at| at.elapsed() >= open_duration)` →
   `.map(|at| clock::now().duration_since(at) >= open_duration)` (std's `elapsed` is
   exactly `now().duration_since(self)` — semantics identical).
4. `aggregator.rs`: add `use camel_api::clock;`. Change the `last_updated` field type
   (line 211, audit annotation anchor) to `clock::Instant`; replace `Instant::now()` at
   aggregator.rs:219, 226, 236 (audit anchors) with `clock::now()`.
5. `aggregator.rs:563` (audit anchor): `tokio::time::timeout(Duration::from_secs(5), async
   {…})` → `clock::timeout(...)`. `aggregator.rs:695` and `aggregator.rs:1192` (audit
   anchors): `tokio::time::sleep(...)` inside `tokio::select!` arms → `clock::sleep(...)`.
6. Do not touch the existing `#[tokio::test(start_paused = true)]` tests in aggregator.rs;
   they must keep compiling unchanged (if a test mod relies on the file-level `Instant`
   import, keep `Instant` in the file-level `use std::time::{...}` list).

**Tests:** (existing suites must stay green)
- All existing circuit-breaker state-machine tests and aggregator tests, including
  `test_timeout_completes_bucket` (start_paused precedent): unchanged code, all passing.

**Acceptance:**
- `cargo test -p camel-processor` exits 0.
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 1.2

### Task 1.3: Rewire resequencer, wire_tap, multicast_segment, dynamic_router onto camel_api::clock

**Files:**
- `crates/camel-processor/src/resequencer/mod.rs` (modified)
- `crates/camel-processor/src/resequencer/batch.rs` (modified)
- `crates/camel-processor/src/resequencer/stream.rs` (modified)
- `crates/camel-processor/src/wire_tap.rs` (modified)
- `crates/camel-processor/src/multicast_segment.rs` (modified)
- `crates/camel-processor/src/dynamic_router.rs` (modified)

**Steps:**
1. `resequencer/mod.rs`: add `use camel_api::clock;`. Change the `last_inout_warn` field
   type (line 122, audit annotation anchor) to `Arc<TokioMutex<Option<clock::Instant>>>`;
   replace `Instant::now()` at resequencer/mod.rs:350 (audit anchor) with `clock::now()`;
   replace the two `tokio::time::timeout(Duration::from_secs(5), handle)` calls at
   resequencer/mod.rs:451 and :499 (audit anchors) with `clock::timeout(...)`.
2. `resequencer/batch.rs:302` (audit anchor): `tokio::time::sleep(timeout)` in the
   `tokio::select!` arm → `clock::sleep(timeout)`.
3. `resequencer/stream.rs:206` (audit anchor): `tokio::time::sleep(gap_timeout)` in the
   `tokio::select!` arm → `clock::sleep(gap_timeout)`.
4. `wire_tap.rs:239` (audit anchor): `tokio::time::timeout(grace, tracker.wait())` →
   `clock::timeout(grace, tracker.wait())`.
5. `multicast_segment.rs:219` (audit anchor): `tokio::time::timeout(dur, outcome)` →
   `clock::timeout(dur, outcome)`.
6. `dynamic_router.rs`: add `use camel_api::clock;`; replace `let start = Instant::now();`
   at dynamic_router.rs:48 (audit anchor) with `let start = clock::now();` and the
   implicit read `start.elapsed() > timeout` at dynamic_router.rs:63 (audit anchor) with
   `clock::now().duration_since(start) > timeout`.
7. Import handling (explicit): add `use camel_api::clock;` to `batch.rs`, `stream.rs`,
   `wire_tap.rs`, and `multicast_segment.rs` (they currently call tokio qualified with no
   clock import). In `resequencer/mod.rs`, keep the file-level `use std::time::Duration;`
   and add `#[cfg(test)] use std::time::Instant;` — its test module still calls bare
   `Instant::now()` (:801/:804) while production no longer does. In `dynamic_router.rs`
   remove the file-level `use std::time::Instant;` entirely (its test module uses no bare
   `Instant`) and add `use camel_api::clock;`. Test modules keep their own imports
   (`resequencer/mod.rs` test mod has `use tokio::time::timeout;` at :575 — leave it).

**Tests:** (existing suites must stay green)
- All existing resequencer (batch + stream + shutdown), wire-tap, multicast and
  dynamic-router tests: unchanged code, all passing.

**Acceptance:**
- `cargo test -p camel-processor` exits 0.
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 1.3

### Task 1.4: Rewire idempotent_consumer (clock binding) + error_handler (backoff sleeps) onto camel_api::clock

**Files:**
- `crates/camel-processor/src/idempotent_consumer.rs` (modified)
- `crates/camel-processor/src/error_handler.rs` (modified)

**Steps:**
1. `idempotent_consumer.rs`: add `use camel_api::clock;`. Migrate all three registry type
   annotations (audit anchors): `entries: HashMap<ReservationToken, Instant>` at
   idempotent_consumer.rs:208 → `HashMap<ReservationToken, clock::Instant>`; the
   `now: Box<dyn Fn() -> Instant + Send + Sync>` field at idempotent_consumer.rs:211 →
   `Box<dyn Fn() -> clock::Instant + Send + Sync>`; the `new` constructor parameter at
   idempotent_consumer.rs:216 → `impl Fn() -> clock::Instant + Send + Sync + 'static`.
   Migrating only the clock field would leave the deadline map on the platform type,
   which would not match the JS clock — all three move together.
2. Update the field doc comment at idempotent_consumer.rs:209 (audit anchor) from
   "production passes [`Instant::now`]" to "production passes [`clock::now`]" so the
   intra-doc link stays resolvable (lint-doc-links).
3. Replace the production binding at idempotent_consumer.rs:428 (audit anchor):
   `AbandonedTokenRegistry::new(Instant::now)` → `AbandonedTokenRegistry::new(clock::now)`.
   `clock::now` has the same `fn() -> Instant` type on native, so the injected-clock tests
   in `idempotent_consumer_tests.rs` keep passing `Instant::now` unchanged.
4. `error_handler.rs`: add `use camel_api::clock;`; replace the two
   `tokio::time::sleep(delay).await;` backoff sleeps at error_handler.rs:446 and :890
   (audit anchors) with `clock::sleep(delay).await;`. Test modules keep their own imports
   (error_handler.rs:1094, :1367).
5. Adjust file-level `use std::time::{...}` imports only as the compiler requires;
   `idempotent_consumer_tests.rs` (external test module) must compile unchanged.

**Tests:** (existing suites must stay green)
- All existing idempotent-consumer tests (in `idempotent_consumer_tests.rs`, including the
  two that pass `Instant::now` as the injected clock) and error-handler retry/redelivery
  tests: unchanged code, all passing.

**Acceptance:**
- `cargo test -p camel-processor` exits 0.
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 1.4

### Task 1.5: cache_eip.rs:896 seam-exemption comment + camel-language-simple date rewire

**Files:**
- `crates/camel-processor/src/cache_eip.rs` (modified — comment only)
- `crates/languages/camel-language-simple/src/date.rs` (modified)

**Steps:**
1. `cache_eip.rs:896` (audit anchor, the ONE exempt site): do NOT rewire the comparison
   `.map(|t| t <= SystemTime::now())` — `CacheEntry::expires_at` (camel-api/src/cache.rs:27)
   is stored as platform `std::time::SystemTime` and `clock::wall_now()` is `web_time`
   on the JavaScript target, so the seam comparison would not type-check there. Add the
   exact comment line `// clock-seam exemption: CacheEntry::expires_at is std SystemTime`
   immediately above the `.map(|t| t <= SystemTime::now())` expression (below the existing
   "Staleness read before body reconstruction" comment). No other change to the file.
2. `date.rs:222` (audit anchor): replace
   `match std::time::SystemTime::now().duration_since(UNIX_EPOCH)` with
   `match camel_api::wall_now().duration_since(camel_api::clock::UNIX_EPOCH)` and DELETE
   the file-level `use std::time::UNIX_EPOCH;` (date.rs:7) WITHOUT adding a replacement
   import — the expression is fully qualified, so any `UNIX_EPOCH` import would be unused
   and fail `cargo clippy -- -D warnings`. Keep the doc comment ("Saturates at
   `i64::MAX`…") unchanged. Do NOT touch the `#[tokio::test]
   eval_date_now_millis_plausible` in `camel-language-simple/src/lib.rs` (lines
   ~1395-1416) — test code stays on `std::time::SystemTime`.

**Tests:** (existing suites must stay green)
- Existing `${date:...}` expression tests (including `eval_date_now_millis_plausible`) and
  cache EIP tests: unchanged code, all passing.

**Acceptance:**
- `cargo test -p camel-processor` and `cargo test -p camel-language-simple` exit 0.
- `cargo clippy -p camel-processor --all-targets -- -D warnings` and
  `cargo clippy -p camel-language-simple --all-targets -- -D warnings` exit 0.
- `cargo fmt --check --all` exits 0.
- `grep -n "clock-seam exemption" crates/camel-processor/src/cache_eip.rs` returns exactly
  one line; `git diff --stat` for this task touches only the two listed files.

- [x] 1.5

## camel-processor (determinism proofs)

### Task 1.6: Paused-time determinism tests for delayer + throttler

**Files:**
- `crates/camel-processor/src/delayer.rs` (modified — test module only)
- `crates/camel-processor/src/throttler.rs` (modified — test module only)

**Steps:**
1. In `delayer.rs` `mod tests`, add (ruling Q3 constraints: virtual elapsed measured ONLY
   with `tokio::time::Instant`; outer `tokio::time::timeout` bound; `futures::poll!` for
   the Pending assertion; no real sleeps; no `clock::now()`/`std::time::Instant`
   measurement):
   ```rust
   /// Determinism proof (rc-ydjug): the delay gates on the seam's timer. On native
   /// `clock::now()` is std `Instant`, which tokio pause does NOT freeze — so virtual
   /// elapsed is measured with `tokio::time::Instant`, never with `clock::now()`.
   #[tokio::test(start_paused = true)]
   async fn delayer_gates_on_the_seam_timer_without_wall_sleep() {
       use std::task::Poll;
       // Q3: the outer timeout bounds the WHOLE proof body, not just the gated await.
       tokio::time::timeout(Duration::from_secs(30), async {
           let mut svc = DelayerService::new(DelayConfig::new(500));
           let ex = Exchange::new(Message::new("test"));
           let mut fut = svc.ready().await.expect("ready").call(ex);
           assert!(
               matches!(futures::poll!(fut.as_mut()), Poll::Pending),
               "first poll must be Pending: the 500 ms timer is armed, not spun"
           );
           let virtual_start = tokio::time::Instant::now();
           let result = fut.await;
           assert!(result.is_ok(), "delayed call must succeed");
           assert!(
               virtual_start.elapsed() >= Duration::from_millis(500),
               "virtual clock must reach the configured delay, got {:?}",
               virtual_start.elapsed()
           );
       })
       .await
       .expect("paused auto-advance must complete the proof within 30 virtual seconds");
   }
   ```
   (`svc.call` returns an owned boxed future — adjust `as_mut` only if the worker finds a
   different future type; the Pending/whole-body-timeout/elapsed assertions are the
   contract.)
2. In `throttler.rs` `mod tests`, add (same Q3 constraints + the fixture-injection
   procedure from design.md §Determinism proof):
   ```rust
   /// Determinism proof (rc-ydjug): gating, not virtual refill — on native
   /// `clock::now()` is std `Instant` and tokio pause does not freeze it, so refill is
   /// injected by fixture mutation; `max_tokens = 0.0` guards the window before the
   /// first Pending poll against real-clock refill during a scheduler stall.
   #[tokio::test(start_paused = true)]
   async fn throttle_gated_call_is_timer_gated() {
       use std::task::Poll;
       // Q3: the outer timeout bounds the WHOLE proof body, not just the gated await.
       tokio::time::timeout(Duration::from_secs(30), async {
           let config = ThrottlerConfig::new(1, Duration::from_secs(1));
           let mut seg = segment(config);
           let limiter = seg.limiter.clone(); // clone BEFORE creating the future
           let ex = Exchange::new(Message::new("test"));
           assert!(matches!(seg.run(ex).await, PipelineOutcome::Completed(_)));
           limiter.lock().expect("limiter lock").max_tokens = 0.0;
           let ex = Exchange::new(Message::new("test"));
           let mut fut = std::pin::pin!(seg.run(ex));
           assert!(
               matches!(futures::poll!(fut.as_mut()), Poll::Pending),
               "second call must be Pending with an empty token budget"
           );
           let wait = {
               let mut l = limiter.lock().expect("limiter lock");
               let wait = l.time_until_next_token();
               assert!(wait > Duration::ZERO, "armed wait must be positive, got {wait:?}");
               l.max_tokens = 1.0;
               l.last_refill -= Duration::from_secs(1); // deterministic full-period refill
               wait
           };
           let virtual_start = tokio::time::Instant::now();
           let outcome = fut.await;
           assert!(matches!(outcome, PipelineOutcome::Completed(_)));
           assert!(
               virtual_start.elapsed() >= wait,
               "virtual elapsed must cover the recorded armed wait, got {:?} < {wait:?}",
               virtual_start.elapsed()
           );
       })
       .await
       .expect("paused auto-advance must complete the proof within 30 virtual seconds");
   }
   ```
   Field names (`max_tokens`, `last_refill`, `time_until_next_token`) are the private
   `RateLimiter` fields from throttler.rs:8-12 — the in-file test module accesses them
   via `use super::*`; adjust only if names differ in source, keeping the procedure.
3. Run both tests plus the two crates' full suites.

**Tests:**
- `delayer_gates_on_the_seam_timer_without_wall_sleep`: setup `DelayConfig::new(500)`
  under `start_paused`, whole body inside one outer `tokio::time::timeout(30s, async
  {…})` → first `futures::poll!` Pending → plain inner `fut.await` (the EIP's own timer is
  the earlier virtual deadline, so paused auto-advance fires it first; the outer timer is
  only the later safety deadline) → assert Ok and virtual elapsed
  (`tokio::time::Instant`) ≥ 500 ms. command: `cargo test -p camel-processor
  delayer_gates_on_the_seam_timer_without_wall_sleep`. expected: passes on first run
  (this is a proof of the rewired gating, not a rewire detector — source audit owns that).
- `throttle_gated_call_is_timer_gated`: setup `ThrottlerConfig::new(1, 1s)` under
  `start_paused`, whole body inside one outer `tokio::time::timeout(30s, async {…})`,
  first `run` Completed, `max_tokens = 0.0` → first `futures::poll!` Pending → record
  positive `time_until_next_token()` as `wait`, restore `max_tokens` 1.0, backdate
  `last_refill` one period → plain inner `fut.await` → assert Completed and virtual
  elapsed ≥ `wait`. command: `cargo test -p camel-processor
  throttle_gated_call_is_timer_gated`. expected: passes on first run.

**Acceptance:**
- Both new tests pass; `cargo test -p camel-processor` exits 0.
- Each named-test command reports exactly ONE executed test (e.g.
  `cargo test -p camel-processor delayer_gates_on_the_seam_timer_without_wall_sleep`
  shows `1 passed`), proving the filter matches the intended test.
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo xtask lint-test-sleep` and `cargo xtask lint-unbounded-wait` exit 0.
- Neither test contains `std::thread::sleep`, `tokio::time::pause()`/`advance()` calls,
  or any wall-clock measurement (`std::time::Instant` measured elapsed); each test body
  is wrapped by exactly one outer `tokio::time::timeout`.

- [x] 1.6

## verification

### Task 1.7: Seam-exhaustion verification (master check 1 evidence)

**Files:**
- `openspec/changes/clock-call-sites/verification.md` (new — evidence for the park report)

**Steps:**
1. `grep -rnE 'Instant::now|SystemTime::now|tokio::time|time::(sleep|timeout|interval)'
   crates/camel-processor/src crates/languages/camel-language-simple/src --include=*.rs`.
   Paste the full output into `verification.md`. For each hit, record one verdict: `test`
   (a `*_tests.rs` file or inside a `#[cfg(test)]` mod, giving the mod's start line),
   `comment`, or `PROD`. The only allowed `PROD` hit is `cache_eip.rs:≈896`
   `SystemTime::now()`, and the line directly above it must be
   `// clock-seam exemption: CacheEntry::expires_at is std SystemTime`. Any other `PROD`
   hit FAILS and goes back to its owning task (1.1–1.5). Never edit source to make the
   grep pass.
2. Verify scope invariants and record them in verification.md:
   `git diff --stat 8c1bf87fb..HEAD -- openspec/specs/` is empty (landed requirement bytes
   untouched); `crates/camel-api/src/clock.rs` has an empty diff vs `8c1bf87fb` (frozen
   seam); `git diff --name-only 8c1bf87fb..HEAD | grep -E "camel-core|camel-component-api"`
   is empty (no out-of-scope crate touched); `git status --short` is clean.
3. Paste `git diff 8c1bf87fb..HEAD --stat -- crates/` into `verification.md` and confirm
   that only files named in design.md's audit table changed. A reviewer (r_glm) checks the
   diff against the audit table and the 8 annotation lines. No scripted hunk matcher.
4. Run the remaining mission gates and record each exit code in verification.md (master
   check 3's full list, both affected-crate lanes included):
   ```bash
   cargo test -p camel-processor
   cargo test -p camel-language-simple
   cargo test -p camel-api
   cargo clippy -p camel-processor -p camel-language-simple -p camel-api --all-targets \
     -- -D warnings
   cargo fmt --check --all
   cargo xtask lint-unwrap
   cargo xtask lint-test-sleep
   cargo xtask lint-unbounded-wait
   cargo xtask lint-context-citations
   openspec validate clock-call-sites --type change
   ```
5. Write `openspec/changes/clock-call-sites/verification.md` with: the full grep output
   with one verdict per hit (test/comment/PROD, with the cfg(test) mod start line for
   test verdicts), the scope-invariant results, the `--stat` diff confirmation, the gate
   exit codes from step 4, and the per-task before/after operation table reconciled
   against design.md's audit table (27 processor + 1 Simple operations, 8 annotations,
   1 exempt site).

**Tests:** (this is a verification task — the "test" is the recorded evidence)
- The grep verdicts show exactly one PROD hit (the exempt cache_eip site with the
  exemption comment directly above); all four scope invariants hold; the --stat diff
  names only audited-table files; all ten gate commands exit 0.

**Acceptance:**
- `verification.md` exists with all recorded sections (grep verdicts, scope invariants,
  --stat confirmation, gate table, operation table).
- Every scope invariant verifiably holds (commands recorded with exit codes).
- This task modified ONLY `verification.md` (`git status --short` shows nothing else).

- [x] 1.7
