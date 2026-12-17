# Design: clock-call-sites

## Approach

Mechanical rewire, no behaviour change: every production call is replaced by the
`camel_api::clock` free function that re-exports exactly the same item on native
(`clock::now` = `std Instant::now`, `clock::wall_now` = `std SystemTime::now`,
`clock::sleep` = `tokio::time::sleep`, `clock::timeout` = `tokio::time::timeout`). Call
style: `use camel_api::clock;` at the file top, then `clock::now()` / `clock::sleep(...)`.
Private struct fields holding `Instant` become `clock::Instant` (the same type on native),
so delay/throttle/circuit-breaker/resequencer/aggregator/idempotent-consumer state stays
type-identical while becoming portable. Implicit monotonic reads via `Instant::elapsed()`
become explicit `clock::now().duration_since(start)` (std's `elapsed` is exactly that).
Test code is NOT rewired: a test's own clock reads and sleeps assert on real (or virtual)
time and are not production time use — existing tests keep `std::time`/`tokio::time`
imports, including file-level imports still needed by test modules and the external test
file `idempotent_consumer_tests.rs` (compiler decides per file; clippy `-D warnings`
catches dead imports). Passing `clock::now` where `Instant::now` was passed keeps the same
`fn() -> Instant` type on native, so injected-clock tests stay untouched.

## Audit table — rewired production operations (729 list reconciled and extended, 2026-12-15 @ `8c1bf87fb`; operations counted separately from type annotations)

| file:line | before | after |
|---|---|---|
| camel-processor/src/throttler.rs:22,27 | `Instant::now()` ×2 | `clock::now()` |
| camel-processor/src/throttler.rs:142 | `tokio::time::sleep(wait_time)` | `clock::sleep(wait_time)` |
| camel-processor/src/delayer.rs:51 | `tokio::time::sleep(from_millis)` | `clock::sleep(...)` |
| camel-processor/src/error_handler.rs:446,890 | `tokio::time::sleep(delay)` | `clock::sleep(delay)` |
| camel-processor/src/circuit_breaker.rs:353,380,612,638 | `Instant::now()` ×4 | `clock::now()` |
| camel-processor/src/circuit_breaker.rs:72 | `at.elapsed() >= open_duration` | `clock::now().duration_since(at) >= open_duration` |
| camel-processor/src/aggregator.rs:219,226,236 | `Instant::now()` ×3 | `clock::now()` |
| camel-processor/src/aggregator.rs:563 | `tokio::time::timeout(5s, …)` | `clock::timeout(...)` |
| camel-processor/src/aggregator.rs:695,1192 | `tokio::time::sleep` (select arms) | `clock::sleep` |
| camel-processor/src/resequencer/mod.rs:350 | `Instant::now()` | `clock::now()` |
| camel-processor/src/resequencer/mod.rs:451,499 | `tokio::time::timeout(5s, handle)` ×2 | `clock::timeout` |
| camel-processor/src/resequencer/batch.rs:302 | `tokio::time::sleep` (gap select arm) | `clock::sleep` |
| camel-processor/src/resequencer/stream.rs:206 | `tokio::time::sleep` (gap select arm) | `clock::sleep` |
| camel-processor/src/wire_tap.rs:239 | `tokio::time::timeout(grace, …)` | `clock::timeout` |
| camel-processor/src/dynamic_router.rs:48 | `let start = Instant::now()` | `let start = clock::now()` |
| camel-processor/src/dynamic_router.rs:63 | `start.elapsed() > timeout` | `clock::now().duration_since(start) > timeout` |
| camel-processor/src/multicast_segment.rs:219 | `tokio::time::timeout(dur, outcome)` | `clock::timeout` |
| camel-processor/src/idempotent_consumer.rs:428 | `AbandonedTokenRegistry::new(Instant::now)` (clock fn passed) | `AbandonedTokenRegistry::new(clock::now)` |
| camel-language-simple/src/date.rs:222 | `std::time::SystemTime::now().duration_since(UNIX_EPOCH)` | `camel_api::wall_now().duration_since(camel_api::clock::UNIX_EPOCH)` |

= 27 processor operations + 1 Simple-language operation rewired. Type annotations moving to
`clock::Instant` (no operation count): throttler.rs:12 (`last_refill`),
circuit_breaker.rs:32 + :59 (`opened_at` field + `with_transition` signature),
aggregator.rs:211 (`last_updated`), resequencer/mod.rs:122 (`last_inout_warn`),
idempotent_consumer.rs:208 + :211 + :216 (`AbandonedTokenRegistry`: the `entries` deadline
map value type, the `now: Box<dyn Fn() -> Instant>` clock field, and the `new` constructor
parameter — migrating only the clock field would leave the deadline map on the platform
type, which would not match the JS clock) = 8 annotations total; the field doc comment at
:209 updated to say production passes `clock::now`. All are private or type-identical on
native, so injected-clock tests (`idempotent_consumer_tests.rs`) still compile unchanged.

## Kept on std/tokio directly (with reason)

| site | reason |
|---|---|
| camel-processor/src/cache_eip.rs:896 `t <= SystemTime::now()` | The compared `CacheEntry::expires_at` (camel-api/src/cache.rs:27) is stored as `std::time::SystemTime` by the cache repositories; `clock::wall_now()` is `web_time::SystemTime` on the JS target, so the comparison would not compile there. Type-consistency with the stored field requires this site to stay on `std` until the cache subsystem moves to epoch-offset comparisons — parked as follow-up. |
| (none) sleep/timeout sites | No scoped site must stay on tokio: every audited sleep/timeout has an exact seam equivalent. |

Seam-extension notes parked (not in this change, not in the scoped crates):
`tokio::time::interval` (camel-core cache sweeps, context_builder ticker),
`tokio::time::sleep_until` + `tokio::time::Instant` (camel-core transacted_segment),
`timeout_at` (camel-core hot-reload watcher); camel-core `consumer_management` uses Tokio
`Instant` for absolute budget deadlines plus relative `tokio::time::timeout` waits — a
future rewire there needs the absolute-deadline shape, not `timeout_at` per se. camel-core
/ camel-component-api production sites (~40) are follow-up work.

## Determinism proof

`tokio` dev-dep already has `test-util` in camel-processor (precedent: aggregator.rs:1841).
After the rewire, delay gating is timer-driven, but monotonic *reads* stay `std` real-time
on native (`clock::now` = `std Instant::now`), so a paused-time test must prove **timer
gating**, not virtual refill — distinguishing seam use from direct tokio calls is the
source audit's job (the audit table above), not the runtime test's. Both new tests assert
the gated first poll is `Pending`, then let tokio's paused auto-advance or a deterministic
fixture refill make progress; the whole proof body sits under one outer
`tokio::time::timeout` whose deadline is deliberately the LATER virtual deadline — tokio
always advances to the EARLIER deadline first, so the EIP's own timer fires before the
safety timeout could. No wall-clock ceilings. Two new tests, no existing test modified:

- `delayer_gates_on_the_seam_timer_without_wall_sleep` (`delayer.rs`,
  `#[tokio::test(start_paused = true)]`): `DelayConfig::new(500)`, `DelayerService::new`;
  pin the `call` future, first poll → `Pending`; then await the SAME future — idle tokio
  auto-advances to the EIP's own 500 ms virtual deadline BEFORE the outer 30 s virtual
  safety deadline (the safety timeout is not a wall-clock watchdog; it exists so the proof
  body is bounded) → `Ready(Ok)`; assert `tokio::time::Instant` elapsed ≥ 500 ms. A
  wall-driven path would leave the virtual clock at ~0 with the future still `Pending`.
- `throttle_gated_call_is_timer_gated` (`throttler.rs`,
  `#[tokio::test(start_paused = true)]`): `ThrottlerConfig::new(1, 1s)`; clone the
  `limiter: Arc<Mutex<RateLimiter>>` handle BEFORE creating the future; first `run`
  completes consuming the only token; then set the fixture's `max_tokens` to `0.0`
  (tokio pause does NOT freeze `std::time::Instant` — a scheduler stall of one real second
  between the first call and the first poll could otherwise refill the bucket and let the
  second call complete ungated); pin the second `run`, first poll → `Pending`; then under
  the limiter lock assert `time_until_next_token() > Duration::ZERO` and record it as
  `wait` (the armed wait can be shorter than the full period because `try_acquire` credits
  partial real-time refill before arming); restore `max_tokens` to `1.0` and backdate
  `last_refill` by one period (fixture injection — the refill math then sees a full
  period, deterministically); drop the lock, await → `Completed`; assert
  `tokio::time::Instant` elapsed ≥ `wait`. Without the fixture injection the gated loop
  could never observe refill under pause (the monotonic read stays real-time on native),
  which is exactly why the test targets gating, not virtual refill.

## Spec disposition

ADD-only: one new requirement "Production execution paths read time through the clock seam"
in `host-capability-contracts`, SHALL scoped to `camel-processor` + `camel-language-simple`
and the four covered operations (monotonic read, wall read, timer sleep, deadline timeout),
with an explicit test exemption and an explicit statement that the landed part-1
requirement's "those sites still call the platform APIs directly" rationale describes the
pre-adoption baseline while native/WASI passthrough parity still applies. The landed
requirement and its scenarios are not modified (landed bytes unchanged).

## Lint proposal (rc-41p3f.1 follow-up; NOT implemented here)

Adopted by the new requirement, so proposed per mission item 6: `cargo xtask
lint-clock-seam`, starting with a two-crate allowlist (camel-processor,
camel-language-simple). Rejects `Instant::now`, `SystemTime::now`,
`tokio::time::{sleep,timeout}` uses outside `camel_api::clock` — matching clock
references and imported timer aliases (e.g. `use tokio::time::sleep;` then `sleep(...)`),
NOT bare `timeout(`/`sleep(` method names on builder types. Excludes comments, doc
comments, `#[cfg(test)]` regions and external test modules (`*_tests.rs`). Carries one
site-specific exception matching the delta: the cache staleness comparison against
`CacheEntry::expires_at` (camel-processor/src/cache_eip.rs:896). Documents unresolved
indirect calls (`.elapsed()` on non-clock types) as follow-up rather than
false positives.

## Affected crates / boundaries

- `camel-processor`: 27 operations + 8 type annotations + 2 new tests.
- `camel-language-simple`: 1 operation (`date.rs`).
- `camel-api`: consumed only; no change to `clock.rs`; its `CacheEntry` type motivates the
  one kept site.
- Layers touched: component exec (processor EIPs) and Languages — no Runtime/DSL/API
  surface change; native types identical.

## Gates

`cargo test -p camel-processor` · `cargo test -p camel-language-simple` ·
`cargo test -p camel-api` · `cargo clippy -p camel-processor -p camel-language-simple -p
camel-api --all-targets -- -D warnings` · `cargo fmt --check --all` ·
`cargo xtask lint-unwrap` · `cargo xtask lint-test-sleep` ·
`cargo xtask lint-context-citations` · `openspec validate clock-call-sites --type change`.
