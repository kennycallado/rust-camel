# Design: circuit-breaker-cas-race

## Approach

All three defects occur in the duplicated post-call logic of `CircuitBreakerService::call` and `CircuitBreakerGate::after_result` in `crates/camel-processor/src/circuit_breaker.rs`. We consolidate slow-path transitions into private methods on `SharedBreakerState` while keeping the lock-free `Closed` success fast path and lockless `FREE -> HELD` probe admission intact.

### Transition edges and termination proof

Every mutation of `SharedBreakerState::state` in the module:

| Edge | Transition | Holds `opened_at` lock? | Call sites |
|---|---|---|---|
| E1 | `CLOSED -> OPEN` | Yes (`with_transition`) | `SharedBreakerState::record_closed_failure` |
| E2 | `OPEN -> HALF_OPEN_PROBE_HELD` | Yes (`opened_at.lock()`) | `SharedBreakerState::try_transition_to_half_open` |
| E3 | `HALF_OPEN_PROBE_HELD -> HALF_OPEN_PROBE_FREE` | Yes (`with_transition`) | `CircuitBreakerService::poll_ready_as_probe` |
| E4 | `HALF_OPEN_PROBE_FREE -> HALF_OPEN_PROBE_HELD` | **No (lockless)** | `CircuitBreakerService::poll_ready`, `CircuitBreakerGate::before_call` |
| E5 | `{HELD, FREE} -> CLOSED` | Yes (`with_transition`) | `SharedBreakerState::try_close_from_half_open` |
| E6 | `{HELD, FREE} -> OPEN` | Yes (`with_transition`) | `SharedBreakerState::try_reopen_from_half_open` |

Because E4 (`FREE -> HELD`) is the sole lockless write to `state` and every exit from `HELD` (E3, E5, E6) acquires `opened_at`, any strong `compare_exchange` loop inside `with_transition` from `{HELD, FREE}` to `target` (`STATE_OPEN` or `STATE_CLOSED`) terminates in **at most 2 iterations**:

1. Non-HalfOpen initial `Acquire` load → exits immediately (`false`), zero side effects.
2. `HELD` load → no lockless writer can leave `HELD`; attempt 1 commits unconditionally.
3. `FREE` load → attempt 1 either commits or sees `Err(HELD)` from a racing E4; attempt 2 commits from `HELD` unconditionally.

No fixed retry cap is needed, and livelock is impossible.

### Shared methods on `SharedBreakerState`

1. **`transition_from_half_open(&self, target: u8, on_before_cas: impl FnMut(u8), on_commit: impl FnOnce(&mut Option<clock::Instant>)) -> bool`**
   - Runs under `with_transition`. Returns `false` if initial `Acquire` load is not `HELD | FREE`.
   - For `target == STATE_CLOSED`, stores `0` into `consecutive_failures` (`Ordering::Release`) before the CAS loop: because the mutex is held and state is HalfOpen, no `Closed` failure can run and the loop is guaranteed to commit `STATE_CLOSED`; the `AcqRel` CAS ensures any lock-free `Acquire` observer of `STATE_CLOSED` sees `consecutive_failures == 0`.
   - Loops with strong `compare_exchange(s, target, AcqRel, Acquire)`, reloading `s = actual` on `Err(actual)` and calling `on_commit(opened_at)` only on `Ok(_)`.
   - `try_reopen_from_half_open(&self)` sets `*opened_at = Some(clock::now())` inside `on_commit` while still holding the mutex: `opened_at` is never mutated on a non-committed transition, and no `try_transition_to_half_open` reader can observe `STATE_OPEN` with a stale timestamp because every reader locks `opened_at`.
   - `try_close_from_half_open(&self)` passes a no-op `on_commit`.
   - Callers (`CircuitBreakerService`, `CircuitBreakerGate`) log `warn!` / `info!` only when the helper returns `true` (outside the mutex guard).

2. **`record_closed_failure(&self, failure_threshold: u32) -> bool`**
   - Under `with_transition`, returns `false` if `state.load(Acquire) != STATE_CLOSED`.
   - Saturating increment via `consecutive_failures.fetch_update(AcqRel, Acquire, |c| c.checked_add(1))`:
     `Ok(prev)` yields `prev.saturating_add(1)`; `Err(cur)` (only at `u32::MAX`) performs no RMW, keeps `u32::MAX` stored, and yields `cur`. Linearizable against concurrent lockless `swap(0, Release)` from `Closed` successes.
   - If `next >= failure_threshold` and `compare_exchange(STATE_CLOSED, STATE_OPEN, AcqRel, Acquire)` succeeds, writes `*opened_at = Some(clock::now())` and returns `true`; caller logs only on `true`.

### Verification strategy

- Deterministic unit tests pass a one-shot `on_before_cas` hook invoking real lockless `CircuitBreakerGate::before_call()` (`FREE -> HELD`, lock-free) before attempt 1, proving both `HalfOpen -> Open` and `HalfOpen -> Closed` commit on attempt 2.
- Non-HalfOpen guard test verifies `try_reopen_from_half_open` leaves `*opened_at` unchanged.
- Saturation tests seed `consecutive_failures` to `u32::MAX - 1` and `u32::MAX` on both `CircuitBreakerService` and `CircuitBreakerGate`.
- Barrier stress tests race lockless `FREE -> HELD` against `HalfOpen -> Open` and `HalfOpen -> Closed`.

## Affected crates

- `camel-processor`: `crates/camel-processor/src/circuit_breaker.rs` only.

## Architecture boundaries

- **Data/control plane (ADR-0001):** Strictly inside data-plane fault-tolerance middleware (`camel-processor`); no RuntimeBus or lifecycle changes.
- **Error disposition (ADR-0019):** Both `CircuitBreakerService` (Tower) and `CircuitBreakerGate` (`RouteChannelService`) share `SharedBreakerState` helpers; `CamelError::Business` neutrality is preserved.
- **Metrics (ADR-0066):** Rejection counters (`camel_circuit_breaker_rejections_total`) remain unchanged; transition logs emit strictly on commit.
- **Other subsystems:** Runtime, DSL, Components, Services, Languages, and Functions are unaffected.

## Alternatives considered

1. **Unconditional `state.store(STATE_OPEN, Release)` under `with_transition`.** Rejected: drops expected-state CAS verification and breaks symmetry with `try_close_from_half_open`.
2. **Locking `FREE -> HELD` under `opened_at`.** Rejected: adds mutex contention to probe admission when a 2-iteration CAS loop solves the race locklessly.
3. **`fetch_add(1)` with `prev.saturating_add(1)`.** Rejected: `fetch_add(1)` still wraps the stored `AtomicU32` to `0` at `u32::MAX`.
