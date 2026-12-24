# Proposal: circuit-breaker-cas-race

**Tracking issue:** `rc-kyepy`
**Affected crates:** `camel-processor`

## Why

The lock-free closed fast path in `crates/camel-processor/src/circuit_breaker.rs` (`SharedBreakerState`, `rc-bnsxr`) serializes slow-path transitions behind `opened_at: Mutex<Option<clock::Instant>>` while permitting lockless probe-slot acquisition (`STATE_HALF_OPEN_PROBE_FREE -> STATE_HALF_OPEN_PROBE_HELD`) in `CircuitBreakerService::poll_ready` and `CircuitBreakerGate::before_call`. Three state-machine defects affect both `CircuitBreakerService` and `CircuitBreakerGate`:

1. **Silent `HalfOpen -> Open` CAS drop and premature mutation.** On a failed half-open probe, the code logs a warning and overwrites `*opened_at = Some(clock::now())` *before* calling `compare_exchange(s, STATE_OPEN, ...)`, then discards the `Result` (`let _ = ...`). If a concurrent lockless `FREE -> HELD` lands between load and CAS, the CAS fails silently: `*opened_at` is mutated and the warning fires while `state` stays wedged in `STATE_HALF_OPEN_PROBE_HELD`.
2. **Fixed 3-try cap on `HalfOpen -> Closed` recovery.** Probe recovery loops `for _ in 0..3`, which can silently drop the `HalfOpen -> Closed` transition instead of looping until commit or non-HalfOpen state.
3. **Unchecked `AtomicU32` increment.** Closed-state failure counting uses `fetch_add(1)` and `prev + 1`, panicking in debug builds or wrapping `consecutive_failures` to `0` in release builds at `u32::MAX` (preventing opening).

## What Changes

**Included (`camel-processor` only):**

- Replace the discarded `HalfOpen -> Open` CAS with a state-bounded CAS loop under `with_transition` over `{STATE_HALF_OPEN_PROBE_HELD, STATE_HALF_OPEN_PROBE_FREE}`, mutating `*opened_at` and logging only when `STATE_OPEN` commits.
- Replace the `for _ in 0..3` recovery loop with a state-bounded CAS loop under `with_transition` exiting only on `STATE_CLOSED` commit or non-HalfOpen state, resetting `consecutive_failures` and logging only on commit.
- Replace unchecked `fetch_add(1)` / `prev + 1` with overflow-safe saturating increment (`fetch_update` with `checked_add(1)` / `saturating_add(1)`).
- Consolidate the duplicated transition logic of `CircuitBreakerService` and `CircuitBreakerGate` into private methods on `SharedBreakerState`.
- Add deterministic unit and multi-threaded concurrency tests covering all three defects on both surfaces.

**Excluded:**

- Public API changes (`CircuitBreakerLayer`, `CircuitBreakerService`, `CircuitBreakerGate`, `CircuitBreakerDecision`, `CircuitBreakerConfig`).
- Changes to `camel-api`, `camel-core`, `camel-dsl`, ADR-0066 metrics families, or single-probe `success_threshold` semantics.

## Acceptance criteria

- `HalfOpen -> Open` loops on CAS while state is HalfOpen under `with_transition`, mutates `*opened_at` and logs only on commit, and never wedges in HalfOpen on a `FREE -> HELD` race.
- `HalfOpen -> Closed` loops while state is HalfOpen without a fixed 3-try cap, zeroing `consecutive_failures` and logging only on commit.
- Closed failure counting saturates at `u32::MAX` without debug panic or release wrap.
- Unit and concurrency tests in `camel-processor` cover all three cases, and `cargo test -p camel-processor` passes.

## Risk budget

**Acceptable:** Minimal, internal to `crates/camel-processor/src/circuit_breaker.rs`. Every locked HalfOpen CAS loop terminates in at most 2 attempts because `FREE -> HELD` is the sole lockless state write.
**Out of bounds:** Locking the `Closed` success fast path, changing public signatures, or altering ADR-0066 metrics or business-error neutrality.
