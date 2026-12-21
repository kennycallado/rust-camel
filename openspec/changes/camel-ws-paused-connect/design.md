# Design: camel-ws-paused-connect

## Approach

All 9 `#[tokio::test(start_paused = true)]` tests in
`crates/components/camel-ws/src/client_consumer_tests.rs` move network
bring-up out of paused time:

1. Attribute becomes plain `#[tokio::test]` (real clock).
2. `consumer.start(ctx)` (real TCP connect + WS handshake against the loopback
   server) completes under real time; the post-start `Connected` assertion
   stays immediately after `start`.
3. `tokio::time::pause()` is inserted IMMEDIATELY after `start(..).await`
   returns — with NO `.await` between the return and the pause, and before any
   `Instant::now()` read or `step()`. Whether it sits before or after the
   synchronous `Connected` watch assertion is immaterial (that assertion does
   not await). Every deterministic virtual-time assertion then runs paused,
   exactly as before.
4. INVARIANT (anchor equality): `start()` spawns the frame loop
   (`client_consumer.rs:236`) and returns with no further `.await`; on a
   current-thread runtime the spawned task is first polled only when the test
   body yields. With the no-await rule above, the frame loop's inbound anchor
   (`last_inbound`, :468) and heartbeat `interval` (:473) arm UNDER the paused
   clock exactly at the pause instant, so the virtual anchor equals the test's
   `t0` with zero offset. This is what keeps the 30..=32-step window (1555),
   the 3.0–3.2s windows (1609) and the 0.9s/1s cadences (1980, 2027)
   bit-identical to before.
5. In the three tests that wait for a GATED reconnect handshake
   (1555, 1609, 1815), `tokio::time::resume()` is called straight after the
   loop `break` that observed `Reconnecting` (no `.await` between), before
   `release_handshake()` + the `Connected` wait — so the real handshake is
   never raced by auto-advance. `pause()` is re-entered if paused steps
   follow (1815 between its two reconnect phases). Pause/resume calls stay
   strictly alternating (panic contract).

### Tokio semantics (verified from vendored source 1.54.1)

- `#[tokio::test]` expands to `Builder::new_current_thread().enable_all()`
  (tokio-macros 2.7.2 `entry.rs:469–517`); `get_cfg` sets
  `enable_pause_time: true` unconditionally for CurrentThread
  (`runtime/builder.rs:1198`) → mid-test `Clock::pause()` is permitted
  (`time/clock.rs:322`; errors only outside a runtime or when already frozen).
- Dev-deps already carry `test-util` (`Cargo.toml:48`), which gates
  `pause`/`resume`.
- Paused auto-advance (the flake mechanism and the `step()` engine) behaves
  identically whether the clock started paused or was paused mid-test
  (`clock.rs` pause doc: auto-advance "once the runtime has no work to do").
- `resume()` (`clock.rs:180`) continues the virtual timeline in real time from
  the frozen value — timers armed while paused fire at (deadline − virtual
  now) in REAL time. The in-flight reconnect's 500 ms connect-timeout
  therefore gets a genuine 500 ms of real time; loopback handshakes take
  milliseconds. Re-`pause()` adds only the real elapsed since resume
  (`clock.rs:337`, `inner.base += elapsed`) — the timeline is continuous, so
  no virtual window shifts.
- `step()` (`client_consumer_tests.rs:1261`, a `sleep`) is untouched and works
  identically after a late pause.
- `resume()` panics if called while running; each test calls
  pause/resume strictly alternately (≤2 cycles), so the panic contract holds.

## Test audit (probe result)

All servers (`spawn_recording_server*` :1379/:1387/:1391, `spawn_silent_*`
:1305/:1363) are real loopback listeners; `client_cfg` arms
`connect_timeout = 500ms` (:211). Hazard classes: **C1** initial
`start()` connect under paused time (all 9 — note 1685 brings up TWICE, its
`start()` at :1707 sits inside the `for kind in ["ping","pong"]` loop);
**C2** gated reconnect handshake waited for while paused (3 tests); **C3**
step-phase loopback I/O settling under paused auto-advance (pre-existing,
out of scope — see Risks). No test asserts anything about connect
behavior itself under paused time — every timing assertion is a virtual
window driven purely by `step()` from an anchor taken after start (anchor
equality per Approach invariant 4).

| line | test | C1 | C2 | paused-connect assertion | fix |
|---|---|---|---|---|---|
| 1555 | idle_expiry_reconnects_from_connect_silence | ×1 | ×1 | none — 30..=32 virtual-step window | attr+pause; resume before release_handshake (no steps after) |
| 1609 | idle_fires_at_mark_despite_own_pings | ×1 | ×1 | none — 3.0–3.2s window from `t0` (:1631, taken before the sync Connected assert; pause goes between `start` returning and `t0`) | attr+pause before `t0`; resume before release_handshake |
| 1685 | control_frames_reset_idle_no_reconnect_no_exchanges | **×2** (per loop pass) | — | none | attr; `pause()` after each pass's Connected assert, `resume()` at the end of each pass (after `server.handle.abort()`) — strict alternation holds (2 cycles) |
| 1738 | idle_window_pauses_during_pending_delivery | ×1 | — | none | attr+pause |
| 1815 | idle_expiry_logs_warn_with_interval_and_redacted_url | ×1 | ×2 (idle-driven, close-driven) | none — log-capture assertions | attr+pause; resume→wait→re-pause; resume→wait→stop |
| 1939 | defaults_zero_idle_arms_no_timeout | ×1 | — | none | attr+pause |
| 1980 | heartbeat_sends_ping_at_interval_and_keeps_reading | ×1 | — | none — ping counts from real I/O records | attr+pause |
| 2027 | pending_delivery_skips_heartbeat_tick | ×1 | — | none — THE FLAKE (rc-h8ol3) | attr+pause |
| 2110 | defaults_zero_heartbeat_sends_no_ping | ×1 | — | none | attr+pause |

Scope note: `src/lib.rs` carries 4 more `start_paused` tests (3033, 3146,
3249, 5147) — outside this change; spot-check of :3033 shows only a
server-side bind plus manual `advance()`, no client-connect race.

Before/after timing structure per test: identical after the `Connected`
assertion — same `step()` cadence, same anchors, same windows. Only the
pre-assertion bring-up (and the 3 gated-handshake waits) moves to real time.
No absolute virtual-time assertion spans a pause/resume boundary.

C2 safety detail: the reconnect TCP connect attempt itself still STARTS under
paused time (inside the step that observes `Reconnecting`, frame loop
:399–411). That is safe because (a) one step is 100ms, well below the 500ms
`connect_timeout`, so the in-flight connect holds ≥400ms of virtual margin
while paused, and (b) `resume()` follows the observing `break` with no
`.await` in between, handing the remainder to real time.

Why not `spawn_blocking` (tokio's documented auto-advance inhibitor): the
consumer's connect is async (`tokio_tungstenite`); wrapping it would add
plumbing, and it would not cover the C2 reconnect waits. Late pause +
`resume()` is a per-test ~3-line change covering both hazards.

## Affected crates

- camel-component-ws: test module `client_consumer_tests.rs` only; production
  code (`client_consumer.rs`, lib) unchanged.

## Architecture boundaries

Components layer, test harness only. No Runtime / DSL / Services / Languages /
Functions surface. `#[path]`-included `cfg(test)` module; no public API change.

## Spec impact → skip_specs

Canon checks performed:

- `openspec/specs/ws-component/spec.md:320–355` — heartbeat/idle scenarios
  pin BEHAVIOR observed via paused-time advancement ("WHEN paused time
  advances past the heartbeat interval"). The fix keeps every such assertion
  paused-time-driven; only bring-up leaves the paused window. All scenarios
  remain satisfied unchanged.
- `openspec/specs/test-determinism/spec.md` — purpose line pins paused time,
  event-driven settling, real loopback servers; the only concrete requirement
  targets camel-test controlbus (different crate). All three properties are
  preserved by this change.

No requirement or scenario moves → `skip_specs: true` (recorded in
`.openspec.yaml`).

## Risks

- **C3 (residual, pre-existing, OUT OF SCOPE):** step-phase loopback I/O
  still settles under paused auto-advance — the frame deliveries at 1738
  :1756, 2027 :2049/:2056, 1980 :1996, the 1685 outbox frames, and the 1815
  polite Close. This hazard predates the change and fails DIFFERENTLY
  (count/delivery assertions, never a connect timeout); this change neither
  widens nor shrinks it. Filed as bd **rc-4uxhl** linked
  `discovered-from:rc-h8ol3`; not a gate for this mission.
- Pause/resume call-order panic: mitigated by strict alternation (including
  1685's two loop passes and 1815's two cycles); a mistake fails the test
  loudly and immediately, never silently.
- Reconnect-under-paused residuals elsewhere in the file: the audit shows no
  other paused-time real-handshake waits among the 9; remaining
  `timeout(...)` waits resolve via event-driven delivery (C3 class), unchanged.
