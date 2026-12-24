# circuit-breaker Specification

## Purpose
TBD - created by archiving change circuit-breaker-cas-race. Update Purpose after archive.
## Requirements
### Requirement: Half-open probe failure commits Open transition atomically under CAS race

When a half-open probe fails in `CircuitBreakerService` or `CircuitBreakerGate`,
the breaker SHALL transition from either half-open substate
(`STATE_HALF_OPEN_PROBE_HELD` or `STATE_HALF_OPEN_PROBE_FREE`) to `STATE_OPEN`
using a state-bounded compare-and-exchange loop under the `opened_at` transition
mutex. The loop SHALL retry on CAS failure while `state` remains in either
half-open substate (closing the race with lockless `FREE -> HELD` probe
admission) and SHALL exit without side effects if `state` is no longer
half-open. The breaker SHALL update `opened_at` to `Some(clock::now())` and emit
the `HalfOpen -> Open` transition warning log if and only if the CAS to
`STATE_OPEN` commits; `opened_at` SHALL be written while still holding the
transition mutex so no concurrent expiry check can observe `STATE_OPEN` paired
with a stale timestamp.

#### Scenario: HalfOpen-to-Open commits across a concurrent FREE-to-HELD race

- **GIVEN** a circuit breaker in `STATE_HALF_OPEN_PROBE_FREE` with a prior
  `opened_at` timestamp
- **WHEN** a half-open probe failure begins its `HalfOpen -> Open` transition
  and a concurrent lockless `FREE -> HELD` probe admission flips `state` from
  `STATE_HALF_OPEN_PROBE_FREE` to `STATE_HALF_OPEN_PROBE_HELD` between the
  initial load and the first `compare_exchange`
- **THEN** the first `compare_exchange` fails without mutating `opened_at`, the
  loop reloads `STATE_HALF_OPEN_PROBE_HELD`, the second `compare_exchange`
  commits `STATE_OPEN`, `opened_at` is updated to a fresh timestamp while the
  transition mutex is held, and the circuit is observed in `Open` (never left
  wedged in `HalfOpen`)

#### Scenario: HalfOpen-to-Open does not mutate opened_at when state already left HalfOpen

- **GIVEN** a circuit breaker whose state is already `STATE_OPEN` (or
  `STATE_CLOSED`) with a recorded `opened_at` timestamp
- **WHEN** a late half-open failure transition runs
- **THEN** the transition returns `false`, `state` is unchanged, `opened_at`
  retains its exact prior value, and no `HalfOpen -> Open` warning is emitted

#### Scenario: Concurrent probe admissions and probe failures never wedge the breaker

- **GIVEN** a `CircuitBreakerGate` (or `CircuitBreakerService`) repeatedly
  placed in `STATE_HALF_OPEN_PROBE_FREE` across multiple rounds
- **WHEN** concurrent tasks race lockless `before_call()` (`FREE -> HELD`)
  against `after_result(&Err(...))` (`HalfOpen -> Open`) behind a barrier
- **THEN** every round settles in `Open` with a refreshed `opened_at` and never
  remains stuck in `HalfOpen`

### Requirement: Half-open recovery commits Closed transition without a fixed retry cap

When a half-open probe succeeds (including on a breaker-neutral
`CamelError::Business` error) in `CircuitBreakerService` or
`CircuitBreakerGate`, the breaker SHALL transition from either half-open
substate (`STATE_HALF_OPEN_PROBE_HELD` or `STATE_HALF_OPEN_PROBE_FREE`) to
`STATE_CLOSED` using a state-bounded compare-and-exchange loop under the
`opened_at` transition mutex, with no fixed iteration cap (replacing the
previous `0..3` cap). The loop SHALL exit only when the CAS to `STATE_CLOSED`
commits or when `state` is no longer in either half-open substate. Before or
atomically with publishing `STATE_CLOSED`, `consecutive_failures` SHALL be reset
to `0` so any `Acquire` observer of `STATE_CLOSED` observes zero consecutive
failures. The `HalfOpen -> Closed` info log SHALL fire if and only if the
transition commits.

#### Scenario: HalfOpen-to-Closed commits across a concurrent FREE-to-HELD race

- **GIVEN** a circuit breaker in `STATE_HALF_OPEN_PROBE_FREE` with non-zero
  `consecutive_failures`
- **WHEN** a half-open recovery runs and a concurrent lockless `FREE -> HELD`
  admission flips `state` between the initial load and the first
  `compare_exchange`
- **THEN** the recovery loop retries on `STATE_HALF_OPEN_PROBE_HELD`, commits
  `STATE_CLOSED` on the second attempt, and leaves `consecutive_failures` at `0`

#### Scenario: HalfOpen-to-Closed is a no-op once state has left HalfOpen

- **GIVEN** a circuit breaker whose state is `STATE_OPEN` or `STATE_CLOSED`
- **WHEN** a late half-open recovery transition runs
- **THEN** the transition returns `false`, `state` is unchanged, and no
  `HalfOpen -> Closed` log record is emitted

#### Scenario: Concurrent probe admissions and probe recoveries always reach Closed

- **GIVEN** a `CircuitBreakerGate` repeatedly placed in
  `STATE_HALF_OPEN_PROBE_FREE` across multiple rounds
- **WHEN** concurrent tasks race lockless `before_call()` (`FREE -> HELD`)
  against `after_result(&Ok(...))` (`HalfOpen -> Closed`) behind a barrier
- **THEN** every round settles in `Closed` with `consecutive_failures == 0`

### Requirement: Closed-state failure counting uses overflow-safe saturating arithmetic

When a non-business failure is recorded while `state` is `STATE_CLOSED` in
`CircuitBreakerService` or `CircuitBreakerGate`, the breaker SHALL increment
`consecutive_failures` atomically with saturation at `u32::MAX` (never using
unchecked `fetch_add(1)` or unchecked `prev + 1`). If `consecutive_failures` is
already `u32::MAX`, the counter SHALL remain `u32::MAX` without panicking in
debug builds or wrapping to `0` in release builds, and the threshold comparison
`next >= failure_threshold` SHALL evaluate against the saturated value. When the
threshold is reached and `compare_exchange(STATE_CLOSED, STATE_OPEN, ...)`
commits, `opened_at` SHALL be written while holding the transition mutex and the
`Closed -> Open` warning SHALL be logged only on commit.

#### Scenario: Failure at u32::MAX - 1 increments to u32::MAX and opens the circuit

- **GIVEN** a `CircuitBreakerGate` and a `CircuitBreakerService` configured with
  `failure_threshold = u32::MAX` in `STATE_CLOSED` with `consecutive_failures`
  seeded to `u32::MAX - 1`
- **WHEN** one non-business failure is recorded on each
- **THEN** `consecutive_failures` reaches `u32::MAX` without panic or wrap, the
  circuit transitions to `STATE_OPEN`, and `opened_at` is set

#### Scenario: Failure at u32::MAX saturates without panic or wrap to zero

- **GIVEN** a `CircuitBreakerGate` and a `CircuitBreakerService` configured with
  `failure_threshold = u32::MAX` in `STATE_CLOSED` with `consecutive_failures`
  already at `u32::MAX`
- **WHEN** one non-business failure is recorded on each
- **THEN** no arithmetic overflow panic occurs, `consecutive_failures` remains
  `u32::MAX` (never wraps to `0`), and the circuit transitions to `STATE_OPEN`

#### Scenario: Failure below threshold increments normally without opening

- **GIVEN** a `CircuitBreakerGate` configured with `failure_threshold = 3` in
  `STATE_CLOSED` with `consecutive_failures = 0`
- **WHEN** two non-business failures are recorded
- **THEN** `consecutive_failures` equals `2` and the circuit remains
  `STATE_CLOSED`

