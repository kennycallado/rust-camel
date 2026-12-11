# Tasks: ws-client-liveness

All tasks touch only `crates/components/camel-ws`. Environment for every
task: worktree `/home/shared/rust-camel-worktrees/ws-client-liveness`,
`CARGO_TARGET_DIR=/home/shared/tmp/ws-client-liveness/target`,
`TMPDIR=/home/shared/tmp`. Blessed spec:
`openspec/changes/ws-client-liveness/specs/ws-component/spec.md`; design
decisions (anchored idle deadline, tick-arm gating, client-only
validation) are in `openspec/changes/ws-client-liveness/design.md`.

**Paused-clock test protocol (Tasks 1.2 and 1.3; probed on tokio 1.54.1
against real loopback sockets).**
- Step with the test-module helper `async fn step(d: Duration)` — a
  paused-clock `tokio::time::sleep(d)` (mock timer, no wall clock) —
  and call `step(d).await` from test bodies. Never `tokio::time::advance`:
  it bumps the clock at once, shifts the `last_inbound` seed by the first
  bump (the frame loop seeds it at its first poll), and returns before the
  peer has recorded a frame the client just wrote. Never a direct
  `tokio::time::sleep` in a test body either: `cargo xtask lint-test-sleep`
  counts each unmarked direct call against the monotone ceiling in
  `scripts/xtask/ratchet-test-sleep.max`. Under auto-advance a `sleep`
  returns only at an I/O-quiescent park, so `step` is a CLOCK-AND-SETTLE
  helper, NOT a guarantee that a specific I/O event (a reconnect
  publication) has happened — transient watch publications are observed
  via handshake gates, not by hoping a snapshot lands in the window.
- Timer resolution is 1 ms and deadlines round up: a deadline at mark M
  is observable only once the clock has reached M + 1 ms. With 100 ms
  steps that is step M/100ms + 1 (a 3 s mark: step 31). Assert the
  negative strictly before the mark and the positive no later than one
  step after it.
- Observe connection state with `watch::Receiver::changed().await`, or
  `borrow_and_update()` after a step — never a bare `borrow()`.
  TRANSIENT publications (`Reconnecting` may be published and replaced by
  `Connected` between two steps — `watch` coalesces,
  client_consumer.rs:360-376) are made OBSERVABLE by gating each
  reconnect HANDSHAKE on a test-controlled permit (oneshot gate, the
  existing `spawn_gated_reconnect_server` pattern at
  client_consumer_tests.rs:819-854): no handshake completes, so no
  `Connected` can publish, until the test releases the permit. The
  silent servers below grow such a gate; each expiry test observes
  `Reconnecting` while gated, releases the permit BEFORE the 500 ms
  connect timeout can fire, then awaits `Connected`.
- Bound every wait with
  `tokio::time::timeout(Duration::from_secs(5), ..)` (the
  `lint-unbounded-wait` discipline): under paused time it is a mock
  timer that fires by auto-advance, so a wrong implementation fails
  without a wall-clock sleep.


## camel-component-ws

### Task 1.1: Client-only liveness validation in config parsing

**Files:**
- `crates/components/camel-ws/src/config.rs` (modified)

**Steps:**
1. Add a private helper at module scope in `config.rs`:
   `fn validate_liveness(heartbeat: Duration, idle: Duration) -> Result<(), CamelError>`
   returning `Err(CamelError::InvalidUri(msg))` when `idle > Duration::ZERO`
   and `heartbeat >= idle`, with a message naming both parameters in both
   spellings and their values, e.g.:
   `idleTimeoutMs (idle_timeout_ms) 30000 must be greater than heartbeatIntervalMs (heartbeat_interval_ms) 90000 when both are set`.
2. Call it at the END of `WsEndpointConfig::from_uri` (after the
   `consume_as_client` param is parsed at config.rs:433-440 and the two
   knob params at :441-456), gated:
   `if cfg.consume_as_client { validate_liveness(cfg.heartbeat_interval, cfg.idle_timeout)?; }`.
   Server-mode parses (no `consumeAsClient=true`) are NOT subject to the
   rejection.
3. Call it at the end of `WsConfig::build_endpoint_config` (after the
   component-level overrides at config.rs:276-281 assign the final
   `heartbeat_interval`/`idle_timeout`), gated the same way on the final
   `cfg.consume_as_client`. This covers the declarative path
   (`create_endpoint` → `build_endpoint_config`, lib.rs:1389/:1447) and
   TOML override combinations.
4. Add the unit tests below in `config.rs`'s existing `#[cfg(test)]`
   module (same style as `test_from_uri_rejects_invalid_heartbeat_interval_numeric`).

**Tests:** (executable spec)
- `from_uri_rejects_idle_not_greater_than_heartbeat`: setup none → parse
  `ws://127.0.0.1:9001/c?consumeAsClient=true&heartbeatIntervalMs=90000&idleTimeoutMs=30000`
  → assert `is_err()` and the message contains `idleTimeoutMs`,
  `heartbeatIntervalMs`.
- `from_uri_rejects_idle_equal_heartbeat`: → parse
  `ws://127.0.0.1:9001/c?consumeAsClient=true&heartbeatIntervalMs=30000&idleTimeoutMs=30000`
  → assert `is_err()` naming both parameters.
- `from_uri_accepts_idle_greater_than_heartbeat`: → parse
  `ws://127.0.0.1:9001/c?consumeAsClient=true&heartbeatIntervalMs=30000&idleTimeoutMs=90000`
  → assert Ok and parsed `heartbeat_interval == 30000ms`,
  `idle_timeout == 90000ms`.
- `from_uri_accepts_heartbeat_alone`: → parse
  `ws://127.0.0.1:9001/c?consumeAsClient=true&heartbeatIntervalMs=30000`
  → assert Ok, `heartbeat_interval == 30000ms`, `idle_timeout == ZERO`.
- `from_uri_accepts_idle_alone`: → parse
  `ws://127.0.0.1:9001/c?consumeAsClient=true&idleTimeoutMs=90000` →
  assert Ok, `idle_timeout == 90000ms`, `heartbeat_interval == ZERO`.
- `from_uri_server_mode_combo_is_not_rejected`: → parse
  `ws://127.0.0.1:9001/c?heartbeatIntervalMs=90000&idleTimeoutMs=30000`
  (no `consumeAsClient`) → assert Ok (server configs are not gated).
  This test is the parse-time pin for the blessed scenario *server-side
  semantics unchanged*; the behavioural half is pinned by lib.rs
  remaining untouched (see acceptance).
- `build_endpoint_config_rejects_component_override_combo`: setup
  `WsConfig { heartbeat_interval_ms: Some(120000), ..Default::default() }`
  → `build_endpoint_config("ws://127.0.0.1:9001/c?consumeAsClient=true&idleTimeoutMs=90000")`
  → assert `is_err()` and the message contains `heartbeatIntervalMs`,
  `idleTimeoutMs`, `heartbeat_interval_ms`, and `idle_timeout_ms`
  (override path rejects after applying the component values; both
  spellings named).
- `build_endpoint_config_accepts_component_override_valid_combo`: setup
  `WsConfig { heartbeat_interval_ms: Some(30000), idle_timeout_ms: Some(90000), ..Default::default() }`
  → same URI without URI-level knobs → assert Ok with the component
  values applied.
- command: `cargo test -p camel-component-ws --lib config::`
- expected: before the implementation exists the three rejection tests
  fail (`from_uri_rejects_idle_not_greater_than_heartbeat`,
  `from_uri_rejects_idle_equal_heartbeat`,
  `build_endpoint_config_rejects_component_override_combo`) and the five
  acceptance tests pass (they pin the surface that must NOT change); all
  eight pass after.

**Acceptance:**
- `cargo test -p camel-component-ws --lib` exits 0.
- `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0
  (with `CARGO_TARGET_DIR` set).
- `cargo fmt --check` exits 0.
- No new `unwrap()` outside `#[cfg(test)]` (`cargo xtask lint-unwrap` clean).
- `git diff --name-only main...HEAD -- crates/components/camel-ws/src/lib.rs`
  is empty (server handler untouched — behavioural half of the
  *server-side semantics unchanged* pin).

- [x] 1.1

### Task 1.2: Idle deadline, SessionEnd, and the disconnect log split

**Files:**
- `crates/components/camel-ws/src/client_consumer.rs` (modified)
- `crates/components/camel-ws/src/client_consumer_tests.rs` (modified)

**Steps:**
1. Add a private enum in `client_consumer.rs`:
   `enum SessionEnd { Eof, StreamError, CloseFrame, IdleTimeout, Cancelled }`.
2. Add a private struct `struct LivenessConfig { idle: Duration }`
   (ONLY the idle field in this task — the `heartbeat` field is added AND
   first read in Task 1.3, so no field ever goes unread and `clippy -D
   warnings` stays green at every task boundary) and a field
   `liveness: LivenessConfig` on `FrameLoopDeps`; build it in
   `WsClientConsumer::start` from `inner.idle_timeout` (zero by default;
   no constant is needed — an unused one fails `clippy -D warnings`).
   Pass the whole `&FrameLoopDeps` into `receive_until_disconnect`
   instead of adding an eighth parameter to its current 7-argument
   signature (client_consumer.rs:408-416).
3. Change `receive_until_disconnect` to return
   `Result<SessionEnd, CamelError>`: the cancel arm does
   `stream.close(None).await; return Ok(SessionEnd::Cancelled)`; EOF →
   `Ok(SessionEnd::Eof)`; stream error (keep the existing per-frame
   `warn!` at client_consumer.rs:449-453 UNCHANGED) →
   `Ok(SessionEnd::StreamError)`; `Message::Close` →
   `Ok(SessionEnd::CloseFrame)`; the b′ dispatch failure stays
   `Err(CamelError::ChannelClosed)`.
4. Track `let mut last_inbound = tokio::time::Instant::now();` per
   connected session. In the select loop's frame arm, every
   `Some(Ok(frame))` (Text, Binary, Ping, Pong, Frame, Close) updates
   `last_inbound = tokio::time::Instant::now();` BEFORE the match (all
   frame kinds reset the clock; `continue` arms included).
5. Add the idle arm in the select loop, AFTER the frame arm and BEFORE
   the tick arm — full order under `biased;`: cancel → send → frame →
   idle → tick (frame-before-idle per design.md: a buffered inbound
   frame is proof of life and wins the tie against a just-expired
   deadline). Both frame and idle arms are gated `if to_send.is_none()`
   (idle arm additionally when armed), per design.md §Idle deadline:
   - when `liveness.idle > Duration::ZERO`: arm
     `let deadline = last_inbound.checked_add(liveness.idle);` — if
     `Some(d)`, race `tokio::time::sleep_until(d)` against the read; the
     sleep completing returns `Ok(SessionEnd::IdleTimeout)`. If `None`
     (overflow), arm nothing (rejection of the absurd value is bd
     rc-uccuh, out of scope).
   - when `liveness.idle == ZERO`: plain `stream.next()`, no timer.
   - While a delivery is pending the idle arm is not polled (gated arm);
     when the loop re-arms after a completed delivery, reset
     `last_inbound = tokio::time::Instant::now()` (pause semantics,
     design.md).
6. In `run_frame_loop`, branch on the returned `SessionEnd`:
   - `SessionEnd::IdleTimeout` →
     `tracing::warn!(idle = ?deps.liveness.idle, url = %redact_ws_url_for_log(&deps.plan.url), "WebSocket client consumer idle timeout: no frame of any kind within the idle window; reconnecting")`
     then the EXISTING reconnect block (unchanged).
   - `Cancelled` → existing `return Ok(())` behavior.
   - `Eof` / `StreamError` / `CloseFrame` → the EXISTING
     `tracing::info!("WebSocket client consumer disconnected; reconnecting")`
     (level and wording AND its existing `url = %redact_ws_url_for_log(...)`
     field, client_consumer.rs:356-359, unchanged) then the existing
     reconnect block.
   `Reconnecting` continues to be published exactly once per disconnect
   by the existing block — do not add a second publication site.
7. Add the test helpers in `client_consumer_tests.rs`:
   - `spawn_silent_server(bind)` — accepts any number of connections,
     completes the handshake, then parks WITHOUT reading or sending
     (non-reading peer so tungstenite cannot auto-Pong and reset the
     anchor; the existing `spawn_push_ws_server` at
     client_consumer_tests.rs:136 keeps reading and is NOT usable for
     idle tests). Each RECONNECT handshake is gated on a test-controlled
     oneshot permit (the `spawn_gated_reconnect_server` pattern at
     client_consumer_tests.rs:819-854) so `Reconnecting` is observable
     and no `Connected` publishes early; also provides
     `send_close_on_command()` — on command the CURRENT connection is
     closed POLITELY with `Message::Close(None)` from the server side
     (never a bare stream drop: tungstenite maps that to
     `ResetWithoutClosingHandshake`, which is a stream error, not an
     ordinary close). Returns the addr, join handle, the permit
     receiver, and the close-command sender.
   - `spawn_silent_after_frame_server(bind, frame)` — accepts any number
     of connections, sends the given frame on each after the handshake,
     then parks WITHOUT reading (accepts again, so the post-expiry
     reconnect succeeds); reconnect handshakes gated on the same kind of
     oneshot permit.
   - `spawn_recording_server(bind)` — accepts any number of connections;
     records every RECEIVED client message (kind + order) into an
     `Arc<Mutex<Vec<&'static str>>>` handle returned to the test; can
     push given frames on demand (test-seeded outbox drained by the
     server task); keeps reading (used where heartbeat is 0 or ordering
     is asserted — idle tests use the non-reading helpers above).
   - `client_cfg_liveness(port, heartbeat: Duration, idle: Duration)` —
     the existing `client_cfg` shape (client_consumer_tests.rs:205) plus
     the two liveness fields set.
   - Reuse the EXISTING `make_ctx_with_rx(token, route_id, capacity)`
     (client_consumer_tests.rs:453) for channel-capacity control — do
     not add a new ctx helper.
   - A WARN capture helper following the OnceLock-gated registry +
     `CollectingLayer` precedent at lib.rs:6223-6300 (define a small
     layer local to `client_consumer_tests.rs` per
     `docs/testing/tracing-capture-guards.md`, using that doc's
     canonical `ensure_global_tracing_default` guard); the guard must
     stay alive across time advances (the event is emitted from the
     spawned frame-loop task). Tests using it run on the default
     CURRENT-THREAD tokio flavor — never `flavor = "multi_thread"`
     (thread-local capture cannot see other threads; see the guards
     doc).
8. Add the tests below. All use
   `#[tokio::test(start_paused = true)]` (dev-deps already carry tokio
   `test-util`; NO manifest change).

**Tests:** (executable spec — all paused-time, assert via watch state /
channel contents, never wall-clock; steps follow the paused-clock
protocol in the header — a real loopback handshake, reconnects included,
completes without moving the mock clock, so the 500 ms `connect_timeout`
in `client_cfg` does not fire during reconnect phases)
- `idle_expiry_reconnects_from_connect_silence`: setup
  `spawn_silent_server`, runtime `Arc::new(CountingRuntime { metrics })`
  over `RecordingMetrics::new()` (existing `crate::test_doubles`), cfg
  `client_cfg_liveness(port, ZERO, 3s)`, start the consumer → step
  `step(100ms)` in a loop bounded at 40 steps until the watch shows
  `Reconnecting`, recording the first step → RELEASE the handshake
  permit (well within the 500 ms connect timeout) → wait (bounded, no
  further steps) for `Connected` → assert `Reconnecting` was first seen
  at step ≥ 30 and ≤ 32 (3.0–3.2 s, protocol), the watch then reached
  `Connected`, and `metrics.attempts.lock().unwrap().len() == 2`: the
  initial connect plus exactly ONE reconnect attempt (one fresh bounded
  sequence, not stacked). Existing policy `max_attempts: 2`,
  `initial_delay: 10ms` from `client_cfg`.
- `idle_fires_at_mark_despite_own_pings`: setup
  `spawn_silent_after_frame_server` (one text frame on connect, then
  silent + non-reading, reconnect-handshake gated), runtime as above,
  cfg heartbeat 1 s / idle 3 s (validates the `idle > heartbeat`
  anchored-deadline property — bd's 30000/90000 ratio) → start, `t0 =
  Instant::now()` → 29 × `step(100ms)` → assert state is still
  `Connected` (2.9 s of silence) → keep stepping `step(100ms)` until
  `Reconnecting` appears, bounded at silence elapsed 3.2 s → RELEASE the
  permit → wait (bounded, no further steps) for `Connected` → assert
  `Reconnecting` was first seen at silence elapsed ≥ 3.0 s and ≤ 3.2 s
  (own Pings did not extend the window; protocol) and
  `metrics.attempts.lock().unwrap().len() == 2`. The own-Ping half
  becomes load-bearing when Task 1.3 adds the tick arm; Task 1.3's
  `--lib` run re-verifies this test.
- `control_frames_reset_idle_no_reconnect_no_exchanges`: setup a server
  that sends only `Message::Ping` and `Message::Pong` ALTERNATELY (no
  data), one frame every 2 s (non-reading peer), cfg idle 3 s → consume
  the initial `Connected` → 10 × `step(2s)`, asserting after EACH step
  `assert!(!state_rx.has_changed().unwrap(), "...")` and that the route
  channel received zero exchanges → a 2 s alternating cadence means an
  implementation that resets the idle clock on only ONE of the two
  control kinds leaves a 4 s gap > the 3 s window and reconnects, so
  both must reset (state stays `Connected` throughout; the deadline and
  a peer frame may tie — the frame arm wins under `biased;`).
- `idle_window_pauses_during_pending_delivery`: setup cap-1 channel via
  `make_ctx_with_rx`, `spawn_recording_server`, cfg idle 3 s (heartbeat
  0) → push f1 and f2 in one batch, do NOT drain → `step(500ms)` to
  settle → assert `rx.len() == 1` (f1 fills the channel; f2 is the
  parked pending delivery) → 4 × `step(1s)` with the channel still
  full → assert state stayed `Connected` and `rx.len() == 1` → drain:
  `rx.recv()` == f1 then `rx.recv()` == f2 (blocked send completes,
  order preserved) → `step(100ms)` → assert state is still `Connected`
  (the idle window restarted at the drain; the accrued 4 s did not fire
  it) → the server pushes f3 → `rx.recv()` == f3 (connection intact).
- `idle_expiry_logs_warn_with_interval_and_redacted_url`: setup the WARN
  capture helper (records level, message and fields for INFO and more
  severe) + `spawn_silent_server`, cfg idle 3 s → step `step(100ms)` in
  a loop bounded at 40 steps until `Reconnecting` appears (observed
  while the idle-reconnect handshake is still gated) → RELEASE that
  permit (well within the 500 ms connect timeout) → wait (bounded, no
  further steps) for `Connected` → send `Message::Close(None)` via
  `send_close_on_command()` (a POLITE server-initiated close — the
  ordinary-disconnect contrast; a bare drop would surface as a stream
  error, not the ordinary close path) → step/observe until
  `Reconnecting` appears on the close-driven reconnect (observed while
  THAT handshake is gated) → RELEASE that permit → wait (bounded) for
  `Connected` → stop the consumer → assert: exactly one WARN event with
  the idle-timeout message, whose fields carry `idle=3s` and
  `url=ws://127.0.0.1:{port}/` (this URL carries no credentials by
  construction — `WsEndpointConfig` has no userinfo field; note that
  limitation in a test comment); no WARN with the disconnect message;
  exactly one INFO event `WebSocket client consumer disconnected;
  reconnecting` carrying its `url` field (the log split: only the
  idle-driven loss is WARN). Both reconnects in this test follow the
  same order: observe `Reconnecting` while gated → release that
  attempt's permit before the connect timeout → await `Connected`.
- `defaults_zero_idle_arms_no_timeout`: setup `spawn_silent_server`, cfg
  `client_cfg` as today (heartbeat 0 / idle 0) → 10 × `step(1s)` →
  assert state stays `Connected` (no idle arm was present).
- command: `cargo test -p camel-component-ws --lib client_consumer::tests`
- expected: before Task 1.2's implementation the three idle-expiry tests
  fail (no idle arm: no `Reconnecting`, no WARN) —
  `idle_expiry_reconnects_from_connect_silence`,
  `idle_fires_at_mark_despite_own_pings`,
  `idle_expiry_logs_warn_with_interval_and_redacted_url`; the three
  guard tests pass vacuously before and kill wrong idle arms after:
  `control_frames_reset_idle_no_reconnect_no_exchanges` (reconnect on
  control frames), `idle_window_pauses_during_pending_delivery` (idle
  firing during a pending delivery), `defaults_zero_idle_arms_no_timeout`
  (a default that arms a timeout). All pass after. The PRE-EXISTING
  client_consumer tests must stay green UNCHANGED — they pin the
  preserved behaviour this change must not disturb:
  `disconnect_reconnect_resumes_delivery` (client_consumer_tests.rs:889,
  MODIFIED scenario *disconnect then reconnect resumes delivery*),
  `reconnect_exhaustion_returns_err` (:969, scenario *policy exhaustion
  surfaces failure*), `ping_pong_transparent` (:570, control frames
  remain transparent), `backpressure_pauses_reads` (:653,
  delivery-pause contract).

**Acceptance:**
- `cargo test -p camel-component-ws --lib` exits 0 including all
  pre-existing tests, unmodified.
- `cargo clippy -p camel-component-ws --all-targets -- -D warnings`
  exits 0; `cargo fmt --check` exits 0.
- `grep -n "tracing::warn" crates/components/camel-ws/src/client_consumer.rs`
  shows exactly ONE added warn line vs pre-change (`git diff main...HEAD
  -- crates/components/camel-ws/src/client_consumer.rs | grep -c "^+.*tracing::warn"`
  == 1, and it is the idle-expiry site); the ordinary disconnect log
  remains `tracing::info!`.

- [x] 1.2

### Task 1.3: Heartbeat Ping tick arm

**Files:**
- `crates/components/camel-ws/src/client_consumer.rs` (modified)
- `crates/components/camel-ws/src/client_consumer_tests.rs` (modified)

**Steps:**
1. Extend `LivenessConfig` with `heartbeat: Duration` (added AND first
   read in THIS task — Task 1.2 introduced only `idle`, so no field is
   ever unread across task boundaries); `WsClientConsumer::start` builds
   it from `inner.heartbeat_interval`. In `receive_until_disconnect`,
   when `liveness.heartbeat > Duration::ZERO`, create the ticker ONCE
   per connected session BEFORE the select loop — LAZILY as
   `Option<tokio::time::Interval>` so a zero heartbeat constructs NO
   interval at all:
   `let mut ticker = (liveness.heartbeat > Duration::ZERO).then(|| { let mut t = tokio::time::interval(liveness.heartbeat); t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay); t });`
   (explicit `Delay` — tokio's default `Burst` would emit one Ping per
   missed interval after a backpressure park; `Delay` emits one
   immediate catch-up tick then resumes at the interval. The first tick
   completes immediately, mirroring the server heartbeat at
   lib.rs:1149-1151.)
2. Add the tick arm LAST in the `biased;` select (order: cancel → send →
   frame → idle → tick, matching design.md), gated
   `if to_send.is_none()` (a pending application-frame delivery wins
   over a heartbeat tick — the tick is skipped, never interleaved
   mid-delivery, design.md §Heartbeat):
   on tick, `stream.send(Message::Ping(bytes::Bytes::new())).await` — on
   `Err` return `Ok(SessionEnd::StreamError)` (a failed Ping write IS a
   connection loss; the existing reconnect block takes over). Do NOT
   touch `last_inbound` in this arm. No second writer task.
3. Task 1.2 already introduced `spawn_recording_server`; use it here.
4. Add the tests below (paused-time; the recording server records every
   message it RECEIVES from the client, in order). NOTE: the mandated
   ticker's first tick completes immediately, so ONE Ping goes out at
   session start, and after a backpressure park drains,
   `MissedTickBehavior::Delay` emits one immediate catch-up Ping — the
   assertions below are written against that contract (count growth
   across windows / snapshot-and-compare), not against "no Ping before
   the first interval".

**Tests:** (executable spec; steps follow the paused-clock protocol in
the header — `step(d)`, never `advance`)
- `heartbeat_sends_ping_at_interval_and_keeps_reading`: setup
  `spawn_recording_server`, cfg heartbeat 1 s / idle 0 → `step(900ms)`
  (settle) → snapshot the recorded Ping count (== 1, the immediate first
  tick) → `step(1s)` then `step(100ms)` → assert the count GREW to ≥ 2
  (proves the interval re-fires; an impl that only sends the start Ping
  and never ticks fails this) → then the server pushes a text frame →
  `rx.recv()` yields it (loop keeps reading after sending Pings).
- `pending_delivery_skips_heartbeat_tick`: setup cap-1 channel via
  `make_ctx_with_rx`, `spawn_recording_server`, cfg heartbeat 1 s / idle
  0 → `step(500ms)` (the first-tick Ping is sent and recorded) → the
  server pushes t1 and t2 in one batch and stops sending → `step(400ms)`
  to settle (0.9 s total: before the first interval tick) → assert
  `rx.len() == 1` and snapshot the recorded Ping count L → 2 ×
  `step(1s)` with the channel still full → assert the recorded Ping
  count is STILL L (zero Pings while a delivery is pending — assert
  BEFORE draining; the message-only recorder cannot order entries
  relative to dispatch, so no post-drain ordering assertion exists) →
  drain: t1 then t2 delivered in order.
- `defaults_zero_heartbeat_sends_no_ping`: setup `spawn_recording_server`,
  cfg heartbeat 0 / idle 0 → 5 × `step(1s)` → snapshot BEFORE stopping
  the consumer (cancel sends a Close frame) → assert the server received
  zero messages from the client (no Ping, existing behavior).
- command: `cargo test -p camel-component-ws --lib client_consumer::tests`
- expected: before Task 1.3's implementation
  `heartbeat_sends_ping_at_interval_and_keeps_reading` fails (no Ping is
  ever sent); `pending_delivery_skips_heartbeat_tick` passes vacuously
  before and is the gating pin once the tick arm exists (it fails for an
  ungated tick arm); `defaults_zero_heartbeat_sends_no_ping` passes
  before and after. All pass after; all pre-existing tests stay green
  UNCHANGED, including `idle_fires_at_mark_despite_own_pings`.

**Acceptance:**
- `cargo test -p camel-component-ws --lib` exits 0 (pre-existing tests
  untouched).
- `cargo clippy -p camel-component-ws --all-targets -- -D warnings`
  exits 0; `cargo fmt --check` exits 0.
- No `tokio::spawn` added in `client_consumer.rs` (heartbeat is a select
  arm, not a writer task): `grep -c "tokio::spawn"
  crates/components/camel-ws/src/client_consumer.rs` is unchanged from
  Task 1.2's state.

- [x] 1.3

### Task 1.4: Crate docs — reverse the recorded exclusion, log-level policy, README note

**Files:**
- `crates/components/camel-ws/CONTEXT.md` (modified)
- `crates/components/camel-ws/README.md` (modified)

**Steps:**
1. CONTEXT.md `WsClientConsumer` paragraph: replace the sentence
   "`heartbeatIntervalMs`/`idleTimeoutMs` do not apply in client mode:
   protocol-level pings are answered by the continuous read loop, and
   client-side heartbeat emission was deliberately excluded." with the
   shipped semantics: in client mode the knobs are consumed (blessed
   delta `Client-consumer liveness knobs`) — heartbeat Pings from the
   select loop, idle deadline anchored to the last inbound frame
   (own Pings do not extend it), pause during pending delivery, defaults
   0 = off; `idle > heartbeat` enforced at parse for client
   configuration. Keep the paragraph's ASD-STE style and existing ADR
   citation format (lint-context-citations).
2. CONTEXT.md "Log-level policy" section: add the one new WARN site —
   the idle-driven disconnect in `run_frame_loop` (interval + redacted
   URL) — and state the split: ordinary EOF/stream-error/Close
   disconnects stay `info!`; only the idle-driven loss is WARN.
3. README.md: in the Camel.toml example section (README:158-166, whose
   example already shows the knobs), add one sentence: these knobs also
   act on client-consumer endpoints since this change; component-level
   values override URI values, and the `idle > heartbeat` parse
   rejection applies to `consumeAsClient=true` endpoints.

**Tests:** (executable spec)
- No runtime tests. Verification is mechanical:
- command: `cargo xtask lint-context-citations && cargo xtask
  lint-doc-links && cargo fmt --check` (with `CARGO_TARGET_DIR` set)
- expected: exit 0.

**Acceptance:**
- `grep -c "deliberately excluded" crates/components/camel-ws/CONTEXT.md`
  returns 0.
- `cargo xtask lint-context-citations` and `cargo xtask lint-doc-links`
  exit 0.
- No code files changed in this task (`git diff --stat` shows only the
  two doc files).
- Final-change gates (AGENTS.md QUALITY GATES subset relevant here):
  `cargo test -p camel-component-ws` exits 0 (the crate lane — compiles
  `tests/` and feature-gated files, not just `--lib`),
  `cargo xtask lint-test-sleep` exits 0 (the paused-time `step` helper
  is the only sanctioned sleep), and `cargo xtask lint-unbounded-wait`
  exits 0 (every test wait is bounded).

- [x] 1.4
