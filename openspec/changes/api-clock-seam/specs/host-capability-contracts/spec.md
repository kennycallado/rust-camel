## ADDED Requirements

### Requirement: Target-neutral clock seam

The system SHALL provide, in `camel-api`, a `clock` module that exposes the monotonic
clock, the wall clock, sleeping, and deadline timeouts on every workspace target, with
free functions `now() -> clock::Instant` (monotonic), `wall_now() -> clock::SystemTime`
(wall clock), `sleep(Duration)` (awaitable timer), and
`timeout<F: Future>(Duration, F) -> Result<F::Output, Elapsed>` (awaitable deadline), plus
`Instant`, `SystemTime`, `UNIX_EPOCH`, and `Elapsed` re-exported from the module. On
native and WASI targets (`cfg(not(all(target_arch = "wasm32", target_os = "unknown")))`)
the clock types and the timer items SHALL be `std`/`tokio::time` re-exports — `sleep`,
`timeout`, and `Elapsed` are Tokio's own items, not new wrappers — with `now`/`wall_now`
as one-line wrappers over `std`. On the JavaScript target
(`cfg(all(target_arch = "wasm32", target_os = "unknown"))`) the module SHALL substitute
`web-time` clocks and a `gloo-timers` timer implementation behind the same awaited outputs
(native `timeout` accepts `IntoFuture` and returns Tokio's `Timeout`; the JavaScript
`timeout` accepts a `Future` and returns an opaque future).
The crate root SHALL re-export `clock`, `Elapsed`, `now`, `sleep`, `timeout`, and
`wall_now`. The module SHALL NOT introduce a `Clock` trait.

#### Scenario: Native passthrough is behaviour-identical

- **GIVEN** a native (or `wasm32-wasip1`/`wasm32-wasip2`) build of `camel-api`
- **WHEN** a caller invokes `clock::sleep`, `clock::timeout`, `clock::now`, or `clock::wall_now`
- **THEN** the timer calls resolve to `tokio::time`/`std` re-exports with unchanged
  behaviour, and existing delay, throttle, circuit-breaker, dynamic-router, and Simple
  `date:` behaviour is untouched because those sites still call the platform APIs directly

#### Scenario: Crate root re-exports resolve

- **GIVEN** the `camel-api` crate root
- **WHEN** a downstream caller names `camel_api::{clock, Elapsed, now, sleep, timeout, wall_now}`
- **THEN** all items resolve, while `Instant`/`SystemTime`/`UNIX_EPOCH` remain qualified
  under `clock::`

#### Scenario: WASI build pulls none of the JS crates

- **GIVEN** a `wasm32-wasip2` build of `camel-api`
- **WHEN** the dependency graph is resolved
- **THEN** neither `web-time` nor `gloo-timers` nor `wasm-bindgen-futures` appears among
  camel-api's dependencies for that target, because all three are declared only in the
  `target_os = "unknown"` cfg manifest section

#### Scenario: Native builds are unaffected

- **GIVEN** a native build of `camel-api`
- **WHEN** the dependency graph is resolved and the existing suites run
- **THEN** the JS backend crates are absent, and no existing native test or build changes
  behaviour

#### Scenario: Zero-duration sleep completes immediately

- **GIVEN** a caller awaiting `clock::sleep(Duration::ZERO)`
- **WHEN** the await runs
- **THEN** it completes without waiting, matching Tokio's zero-duration behaviour on
  native and the early-return path on the JavaScript backend

#### Scenario: Sub-millisecond remainder rounds up

- **GIVEN** a JavaScript-backend sleep of a duration with a sub-millisecond remainder
- **WHEN** the chunk computation runs
- **THEN** the final chunk is rounded up to the next whole millisecond (400 µs sleeps
  1 ms; 2.3 ms sleeps 3 ms), never truncating to an immediate return

#### Scenario: Extreme durations split into timer-sized chunks

- **GIVEN** a JavaScript-backend sleep longer than `i32::MAX` milliseconds
- **WHEN** the chunk computation runs
- **THEN** the duration splits, in order, into chunks each at most `i32::MAX` ms whose sum
  equals the request rounded up to the next whole millisecond (for example
  `i32::MAX` ms + 400 µs yields `[i32::MAX ms, 1 ms]`), and `Duration::MAX` yields a
  bounded prefix of such chunks without materialising an unbounded list

#### Scenario: Timeout prefers the future when both are ready

- **GIVEN** `clock::timeout` whose future input starts pending and whose timer registers
  while the input is pending (one poll to `Pending` under Tokio paused time)
- **WHEN** the input becomes ready and the clock advances past the deadline, so both the
  future and the deadline are ready at the decisive poll
- **THEN** the timeout returns `Ok` with the future's output — with both sides ready the
  winner reveals the poll order, distinguishing future-first polling from a deadline-first
  regression; a plain zero-deadline await of an already-ready future is Tokio passthrough
  behaviour and documents the zero-deadline contract but does not by itself prove the
  poll order

#### Scenario: Dropped pending timer delivers no expiry signal

- **GIVEN** two identical sleep-and-signal futures under Tokio paused time — an undropped
  positive control, and a negative control held in a `Box::pin`, polled once to `Pending`,
  then dropped before its deadline (dropping a `tokio::pin!` wrapper does not drop the
  future, so the negative control must be boxed for the drop to be real)
- **WHEN** the clock advances past the deadline
- **THEN** the positive control delivers its value to its receiver, so the harness
  demonstrably observes timer expiry, while the dropped control's receiver yields no value
  (its channel closes without a send); the JavaScript backend's actual `clearTimeout`
  cancellation stays UNVERIFIED without a JS host

#### Scenario: Frozen-clock caveat is documented

- **GIVEN** the `camel_api::clock` rustdoc
- **WHEN** a reader checks the documented contract
- **THEN** the doc states that a monotonic clock may not advance during CPU-only execution
  on every host, that sleep is timer-based rather than clock-arithmetic-based for that
  reason, the resolution limits that follow, and which JavaScript-host behaviours remain
  UNVERIFIED without a JS host (`setTimeout` firing, drop-to-`clearTimeout` cancellation,
  zero-duration/timeout parity, `performance.now` monotonicity)
