# Design: camel-ws-paused-step-io

## Probe (done, conclusions here)

**Mechanism.** Under `tokio::time::pause()`, when every task parks, tokio
auto-advances virtual time to the earliest timer. `step(d)` (test file :1261)
is a virtual sleep — the file's own doc says it is NOT an I/O-completion
guarantee. Server→client frames cross real loopback I/O in two real-clock
stages: (1) the server task dequeues `outbox` and `ws.send(frame).await`
(write+flush), (2) the client's kernel buffer makes its read ready via
epoll. `server.outbox.send(...)` only queues stage 1; the test's next `step()`
can auto-advance virtual time across an assertion window (idle 3s mark,
heartbeat marks) before both stages land. Slow machine ⇒ real latency grows ⇒
count/delivery assertion failures (C3 shape).

**Deterministic gate (fix class).** Server-side **write-completion ack**:
the server task resolves a `tokio::sync::oneshot` after `ws.send(frame)`
completes; the test awaits the ack in REAL time around `tokio::time::resume()`
(the 795 pattern). Once the frame is kernel-buffered server→client with
`set_nodelay(true)` (kills delayed-ACK segment stalls — the existing
`spawn_recording_server_nodelay` doc at :1384 states exactly this), client
read-readiness no longer depends on virtual time: the frame loop consumes
buffered frames on the next runtime turn.

**Precise guarantee (expert fix 1).** The race is CLOSED only where the gate
is a client-consumption event awaited on the real clock — rows 1
(`rx.recv()` drain pre-pause), 3-f3 and 6 (the existing
`timeout(5s, rx.recv())` stays resumed and is itself the consumption
witness), and 4 (the server observes the client's reaction to the Close).
For rows 2, 3-f1/f2 and 5 no client-side event is observable for a control
frame / a parked delivery, so the write-ack gate NARROWS the race from
"Nagle/delayed-ACK stalls + server-task scheduling vs virtual auto-advance"
down to the kernel's loopback handoff (bytes in the send buffer ⇒ peer
readable within one real reactor turn on loopback; readiness can in
principle be deferred to ksoftirqd under load). The 20x stress run is Linux
evidence only — it cannot prove the macOS claim; it just makes the residual
window negligibly small and deterministic in real time.

**`deliver` contract (expert fix 2).** `RecordingServer::deliver` is NEVER
awaited while the clock is paused: a parked await lets auto-advance jump
straight to the idle/heartbeat timer. Every call site brackets it with the
795 shape — explicit `tokio::time::resume()` before, bounded real-time
`tokio::time::timeout(...)` around the await with an `expect` message,
explicit `tokio::time::pause()` after — and rows 3, 5 and 6 say so
explicitly in their gate cells below. Where no paused assertion follows
(rows 3-f3, 6) the clock stays RESUMED (expert fix 3).

**Resume-window clock slack (expert fix 5).** Real time spent inside each
`resume()` window moves the tokio clock too — no assertion may assume that
time is zero. Slack per row (virtual budget between the resume window and
the next assertion-relevant timer): row 2 — 1s (2s step vs 3s idle, per
iteration); row 3 — 3s (idle re-arms only at Connected/delivery completion;
f1/f2 windows are ms-scale against a 3s idle); row 4 — 3s (idle re-armed at
reconnect Connected; the phase-2 window is ms-scale); row 5 — 0.1s to the
1s heartbeat mark, covered by the `pings_before_park` snapshot (:2083);
row 6 — none that matters (assertions precede the window; the tail runs
resumed). Row 1's drain runs BEFORE `pause()` entirely (no paused clock
exists yet).

**Facility (test-file-internal).**

- `RecordingServer` gains a gated-delivery channel
  `(Message, oneshot::Sender<()>)` + `async fn deliver(&self, Message)` =
  queue + await ack; the server task's select gains one arm: write, then
  ack. The `outbox` field/arm is REMOVED once the last ungated send
  converts (plan-review finding: zero ungated sends remain after rows
  2/3/5/6 — keeping it would trip `dead_code` under clippy `-D warnings`).
- `SilentServer::send_close_on_command` returns the ack `oneshot::Receiver`
  (single caller, :1866); the server arm acks after `ws.send(Close)`.
- `oneshot` is already the in-file pattern (:827). No new imports beyond
  existing paths; no production code; no `#[ignore]`.

## C3 site audit (line numbers as of this change's base)

| # | Test (line) | Implicit real-I/O wait | Race on slow machine | Gate chosen |
|---|---|---|---|---|
| 1 | `idle_fires_at_mark_despite_own_pings` (:1612, cited ~:1996) | client consumes inbound `hello` (written during `start()`); consumption resets the idle anchor | a mid-window read at virtual t pushes idle past the 3.0–3.2s asserted window → `expect("idle must fire by 3.2s")` fails | bind `mut rx`; real-clock `timeout(5s, rx.recv())` after Connected, BEFORE `pause()`; virtual timeline and `t0` untouched |
| 2 | `control_frames_reset_idle_no_reconnect_no_exchanges` (:1690, outbox :1735) | next `step(2s)` must deliver the previous control frame so the client read resets the idle anchor before virtual time crosses 3s | 2 missed resets = 4s > 3s → idle fires → per-step state-change assert fails | nodelay server; after the asserts, per iteration: `resume()` → bounded real-time gated `deliver(frame)` → `pause()` (NARROWED residual: kernel loopback handoff — no client-side event exists for a consumed control frame) |
| 3 | `idle_window_pauses_during_pending_delivery` (:1745, f1/f2 :1761–1763, f3 :1808) | `step(500)` must read f1 (queued) AND f2 (read+parked ⇒ idle disarmed) before the window asserts; f3 await races the idle re-arm (3s virtual from f2 completion) | `rx.len()==1` fails; or idle fires before slow f3 → Reconnecting → `timeout(5s)` fails | nodelay server; f1/f2: `resume()` → bounded real-time gated `deliver` ×2 → `pause()` (explicit 795 bracket; f2 parked is established on the step's first turn — NARROWED residual, no client event proves "parked", `InFlightGauge` only signals idle at `in_flight.rs:68`); f3: gated `deliver` under `resume()`, then NO re-pause — the existing `timeout(5s, rx.recv())` stays on the real clock as the client-consumption witness (no paused assertion follows it) |
| 4 | `idle_expiry_logs_warn_with_interval_and_redacted_url` (:1823, polite Close :1866) | client must READ the polite Close before virtual idle (3s re-arm) fires | idle fires first → second idle WARN → `idle_warns.len()==1` fails | CLOSED gate: acked close — `send_close_on_command` returns a `Receiver`; the server arm sends the Close, then awaits the CLIENT'S REACTION on that connection (its Close echo, or EOF when it drops the socket) under a bounded real-time wait before acking (expert fix 4). Test: `resume()` → bounded await of the ack → re-`pause()` → step loop. If the client gives neither echo nor EOF within the bound, the ack still resolves (write-ack fallback) and that residual is recorded here. Phase 1 already 795-gated |
| 5 | `pending_delivery_skips_heartbeat_tick` (:2041, outbox :2067–2068) | `step(400)` must accept t1 (queued) and t2 (parked) so the tick arm is gated before the 2×1s steps | ungated tick fires extra pings → `ping_count` static assert fails | nodelay server; `resume()` → bounded real-time gated `deliver(t1)`,`deliver(t2)` (explicit 795 bracket) → `pause()` (NARROWED residual for the parked t2 — same no-client-event limit as row 3); keep `step(400)` so the virtual timeline (0.9s total, pre-first-mark) is unchanged; `pings_before_park` snapshot normalizes the first tick |
| 6 | `heartbeat_sends_ping_at_interval_and_keeps_reading` (:1993, outbox :2026 — the cited "neighbour") | `timeout(5s, rx.recv())` for `after-ping` must beat a real write+read under auto-advance | pathological slowness burns the 5s virtual timeout → FAIL | nodelay server; gated `deliver(after-ping)` under `resume()`, then NO re-pause — the existing `timeout(5s, rx.recv())` stays on the real clock as the client-consumption witness (no paused assertion follows); ping-count asserts precede it and are unaffected |

Why 6 (mission cited 5): the mission's `1980 (~:1996)` citation points at
`idle_fires_at_mark_despite_own_pings` **/neighbour** — the neighbour is
`heartbeat_sends_ping_at_interval_and_keeps_reading`, whose `after-ping`
delivery has the same C3 race (audited in row 6). All other paused tests in
the file either deliver no frames (`defaults_zero_*`, `idle_expiry_
reconnects_from_connect_silence` — 795-gated shape) or already gate I/O.

## Approach

1. Add the gated-delivery facility (`RecordingServer::deliver`, acked close)
   and swap rows 2/3/5/6 to `spawn_recording_server_nodelay`.
2. Apply the per-row gate edits; keep every test name, every existing
   assertion, and the 795 late-pause/resume shapes byte-identical.
3. Verify: full lib suite (201 baseline), lane suite, 20x stress loop over
   each touched test, clippy/fmt, workspace gates.

## Affected crates

- `camel-component-ws`: `src/client_consumer_tests.rs` only (test file).

## Architecture boundaries

Components layer only; test-only file. No Runtime/DSL/API surface touched;
spec canon (`openspec/specs/ws-component`) describes the paused-time
behavior the unchanged assertions already pin — no delta (`skip_specs: true`
with reason in `.openspec.yaml`).

## Alternatives considered

- **Client-side acceptance barriers** (poll `rx.len()`/`gauge.total()` under
  resume): needs an `InFlightGauge` in tests that lack one and still polls;
  the write-ack gate is uniform, cheaper, and provably sufficient via the
  reactor-turn argument.
- **Hot `yield_now()` spin to freeze auto-advance**: burns CPU, non-idiomatic,
  hard to review.
- **Resume real time for whole tests**: abandons the paused-time assertions
  (heartbeat/idle windows, ping counts) — forbidden by the mission.
- **`records`-length barrier for control frames**: `records` only observes
  client→server frames; control-frame gates must be server-side.
