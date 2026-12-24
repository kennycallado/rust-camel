# Tasks: circuit-breaker-cas-race

## camel-processor

### Task 1.1: Consolidate HalfOpen state-bounded CAS loops in `SharedBreakerState` and wire both breaker surfaces

Covers spec requirements:
- `Half-open probe failure commits Open transition atomically under CAS race` (deterministic `FREE -> HELD` race and non-HalfOpen guard scenarios)
- `Half-open recovery commits Closed transition without a fixed retry cap` (deterministic `FREE -> HELD` race and non-HalfOpen guard scenarios)

**Files:**
- `crates/camel-processor/src/circuit_breaker.rs` (modified)

**Steps:**
1. Add a private `#[inline]` method `SharedBreakerState::transition_from_half_open(&self, target: u8, mut on_before_cas: impl FnMut(u8), on_commit: impl FnOnce(&mut Option<clock::Instant>)) -> bool` in `crates/camel-processor/src/circuit_breaker.rs`. Inside the `self.with_transition` closure receiving `opened_at`:
   - Load `let mut s = self.state.load(Ordering::Acquire);`.
   - If `!matches!(s, STATE_HALF_OPEN_PROBE_HELD | STATE_HALF_OPEN_PROBE_FREE)`, return `false` immediately without touching `consecutive_failures` or `opened_at`.
   - If `target == STATE_CLOSED`, execute `self.consecutive_failures.store(0, Ordering::Release);` before entering the CAS loop so any lock-free `Acquire` observer of `STATE_CLOSED` immediately sees `consecutive_failures == 0`.
   - Loop with the explicit guard `while matches!(s, STATE_HALF_OPEN_PROBE_HELD | STATE_HALF_OPEN_PROBE_FREE)` (blesser Minor #1): invoke `on_before_cas(s)`, then execute strong `self.state.compare_exchange(s, target, Ordering::AcqRel, Ordering::Acquire)`. On `Ok(_)`, invoke `on_commit(opened_at)` while still holding the `opened_at` mutex and return `true`. On `Err(actual)`, set `s = actual` and continue the loop.
   - Return `false` if the `while` loop exits because `s` is no longer a HalfOpen substate.
2. Add private convenience methods on `SharedBreakerState`:
   - `fn try_reopen_from_half_open(&self) -> bool` delegating to `self.transition_from_half_open(STATE_OPEN, |_| {}, |opened_at| *opened_at = Some(clock::now()))`.
   - `fn try_close_from_half_open(&self) -> bool` delegating to `self.transition_from_half_open(STATE_CLOSED, |_| {}, |_| {})`.
3. Replace the duplicated `for _ in 0..3` HalfOpen recovery block and the discarded `let _ = state.state.compare_exchange` HalfOpen reopen block in `CircuitBreakerService::call` (`crates/camel-processor/src/circuit_breaker.rs`) with `state.try_close_from_half_open()` and `state.try_reopen_from_half_open()`, emitting `tracing::info!("Circuit breaker transitioning from HalfOpen to Closed")` and `tracing::warn!("Circuit breaker transitioning from HalfOpen to Open (probe failed)")` strictly when the respective helper returns `true` (outside the mutex guard).
4. Replace the matching duplicated HalfOpen recovery (`for _ in 0..3`) and HalfOpen reopen (`let _ = self.state.state.compare_exchange`) blocks in `CircuitBreakerGate::after_result` (`crates/camel-processor/src/circuit_breaker.rs`) with `self.state.try_close_from_half_open()` and `self.state.try_reopen_from_half_open()`, emitting `tracing::info!("Circuit breaker gate: HalfOpen → Closed")` and `tracing::warn!("Circuit breaker gate: HalfOpen → Open (probe failed)")` strictly when the respective helper returns `true` (outside the mutex guard).
5. Preserve the lock-free `STATE_CLOSED` success fast path, lockless `FREE -> HELD` admission in `poll_ready` and `before_call`, `CamelError::Business` neutrality, and ADR-0066 rejection counters (`record_rejection`) unchanged.
6. Add the four deterministic unit tests below to `mod tests` in `crates/camel-processor/src/circuit_breaker.rs`.

**Tests:**
- `name`: `half_open_reopen_commits_across_free_to_held_race`
  - `setup`: Build a `CircuitBreakerGate` via `gate_with(CircuitBreakerConfig::new().failure_threshold(1).open_duration(Duration::from_secs(60)))`, store `STATE_HALF_OPEN_PROBE_FREE` into `gate.state.state`, and set `*gate.state.opened_at.lock().unwrap_or_else(|e| e.into_inner()) = None`. Record `let mut seen = Vec::new();` and `let mut raced = false;`.
  - `action`: Call `gate.state.transition_from_half_open(STATE_OPEN, |s| { seen.push(s); if !raced { raced = true; assert!(matches!(gate.before_call(), CircuitBreakerDecision::Allow)); } }, |opened_at| *opened_at = Some(clock::now()))`.
  - `assert`: Return value is `true`; `seen == vec![STATE_HALF_OPEN_PROBE_FREE, STATE_HALF_OPEN_PROBE_HELD]`; `observe(&gate.state) == ObservedState::Open`; `gate.state.opened_at.lock().unwrap_or_else(|e| e.into_inner()).is_some()` is `true`.
  - `command`: `cargo test -p camel-processor --lib circuit_breaker::tests::half_open_reopen_commits_across_free_to_held_race`
  - `expected`: Fails before implementation (`transition_from_half_open` does not exist / old single CAS drops reopen on `FREE -> HELD` race); passes after implementation.
- `name`: `half_open_reopen_noop_when_not_half_open_preserves_opened_at_and_silent`
  - `setup`: Build three `CircuitBreakerGate` instances with `failure_threshold(1)` and `open_duration(Duration::from_secs(60))`: a positive-control gate seeded in `STATE_HALF_OPEN_PROBE_HELD`, a gate in `STATE_OPEN` with `*gate.state.opened_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(sentinel)` where `sentinel = clock::now()`, and a gate in `STATE_CLOSED` with `opened_at = None`.
  - `action`: First run a positive control under `crate::test_log_capture::capture_debugs_with_span_records` (calling `tracing::callsite::rebuild_interest_cache()` inside the closure before invoking `control_gate.after_result(&Err(CamelError::ProcessorError("probe".into())))`) so the callsite is guaranteed observed. Then, under a fresh `crate::test_log_capture::capture_debugs_with_span_records` call, invoke `gate.state.try_reopen_from_half_open()` on the `STATE_OPEN` and `STATE_CLOSED` gates and `gate.after_result(&Err(CamelError::ProcessorError("late".into())))` on the `STATE_OPEN` gate.
  - `assert`: Positive control transitions `control_gate` to `ObservedState::Open` and emits exactly one captured event containing `HalfOpen → Open`; on the non-HalfOpen capture, both `try_reopen_from_half_open()` calls return `false`, the `STATE_OPEN` gate remains `ObservedState::Open` with `*opened_at == Some(sentinel)` bit-identically, the `STATE_CLOSED` gate remains `ObservedState::Closed { consecutive_failures: 0 }` with `opened_at.is_none()`, and captured events contain zero entries mentioning `HalfOpen`.
  - `command`: `cargo test -p camel-processor --lib circuit_breaker::tests::half_open_reopen_noop_when_not_half_open_preserves_opened_at_and_silent`
  - `expected`: Fails before implementation (`try_reopen_from_half_open` does not exist); passes after implementation.
- `name`: `half_open_recovery_commits_across_free_to_held_race`
  - `setup`: Build a `CircuitBreakerGate` with `failure_threshold(2)` and `open_duration(Duration::from_secs(60))`, store `STATE_HALF_OPEN_PROBE_FREE` into `gate.state.state`, and store `5` into `gate.state.consecutive_failures`. Record `let mut seen = Vec::new();` and `let mut raced = false;`.
  - `action`: Call `gate.state.transition_from_half_open(STATE_CLOSED, |s| { seen.push(s); if !raced { raced = true; assert!(matches!(gate.before_call(), CircuitBreakerDecision::Allow)); } }, |_| {})`.
  - `assert`: Return value is `true`; `seen == vec![STATE_HALF_OPEN_PROBE_FREE, STATE_HALF_OPEN_PROBE_HELD]`; `observe(&gate.state) == ObservedState::Closed { consecutive_failures: 0 }`.
  - `command`: `cargo test -p camel-processor --lib circuit_breaker::tests::half_open_recovery_commits_across_free_to_held_race`
  - `expected`: Fails before implementation (`transition_from_half_open` does not exist); passes after implementation.
- `name`: `half_open_recovery_noop_when_not_half_open_emits_no_log`
  - `setup`: Build three `CircuitBreakerGate` instances: a positive-control gate seeded in `STATE_HALF_OPEN_PROBE_HELD`, a gate in `STATE_OPEN`, and a gate in `STATE_CLOSED`.
  - `action`: First run a positive control under `crate::test_log_capture::capture_debugs_with_span_records` (calling `tracing::callsite::rebuild_interest_cache()` inside the closure before invoking `control_gate.after_result(&Ok(make_exchange()))`) so the callsite is guaranteed observed. Then, under a fresh `crate::test_log_capture::capture_debugs_with_span_records` call, invoke `try_close_from_half_open()` on the `STATE_OPEN` and `STATE_CLOSED` gates and `after_result(&Ok(make_exchange()))` on the `STATE_OPEN` gate.
  - `assert`: Positive control transitions `control_gate` to `ObservedState::Closed { consecutive_failures: 0 }` and emits exactly one captured event containing `HalfOpen → Closed`; on the non-HalfOpen capture, both `try_close_from_half_open()` calls return `false`, states remain `ObservedState::Open` and `ObservedState::Closed { consecutive_failures: 0 }` respectively, and captured events contain zero entries mentioning `HalfOpen`.
  - `command`: `cargo test -p camel-processor --lib circuit_breaker::tests::half_open_recovery_noop_when_not_half_open_emits_no_log`
  - `expected`: Fails before implementation (`try_close_from_half_open` does not exist); passes after implementation.

**Acceptance:**
- Zero `for _ in 0..3` retry loops and zero `let _ = state.state.compare_exchange` or `let _ = self.state.state.compare_exchange` calls remain in `crates/camel-processor/src/circuit_breaker.rs`.
- `cargo test -p camel-processor --lib circuit_breaker::tests` passes including all 4 new tests and all pre-existing circuit breaker tests.
- `cargo fmt --check` and `cargo clippy -p camel-processor --all-targets -- -D warnings` exit 0.
- No new `.unwrap()` calls in non-test production code (`cargo xtask lint-unwrap` exits 0).

- [x] 1.1

### Task 1.2: Implement overflow-safe saturating `Closed` failure counting in `SharedBreakerState::record_closed_failure`

Covers spec requirement:
- `Closed-state failure counting uses overflow-safe saturating arithmetic` (all 3 scenarios: `u32::MAX - 1`, `u32::MAX`, and below-threshold increment)

**Files:**
- `crates/camel-processor/src/circuit_breaker.rs` (modified)

**Steps:**
1. Add a private method `SharedBreakerState::record_closed_failure(&self, failure_threshold: u32) -> bool` in `crates/camel-processor/src/circuit_breaker.rs`. Inside the `self.with_transition` closure receiving `opened_at`:
   - Load `self.state.load(Ordering::Acquire)`; if it is not `STATE_CLOSED`, return `false` without mutating `consecutive_failures` or `opened_at`.
   - Compute the saturated failure count via:
     `let next = match self.consecutive_failures.fetch_update(Ordering::AcqRel, Ordering::Acquire, |c| c.checked_add(1)) { Ok(prev) => prev.saturating_add(1), Err(cur) => cur };`
   - If `next >= failure_threshold` and `self.state.compare_exchange(STATE_CLOSED, STATE_OPEN, Ordering::AcqRel, Ordering::Acquire).is_ok()`, write `*opened_at = Some(clock::now())` inside the `Ok` branch (while holding the transition mutex) and return `true`; otherwise return `false`.
2. Replace the duplicated unchecked `fetch_add(1)` / `prev + 1` `Closed` failure block in `CircuitBreakerService::call` (`crates/camel-processor/src/circuit_breaker.rs`) with `state.record_closed_failure(config.failure_threshold)`, emitting `tracing::warn!(threshold = config.failure_threshold, "Circuit breaker transitioning from Closed to Open (failure threshold reached)")` strictly when `record_closed_failure` returns `true` (outside the mutex guard).
3. Replace the matching duplicated `Closed` failure block in `CircuitBreakerGate::after_result` (`crates/camel-processor/src/circuit_breaker.rs`) with `self.state.record_closed_failure(self.config.failure_threshold)`, emitting `tracing::warn!(threshold = self.config.failure_threshold, "Circuit breaker gate: Closed → Open (failure threshold reached)")` strictly when `record_closed_failure` returns `true` (outside the mutex guard).
4. Add the three unit tests below to `mod tests` in `crates/camel-processor/src/circuit_breaker.rs`.

**Tests:**
- `name`: `closed_failure_at_u32_max_minus_one_increments_and_opens_gate_and_service`
  - `setup`: Build a `CircuitBreakerGate` and a `CircuitBreakerService` (wrapping `failing_processor()`), each configured with `CircuitBreakerConfig::new().failure_threshold(u32::MAX).open_duration(Duration::from_secs(60))`. Seed `consecutive_failures.store(u32::MAX - 1, Ordering::Release)` on both while `state` is `STATE_CLOSED`.
  - `action`: Call `gate.after_result(&Err(CamelError::ProcessorError("boom".into())))` on the gate, and `svc.ready().await.expect("ready").call(make_exchange()).await` on the service.
  - `assert`: On both gate and service, `consecutive_failures.load(Ordering::Acquire) == u32::MAX`, `observe(&state) == ObservedState::Open`, and `opened_at.lock().unwrap_or_else(|e| e.into_inner()).is_some()` is `true`.
  - `command`: `cargo test -p camel-processor --lib circuit_breaker::tests::closed_failure_at_u32_max_minus_one_increments_and_opens_gate_and_service`
  - `expected`: Passes once saturating path is in place (pins the `u32::MAX - 1 -> u32::MAX` boundary on both surfaces).
- `name`: `closed_failure_at_u32_max_saturates_without_panic_or_wrap_gate_and_service`
  - `setup`: Build a `CircuitBreakerGate` and a `CircuitBreakerService` (wrapping `failing_processor()`), each configured with `CircuitBreakerConfig::new().failure_threshold(u32::MAX).open_duration(Duration::from_secs(60))`. Seed `consecutive_failures.store(u32::MAX, Ordering::Release)` on both while `state` is `STATE_CLOSED`.
  - `action`: Call `gate.after_result(&Err(CamelError::ProcessorError("boom".into())))` on the gate, and `svc.ready().await.expect("ready").call(make_exchange()).await` on the service.
  - `assert`: Neither call panics; on both gate and service, `consecutive_failures.load(Ordering::Acquire) == u32::MAX` (never wraps to `0`), `observe(&state) == ObservedState::Open`, and `opened_at.lock().unwrap_or_else(|e| e.into_inner()).is_some()` is `true`.
  - `command`: `cargo test -p camel-processor --lib circuit_breaker::tests::closed_failure_at_u32_max_saturates_without_panic_or_wrap_gate_and_service`
  - `expected`: Fails (panics with arithmetic overflow in debug build) before implementation; passes after implementation.
- `name`: `closed_failure_below_threshold_increments_without_opening`
  - `setup`: Build a `CircuitBreakerGate` configured with `failure_threshold(3)` and `open_duration(Duration::from_secs(60))` in `STATE_CLOSED` with `consecutive_failures == 0`.
  - `action`: Call `gate.after_result(&Err(CamelError::ProcessorError("boom".into())))` twice.
  - `assert`: `observe(&gate.state) == ObservedState::Closed { consecutive_failures: 2 }` and `gate.state.opened_at.lock().unwrap_or_else(|e| e.into_inner()).is_none()` is `true`.
  - `command`: `cargo test -p camel-processor --lib circuit_breaker::tests::closed_failure_below_threshold_increments_without_opening`
  - `expected`: Passes before and after implementation (pins normal below-threshold counting under `fetch_update`).

**Acceptance:**
- Zero `consecutive_failures.fetch_add` and zero `prev + 1` expressions remain in `crates/camel-processor/src/circuit_breaker.rs`.
- `cargo test -p camel-processor --lib circuit_breaker::tests` passes including all 3 new tests.
- `cargo fmt --check` and `cargo clippy -p camel-processor --all-targets -- -D warnings` exit 0.
- `cargo xtask lint-unwrap` exits 0.

- [x] 1.2

### Task 1.3: Add multi-threaded barrier concurrency tests for HalfOpen CAS races and verify crate test lane

Covers spec requirements:
- `Half-open probe failure commits Open transition atomically under CAS race` (concurrent barrier stress scenario)
- `Half-open recovery commits Closed transition without a fixed retry cap` (concurrent barrier stress scenario)

**Files:**
- `crates/camel-processor/src/circuit_breaker.rs` (modified)

**Steps:**
1. Add `concurrent_half_open_reopen_never_wedges_under_free_to_held_race` (`#[tokio::test(flavor = "multi_thread", worker_threads = 4)]`) to `mod tests` in `crates/camel-processor/src/circuit_breaker.rs`. Use `open_duration(Duration::from_secs(60))` (blesser Minor #2) so a `before_call()` executing after `STATE_OPEN` commits never expires back into `HalfOpen`, bound every `Barrier::wait()` with `tokio::time::timeout(Duration::from_secs(5), barrier.wait())`, and bound every spawned `JoinHandle` await with `tokio::time::timeout(Duration::from_secs(5), handle).await` (respecting `lint-unbounded-wait`, ceiling `0`).
2. Add `concurrent_half_open_recovery_always_reaches_closed_under_free_to_held_race` (`#[tokio::test(flavor = "multi_thread", worker_threads = 4)]`) to `mod tests` in `crates/camel-processor/src/circuit_breaker.rs` with `open_duration(Duration::from_secs(60))`, bounded `Barrier::wait()`, and bounded `tokio::time::timeout(Duration::from_secs(5), handle).await` joins.
3. Run the full `camel-processor` integration lane (`cargo test -p camel-processor`), formatting, clippy, and relevant xtask lints to verify zero regressions across the crate.

**Tests:**
- `name`: `concurrent_half_open_reopen_never_wedges_under_free_to_held_race`
  - `setup`: Build a `CircuitBreakerGate` configured with `failure_threshold(1)` and `open_duration(Duration::from_secs(60))`. Run `const ROUNDS: usize = 200;`. At the start of each round, set `*gate.state.opened_at.lock().unwrap_or_else(|e| e.into_inner()) = None` and store `STATE_HALF_OPEN_PROBE_FREE` into `gate.state.state`. Record `let before_round = clock::now();`.
  - `action`: Spawn two tasks synchronized by `Arc::new(Barrier::new(2))` (each awaiting `tokio::time::timeout(Duration::from_secs(5), barrier.wait())`): Task A calls `gate.before_call()`; Task B calls `gate.after_result(&Err(CamelError::ProcessorError("probe fail".into())))`. Join each spawned task handle through `tokio::time::timeout(Duration::from_secs(5), handle).await` (no bare `handle.await`).
  - `assert`: Every round settles with `observe(&gate.state) == ObservedState::Open` (never `ObservedState::HalfOpen`) and `opened_at` is `Some(ts)` with `ts >= before_round`.
  - `command`: `cargo test -p camel-processor --lib circuit_breaker::tests::concurrent_half_open_reopen_never_wedges_under_free_to_held_race`
  - `expected`: Intermittently wedges in `HalfOpen` before Task 1.1; passes all 200 rounds deterministically after Task 1.1.
- `name`: `concurrent_half_open_recovery_always_reaches_closed_under_free_to_held_race`
  - `setup`: Build a `CircuitBreakerGate` configured with `failure_threshold(1)` and `open_duration(Duration::from_secs(60))`. Run `const ROUNDS: usize = 200;`. At the start of each round, store `3` into `gate.state.consecutive_failures` and store `STATE_HALF_OPEN_PROBE_FREE` into `gate.state.state`.
  - `action`: Spawn two tasks synchronized by `Arc::new(Barrier::new(2))` (each awaiting `tokio::time::timeout(Duration::from_secs(5), barrier.wait())`): Task A calls `gate.before_call()`; Task B calls `gate.after_result(&Ok(make_exchange()))`. Join each spawned task handle through `tokio::time::timeout(Duration::from_secs(5), handle).await` (no bare `handle.await`).
  - `assert`: Every round settles with `observe(&gate.state) == ObservedState::Closed { consecutive_failures: 0 }`.
  - `command`: `cargo test -p camel-processor --lib circuit_breaker::tests::concurrent_half_open_recovery_always_reaches_closed_under_free_to_held_race`
  - `expected`: Passes all 200 rounds after Task 1.1 without relying on a fixed retry cap.

**Acceptance:**
- `cargo test -p camel-processor` exits 0 with all unit and integration tests passing.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-unwrap`, `cargo xtask lint-test-sleep`, and `cargo xtask lint-unbounded-wait` exit 0.

- [x] 1.3
