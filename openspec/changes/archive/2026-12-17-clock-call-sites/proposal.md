# Proposal: clock-call-sites

## Why

Part 1 (rc-41p3f.1, archive `2026-12-15-api-clock-seam`) landed `camel_api::clock` — a
target-neutral seam (`now`, `wall_now`, `sleep`, `timeout`) that is std/tokio on native and
WASI and substitutes a JS backend on `wasm32-unknown-unknown`. No production call site was
rewired: the EIP processors still call `std::time::Instant::now`, `std::time::SystemTime::now`,
and `tokio::time::{sleep, timeout}` directly, so a JS-target build of the processors would
panic at `Instant::now` or hang without a tokio time driver. The seam's second promise —
time-dependent EIPs testable without wall-clock sleeps — is also unproven at the call sites.
bd: **rc-ydjug** (p2), part 2 of rc-41p3f.1.

## What Changes

- Rewire every production time call site in `camel-processor` (27 operations: delay,
  throttle, circuit breaker incl. open-duration expiry, resequencer, aggregator,
  error-handler redelivery backoff, multicast branch timeout, wire-tap drain,
  dynamic-router iteration budget, idempotent-consumer clock binding) and
  `camel-language-simple` (`date:` wall clock) onto `camel_api::clock`, with private
  `Instant` fields/sigs moving to the type-identical `clock::Instant`. One site is kept on
  `std` with a recorded reason (cache EIP staleness: the compared `CacheEntry::expires_at`
  is stored as platform `SystemTime`; a seam comparison would not compile on the JS
  target).
- No behaviour change: on native the seam is a `std`/`tokio` re-export, so each swap is
  type- and semantics-identical.
- Add one determinism proof per gated EIP (delayer, throttler): `#[tokio::test(start_paused
  = true)]` proving timer gating — first poll `Pending` with the timer armed, then the
  delayer completes under the runtime's paused auto-advance with virtual elapsed ≥ 500 ms,
  and the throttler completes after a deterministic fixture refill injection with virtual
  elapsed ≥ the recorded armed wait; no wall-clock-ceiling claims.
- Add one ADD-only requirement to the `host-capability-contracts` spec: production
  execution paths read time through the seam; tests are exempt. The landed part-1
  requirement and its scenarios are not touched.
- Out of scope (audited, parked for follow-up): camel-core, camel-component-api and
  camel-api-internal time call sites; `interval`/`sleep_until`/`timeout_at` seam extensions;
  the xtask audit lint is proposed in design.md, not implemented.

## Acceptance criteria

- All 27 production operations in camel-processor plus the Simple-`date:` site call
  `camel_api::clock` free functions; the one kept site (cache EIP staleness) is recorded
  with its type-consistency reason; test code is untouched.
- Existing delay/throttle/circuit-breaker/dynamic-router/Simple-`date:` tests stay green
  unchanged (native passthrough is behaviour-identical).
- At least two new paused-time tests drive delayer and throttler without wall-clock sleeps.
- Gates: `cargo test -p camel-processor`, `-p camel-language-simple`, `-p camel-api`,
  clippy on the three crates with `-D warnings`, `cargo fmt --check --all`,
  `lint-unwrap`, `lint-test-sleep`, `lint-context-citations`, and
  `openspec validate clock-call-sites --type change` all pass.

## Risk budget

Behaviour risk is near zero (re-export swap); the real risks are import churn in files whose
test modules share file-level imports, and a stale rationale sentence in the landed part-1
scenario ("those sites still call the platform APIs directly") which this order forbids
editing — the delta states it describes the pre-adoption baseline and the landed bytes stay
unchanged; a follow-up edits it when the owner permits.
