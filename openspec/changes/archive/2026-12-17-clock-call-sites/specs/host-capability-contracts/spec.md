## ADDED Requirements

### Requirement: Production execution paths read time through the clock seam

In `camel-processor` and `camel-language-simple`, production route-execution-path code
SHALL obtain the four covered time operations — reading the monotonic clock, reading the
wall clock, awaiting a timer, and awaiting a deadline timeout — through the `camel-api`
clock module's free functions (`now`, `wall_now`, `sleep`, `timeout`), rather than calling
`std::time::{Instant, SystemTime}` constructors, `tokio::time::sleep`, or
`tokio::time::timeout` directly, or reading the monotonic clock implicitly via
`Instant::elapsed`. Test code SHALL be exempt: a test's own clock reads, injected clocks,
and sleeps assert on real or virtual time and are not production time use. The landed
"Target-neutral clock seam" requirement's statement that these sites call the platform
APIs directly describes the pre-adoption baseline; its native/WASI passthrough parity
guarantee still applies unchanged after adoption. Exactly one production site is exempt
from this requirement: the cache staleness comparison against `CacheEntry::expires_at` in
`camel-processor` (the entry's expiry is stored as the platform `SystemTime` type, so a
seam comparison would not type-check on the JavaScript target); every other site in the
two crates, including all private clock fields this change migrates, SHALL move to the
seam.

#### Scenario: EIP processor timing resolves through the seam

- **GIVEN** the delay, throttle, circuit-breaker (including its open-duration expiry
  check), resequencer, aggregator, error-handler redelivery backoff, multicast branch
  timeout, wire-tap drain grace, dynamic-router iteration budget, and idempotent-consumer
  abandoned-token clock binding in `camel-processor`, and the Simple `${date:...}`
  wall-clock expressions of `camel-language-simple`
- **WHEN** their production code reads a clock, awaits a timer or deadline timeout, or
  binds a clock function into an internal registry
- **THEN** the call resolves through a `camel_api::clock` free function, and behaviour on
  native targets is unchanged because the seam re-exports the same `std`/`tokio` items
  there, while the landed requirement's direct-call rationale is understood as the
  pre-adoption baseline

#### Scenario: Gated EIPs are testable without wall-clock sleeps

- **GIVEN** a tokio test with paused time (`start_paused = true`) that exercises a
  timing-dependent EIP (delay or throttle) through its public processor API
- **WHEN** the gated call is first polled with an exhausted delay or token budget
- **THEN** the poll returns `Pending` with the timer armed, and awaiting the same future
  under the runtime's auto-advance (for the delay EIP) or after a deterministic refill
  injection into the fixture (for the throttle EIP) completes the call with the measured
  virtual elapsed time at least the configured delay or the recorded timer wait, proving
  the path is gated by its timer rather than by wall-clock time; which calls go through
  the seam is established by the source audit, not by this runtime test
