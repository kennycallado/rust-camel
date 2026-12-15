# Design: api-clock-seam

## Approach

Port the Workers-spike clock module (version of record: spike commit `05ad40439`, the
branch tip of `spike/cf-workers-p3`) into `camel-api`, add the two clock-reading free
functions the bd design names, wire `lib.rs`, extend the manifest, and document the
contract. No call site changes.

The module surface (free functions + one cfg-selected backend, no `Clock` trait):

```rust
pub fn now() -> clock::Instant;          // monotonic; std on native/WASI, web-time on JS
pub fn wall_now() -> clock::SystemTime;  // wall; std on native/WASI, web-time on JS
sleep(duration: Duration);                                  // timer (JS impl; tokio on native)
timeout<F: Future>(d: Duration, f: F) -> Result<F::Output, clock::Elapsed>; // deadline
// re-exports: Instant, SystemTime, UNIX_EPOCH, Elapsed
```

On native the `sleep`/`timeout`/`Elapsed` names are `pub use` re-exports of Tokio's own
items, not new `async fn` wrappers — the block above describes their contract, not new
code. `now`/`wall_now` are the only new functions on native.

- Native and WASI (`cfg(not(all(target_arch = "wasm32", target_os = "unknown")))`):
  `now`/`wall_now` are one-line wrappers over `std` (`Instant::now`/`SystemTime::now`);
  `sleep`/`timeout`/`Elapsed`/`Instant`/`SystemTime`/`UNIX_EPOCH` are `pub use` re-exports
  of `std` and `tokio::time`. Behaviour is byte-identical to calling the platform APIs —
  this is the passthrough guarantee.
- JS (`cfg(all(target_arch = "wasm32", target_os = "unknown"))` only): `web-time` for the
  clocks; `sleep` runs `gloo_timers::future::sleep` (plain `setTimeout`, NOT clock
  arithmetic) in a `wasm_bindgen_futures::spawn_local` task bridged by a
  `futures::channel::oneshot` so the public future stays `Send` and drop-cancels via the
  receiver; `timeout` polls the future first, then the timer. Durations are split by a
  `timer_chunks` iterator at `i32::MAX` ms (`setTimeout` takes a signed 32-bit ms count and
  fires immediately for larger values); sub-millisecond remainders round up (truncation
  would make short sleeps return at once); zero durations return immediately.

### Port deviations from the spike (what changed and why)

1. **Base lineage.** `06b7c0532` (the lock-edge commit named in the order) sits on an older
   rewritten lineage (`backup/p3-before-fold`): its `clock.rs` is 76 lines, gates the JS
   backend with the broad `cfg(target_arch = "wasm32")` (WASI included), and predates
   chunking. The branch tip `05ad40439` ("JS clock backend only on wasm32-unknown-unknown")
   is the narrow-gated, chunked, 183-line version of record. Everything is ported from
   `05ad40439`; nothing is taken from the old lineage.
2. **`now()`/`wall_now()` added.** The spike only re-exported the `Instant`/`SystemTime`
   types; the bd design names `now`, `wall_now`, `sleep`, `timeout` as the minimal surface.
   Two cfg-selected one-line functions close that gap so callers never name a backend type
   constructor.
3. **Manifest target block.** `main` already carries the narrow cfg block (getrandom/uuid,
   landed by A2 rc-kbu4x.2). The three JS crates (`web-time = "1"`,
   `gloo-timers = { version = "0.3", features = ["futures"] }`,
   `wasm-bindgen-futures = "0.4"`) are appended to that existing block with the spike's
   comment. Main's `getrandom`/`uuid` lines are untouched, and the spike's obsolete tokio
   `macros` feature bump is NOT ported (main uses dev-deps + `test-support` per ADR-0055).
4. **Root re-exports.** `lib.rs` gains `pub mod clock;` (alphabetical, after
   `claim_check`) plus `pub use clock::{Elapsed, now, sleep, timeout, wall_now};`. The
   types `Instant`/`SystemTime`/`UNIX_EPOCH` stay under `clock::` so the crate root does
   not start shadowing `std` prelude names.
5. **Tests (regression-detecting, deterministic, probe-derived).** The spike's five
   `timer_chunks` tests port unchanged (zero → no chunks; short → one chunk incl. exact
   `MAX_TIMER_CHUNK`; MAX*3+7 ms → lossless split; sub-ms rounding 400 µs → 1 ms and
   2.3 ms → 3 ms; `Duration::MAX` → bounded prefix). Added native tests use the seam itself
   (so `lint-test-sleep` never sees a locally-bound `tokio::time::sleep`) and Tokio paused
   time via the probe-verified patterns (`test-util` added to camel-api's dev-dependency
   tokio features; test-only manifest change):
   - zero-duration sleep completes without waiting (`start_paused`);
   - timeout precedence per probe P2: first poll with the input pending, input made ready,
     `advance` past the deadline, decisive poll with both ready → `Ok` (deadline-first
     regression would be `Err`);
   - drop-cancellation per probe P3: `Box::pin` a sleep-and-signal future, poll to
     `Pending`, drop, `advance` past the deadline → its receiver yields no value
     (`Closed`), while an undropped positive control yields its value — the harness
     demonstrably observes expiry;
   - an explicit `i32::MAX ms + 400 µs` chunk assertion: `[i32::MAX ms, 1 ms]` (the
     boundary oracle's rounded-up-sum case);
   - native round trips of `now`/`wall_now`/`sleep`/`timeout`.
   The JS backend's real `clearTimeout` cancellation cannot be tested natively and stays
   UNVERIFIED (REPORT-PHASE-3 §6/§13).

### Probes (run once, by this mission, in design)

Probe crate `/home/shared/tmp/api-clock-seam/probe` (tokio 1.54.1, `start_paused`), four
probes, all pass (2026-12-15):

- **P1** — `timeout(Duration::ZERO, ready)` direct await returns `Ok`. Deterministic
  contract check, but NOT an order proof: a deadline-first implementation would also
  return `Ok`, because a zero-duration timer is not ready on its first poll under paused
  time.
- **P2** — the order-revealing pattern: poll the `timeout` once with the future input
  pending (timer registers), make the input ready, `advance` past the deadline, decisive
  poll with both sides ready → `Ok`. A deadline-first regression would return
  `Err(Elapsed)` here. This is the deterministic distinguishing test.
- **P3** — cancellation probe with positive control: two identical sleep-and-signal
  futures; the negative control must be held in a `Box::pin` and dropped after one
  `Pending` poll — `tokio::pin!` + `drop` drops only the `Pin<&mut>` wrapper, leaving the
  future and its sender alive (observed: receiver read `Empty`, no drop happened). With a
  real drop, after `advance` the positive control's receiver yields the value and the
  dropped control's receiver yields `Err(TryRecvError::Closed)` (no value delivered).
  `advance` makes expiry observable on the next poll with no extra yield.
- **P4** — a `sleep` future polled to `Pending`, then `advance(deadline)`, then polled
  again: fires on that poll, no intervening yield needed.

These conclusions replace guesses in the test plan; the mission tests use exactly these
patterns. The spike observations remain the JS-host evidence of record and are NOT
verification of this port: `wasmtimer` re-checked `performance.now()`, which Workers
advance only on I/O, so a 300 ms timeout never fired while a subrequest was pending — a
runtime failure, fixed by plain `setTimeout` (commit `7107038ff`,
`evidence/phase2/exec-primitives.md`). REPORT-PHASE-3 §6/§13: zero-duration and timeout
parity were NOT probed in a real JS host → UNVERIFIED, restated in rustdoc and the spec
delta. Native verification of this port happens in STAGE 3/4 (planned, not complete at
design time).

## Affected crates

- `camel-api`: new `src/clock.rs`, `src/lib.rs` wiring, manifest target-cfg deps, and
  dev-dependency tokio gains the `test-util` feature (paused-time tests; test-only).
- Workspace: `Cargo.lock` edges for `web-time`/`gloo-timers`/`wasm-bindgen-futures` under
  camel-api (the packages already exist in the lock via other wasm crates).
- No other crate changes. Existing behaviour unchanged everywhere (port-only mission).

## Architecture boundaries

API-layer only (`camel-api` = contracts/types). No Runtime (camel-core), Component, DSL,
Language, or Service code moves; the follow-up adopter mission owns those call sites.
`CONTEXT-MAP.md` domain terms: this is a *port* — the *host capability* vocabulary
(`MonotonicClock`, `WallClock`, `AsyncSleep`) already lives in `camel-api`; the seam is the
portable accessor for those capabilities.

## Spec disposition

The `host-capability-contracts` capability owns the time contract: it already names
`MonotonicClock`, `WallClock`, `AsyncSleep` as host capabilities. ADD-only delta there:
the seam requirement (surface + gating + duration semantics + documented frozen-clock
caveat). No other capability claims time (`test-determinism` governs test time control,
not the production time API). `skip_specs` stays false.

## Alternatives considered

- `Clock` trait — rejected: bd non-goal ("unless a concrete requirement appears"); free
  functions + cfg keep the seam zero-cost on native.
- Sleep via clock arithmetic (`wasmtimer`-style) — rejected by spike probe: frozen clocks
  on CPU-only JS hosts never fire the timer.
- Broad `cfg(target_arch = "wasm32")` dep gate (old lineage) — rejected: would pull JS
  crates into WASI builds, which keep std/Tokio.
- Porting later with the adopter rewiring in one change — rejected: mission order lands the
  port alone so the port and its adopters review separately.

## Call-site audit (no rewiring in this change — follow-up mission's brief)

Core route-path sites found on `main` (file:line at `606bbd2c9`, excluding `#[cfg(test)]`
and tests); each maps to the free function it should call:

| Site | Current | Should call |
| --- | --- | --- |
| `crates/camel-processor/src/delayer.rs:51` | `tokio::time::sleep` | `clock::sleep` |
| `crates/camel-processor/src/throttler.rs:27` | `Instant::now` | `clock::now` |
| `crates/camel-processor/src/throttler.rs:142` | `tokio::time::sleep` | `clock::sleep` |
| `crates/camel-processor/src/circuit_breaker.rs:353,380,612,638` | `Instant::now` | `clock::now` |
| `crates/camel-processor/src/dynamic_router.rs:48` | `Instant::now` | `clock::now` |
| `crates/camel-processor/src/error_handler.rs:446,890` | `tokio::time::sleep` | `clock::sleep` |
| `crates/camel-processor/src/multicast_segment.rs:219` | `tokio::time::timeout` | `clock::timeout` |
| `crates/languages/camel-language-simple/src/date.rs:222` | `SystemTime::now` | `clock::wall_now` |
| `crates/camel-processor/src/aggregator.rs:219,226,236` | `Instant::now` | `clock::now` |
| `crates/camel-processor/src/aggregator.rs:695,1192` | `tokio::time::sleep` | `clock::sleep` |
| `crates/camel-processor/src/wire_tap.rs:239` | `tokio::time::timeout` | `clock::timeout` |
| `crates/camel-processor/src/resequencer/batch.rs:302`, `stream.rs:206` | `tokio::time::sleep` | `clock::sleep` |

Secondary/background sites (exception candidates, decide per site in the follow-up):
lifecycle shutdown/grace paths (`camel-core/src/lifecycle/adapters/*`), health interval
(`context_builder.rs:71`), cache expiry sweeps (`cache/{memory,disk_offload,redb}.rs`),
idempotent repositories (`Instant::now`-as-value injection points — already clock-seamed by
closure, keep), tracer spans (`shared/observability/adapters/tracer.rs`), restart backoff
(`controller_actor.rs:457,462`), `network_retry.rs:41`, `template_reload.rs:225`,
`transacted_segment.rs` (tokio `Instant` deadline arithmetic — needs a seam decision:
`clock::now` returns std `Instant` on native but the block uses `tokio::time::Instant`),
`platform.rs:115`, `function_step.rs:54`. Test-support files (`test_support*`, `_tests`)
are out of scope by definition. Full 119-line raw grep is preserved in the mission park
report.

## Wasm compile proof

`cargo tree --locked --offline --target` resolves a target's dependency graph WITHOUT the
target being installed (verified: exit 0 for both wasm targets on the pre-port worktree).
Post-port graph checks are therefore REQUIRED evidence and runnable here:

- `cargo tree --locked --offline -p camel-api --target wasm32-wasip2` → none of
  `web-time`/`gloo-timers`/`wasm-bindgen-futures` (WASI keeps std/tokio);
- `cargo tree --locked --offline -p camel-api --target wasm32-unknown-unknown` → all three
  present (the JS backend is selected for that target);
- the native host graph → none of the three.

What stays deferred: the **compile check** `cargo check -p camel-api --target
wasm32-unknown-unknown` needs the target installed and has no configured lane (no local
wasm target; ADR-0054's CI job builds `wasm32-wasip2` guest fixtures only, which do not
resolve camel-api's graph) — deferred to the portability epic's kernel check (A4,
rc-kbu4x.4) or a locally installed target, recorded as such in the park report. JS runtime
verification (setTimeout firing, clearTimeout cancellation, zero-duration/timeout parity,
performance.now monotonicity) stays UNVERIFIED. Structural guarantee behind the graph
result: the three JS deps live only in the `target_os = "unknown"` cfg manifest section;
`timer_chunks` and the module tests compile and run natively (`#[cfg(any(test,
wasm-unknown))]` gate on the chunk helper).
