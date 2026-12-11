# Design: ws-client-liveness

## Approach

All wiring lives in `receive_until_disconnect` (client_consumer.rs), the
per-connected-session select loop — no second writer task, no new task
spawned per knob.

**Liveness parameters.** `WsClientConfig.inner` already carries
`heartbeat_interval: Duration` and `idle_timeout: Duration` (defaults
`Duration::ZERO`). `WsClientConsumer::start` reads them once and threads
them into `FrameLoopDeps` as a small `LivenessConfig { heartbeat: Duration,
idle: Duration }` struct (new private type in client_consumer.rs). No
public API change.

**Heartbeat (select arm).** Inside `receive_until_disconnect`:

```rust
let mut hb_ticker = liveness.heartbeat_tick();   // Option<tokio::time::Interval>
tokio::select! {
    biased;
    _ = cancel.cancelled() => { ... unchanged ... }
    send = async { ...pending delivery... } => { ... unchanged ... }
    frame = stream.next(), if to_send.is_none() => { ... }
    _ = hb_tick(), if to_send.is_none() && hb_ticker.is_some() => {
        // Ping send, flush errors as connection loss
        if stream.send(Message::Ping(Bytes::new())).await.is_err() {
            return Ok(SessionEnd::StreamError);   // write failure = connection loss
        }
    }
}
```

- Arm order under `biased;`: cancel → send → frame → idle → tick. Data
  frames win over ticks in the same wake; the tick arm is gated
  `if to_send.is_none()` so a pending application-frame delivery wins over
  a heartbeat tick (the tick is skipped, never interleaved mid-delivery).
- The ticker is created ONCE per connected session, before the select
  loop — a per-pass `interval()` would fire its immediate first tick
  every pass (Ping storm). `MissedTickBehavior::Delay` is set EXPLICITLY
  via `set_missed_tick_behavior` (tokio's default is `Burst`, which would
  emit one Ping per missed interval on resumption, not one): after a
  long backpressure park the missed tick fires immediately on
  resumption, then ticks one interval from that point. The interval's
  first tick completes immediately, so one Ping goes out at session
  start — mirroring the server-side heartbeat task (`lib.rs:1149-1151`).
- Ping payload: empty bytes, mirroring the server-side heartbeat
  (`lib.rs:1154`).

**Idle deadline (anchored, not per-pass).** The idle window is measured
from the last INBOUND frame (or connection establishment when none has
arrived yet); the consumer's own outgoing Pings do NOT extend it. A
fresh `timeout(idle, stream.next())` per select pass would re-anchor the
deadline on every heartbeat tick and — since validation enforces
`idle > heartbeat` — idle could then never fire while heartbeat is on.
Instead the loop tracks `last_inbound: tokio::time::Instant` (seeded at
session start) and the frame arm races the read against a
`sleep_until(last_inbound + idle)`:

```rust
// armed per pass while idle > 0:
let idle_fired = tokio::time::sleep_until(last_inbound + idle);
tokio::select! {
    biased;
    ...
    frame = stream.next(), if to_send.is_none() => {
        match frame { ... existing arms ... }
        // every Ok(frame) — data, Ping, Pong, Frame, Close — updates
        last_inbound = tokio::time::Instant::now();
    }
    _ = idle_fired, if to_send.is_none() && idle_armed => {
        return Ok(SessionEnd::IdleTimeout);
    }
}
```

- Every inbound frame kind (Text, Binary, Ping, Pong, Frame, Close)
  updates `last_inbound` — any frame resets the clock. `sleep_until`
  completing → `SessionEnd::IdleTimeout`.
- While a delivery is pending (`to_send.is_some()`) the read arm and the
  idle arm are both disabled: the idle window is PAUSED, and when the
  delivery completes the loop re-anchors `last_inbound` to now before
  re-arming. A slow route channel is local backpressure, not a dead
  peer, and must not kill a healthy connection.
- The heartbeat tick arm never touches `last_inbound`.
- Overflow guard: the deadline is computed with
  `last_inbound.checked_add(idle)`; `None` (absurd `idleTimeoutMs`)
  arms nothing and the value is rejected as dead config in a bd
  follow-up — `Instant + Duration` panics on overflow, tokio's own
  `timeout` uses the same guard.

**Disconnect cause + log split.** `receive_until_disconnect` returns
`Result<SessionEnd, CamelError>` where `SessionEnd` is a new private enum
`{ Eof, StreamError, CloseFrame, IdleTimeout, Cancelled }` (the `Err` arm
stays the ADR-0012 b′ dispatch failure; `Cancelled` names the cancel arm,
which still short-circuits before any reconnect — the caller's existing
`cancel.is_cancelled()` check remains the gate). `run_frame_loop` branches
on it:

- `IdleTimeout` → `tracing::warn!(idle = ?idle, url = %redacted, ...)` —
  the one WARN, naming the interval and the redacted URL — then the
  EXISTING reconnect block (`Reconnecting` + one fresh
  `connect_ws_client_cancelable` sequence).
- `Eof` / `StreamError` / `CloseFrame` → the existing `tracing::info!`
  disconnect log, level and wording unchanged (a polite close is routine;
  WARN there would flood), then the same existing reconnect block. The
  existing per-frame stream-error `warn!` inside the read arm
  (`client_consumer.rs:449-453`) is untouched — the info/WARN split
  governs ONLY the per-disconnect log in `run_frame_loop`, not the
  per-frame error log.

`Reconnecting` is published by the existing reconnect block exactly once
per disconnect — no double-send, no new publication site. Cancellation
still short-circuits to `Ok(())` before any reconnect (existing check).

**Validation (the one new rejection).** Shared helper
`fn validate_liveness(heartbeat: Duration, idle: Duration) -> Result<(),
CamelError>`: when `idle > 0 && heartbeat >= idle` →
`CamelError::InvalidUri` naming both fields and values, in both their URI
(`heartbeatIntervalMs`/`idleTimeoutMs`) and TOML
(`heartbeat_interval_ms`/`idle_timeout_ms`) spellings. The check is
CLIENT-ONLY: both call sites gate on `cfg.consume_as_client` (parsed in
`from_uri` at config.rs:433-440 before the knob params, and never
overridden by `WsConfig`, which carries no `consume_as_client` field) so
a server configuration with `0 < idle <= heartbeat` keeps loading —
"Server-mode semantics unchanged" holds at parse time too. Called (a) at
the end of `WsEndpointConfig::from_uri` — covers every direct URI parse —
and (b) at the end of `WsConfig::build_endpoint_config` AFTER the
component-level TOML overrides are applied — covers
`[components.ws] heartbeat_interval_ms/idle_timeout_ms` combinations and
the declarative/manifest path, whose single funnel is `create_endpoint` →
`build_endpoint_config` (`lib.rs:1389`, `lib.rs:1447`, both `ws` and
`wss`). Plain `heartbeat >= idle` alone (idle off) or `idle` alone passes.
Defaults (0/0) pass. The order's one-new-rejection budget is spent here
and nowhere else.

**Behavioral probes (conducted during recon on a98cd2c4f, 2026-12-10).**
No DB/driver/broker semantics are involved; the load-bearing external
behavior is tungstenite/tokio, verified by reading the code and the crate's
own pinned comments:

1. tungstenite answers inbound Pings while the stream is read and control
   frames never surface as exchanges — already pinned by the crate comment
   at client_consumer.rs:466-468 and spec scenario *control frames are
   transparent*. The change adds no reply logic; Pings/Pongs only reset the
   activity clock.
2. `tokio::time::timeout(idle, stream.next())` recreates the deadline each
   select pass — reset semantics are per-loop-pass, no shared deadline.
3. `start_paused` + `interval` + `timeout` compose: dev-dependencies
   already carry `tokio` features `["rt-multi-thread", "test-util"]`
   (Cargo.toml `[dev-dependencies]`) — `#[tokio::test(start_paused =
   true)]` needs NO manifest change.
4. Peer facts (field evidence, bd `rc-azanb`): PBX answers client Pings
   immediately; peer Pings irregular (7.5 s / 52 s); peer silent when
   idle. Hence idle counts ANY frame, not just data.
5. Probe (bless round 1 finding C1, verified by the expert in a scratch
   crate): a fresh `timeout(idle, stream.next())` per select pass NEVER
   fires while heartbeat is on — each tick completes a pass and re-anchors
   the deadline, and validation forces `idle > heartbeat`. The anchored
   `sleep_until(last_inbound + idle)` shape fires idle at exactly the
   configured mark (probed: 30 s/90 s → 21 Pings in 600 s with the broken
   shape, idle at 90 s with the anchored shape). The design uses the
   anchored shape.

## Affected crates

- `camel-component-ws`: client_consumer.rs (liveness wiring, SessionEnd,
  log split), config.rs (`validate_liveness` + two gated call sites),
  client_consumer_tests.rs (new paused-time tests), config.rs tests
  (validation tests), CONTEXT.md (rewrites the `WsClientConsumer`
  paragraph that currently states the knobs "do not apply in client mode
  … deliberately excluded" — this change reverses that recorded
  exclusion, see below), README knob paragraph if present.

## Architecture boundaries

Component-exec layer only. No `camel-api`/`camel-component-api` port
changes, no DSL changes, no route-runtime changes; the consumer keeps its
`ConcurrencyModel::Sequential`, ADR-0007 supervision and ADR-0012 b′
failure semantics. The delta cites `dead-config-policy` ("No silently
ignored config fields") as the policy driver for wiring the knobs instead
of leaving them dead in client mode.

Single-phase change — no phase decomposition; the whole delta is one
coherent slice inside one crate.

## Plan-authoring constraints (bless round 2)

Carried verbatim into task authoring:

1. **Idle-test peer must not read after its frame.** A reading peer
   (`spawn_frame_push_server`, client_consumer_tests.rs:440-444)
   auto-Pongs during reads (tungstenite 0.30.0 protocol/mod.rs:456-466),
   which resets the anchor. The heartbeat-on idle test needs a parked,
   non-reading peer.
2. **WARN assertion.** The event is emitted from the spawned frame-loop
   task. Follow `docs/testing/tracing-capture-guards.md`; the in-binary
   precedent is `lib.rs:6288-6297` (OnceLock registry guard +
   `CollectingLayer`); the capturing guard must stay alive across
   `advance()`.
3. **Overflow.** `checked_add` for the deadline (see idle section).
4. **bd follow-up (out of scope here).** Unbounded `stream.send(Ping)`
   can pin the loop on a zero-window peer — bound via `send_timeout`
   like the producer precedent (`lib.rs:2179`, `:2308`); the mission
   order excludes send-timeout changes, so this is filed, not fixed.

## Alternatives considered

- **Second writer task for Pings** (server-style `tokio::spawn` heartbeat):
  rejected — the order forbids it when a select arm suffices; a second
  writer would race the loop's `stream.close` on cancellation and complicate
  lifetime ownership.
- **Pong-driven idle reset only** (treat peer silence as healthy if it
  answers our Ping): rejected — RTT-based liveness needs request/response
  correlation the frame loop does not have; the field evidence shows the
  peer silent-but-alive only when IT holds the connection, and the PBX
  answers our Pings immediately, so Ping + any-frame-reset is sufficient.
- **WARN on every disconnect**: rejected by the order — polite closes are
  routine; only the idle-driven loss (operator-actionable half-open
  signature) is WARN.
- **Idle timer armed during pending delivery**: rejected — kills healthy
  backpressured routes; the local channel-full condition is not peer
  death.
- **Validation only in `from_uri`**: rejected — `build_endpoint_config`
  can override both knobs from `[components.ws]` after the URI parse; a
  TOML-only bad combination would slip through. Both call sites share the
  one helper.
- **Validation on the shared config (both modes)**: rejected at bless
  round 1 (finding I1) — it would newly fail server configurations with
  `0 < idle <= heartbeat` that load today, contradicting "server-mode
  semantics unchanged". The helper is gated on `consume_as_client`.
- **Per-pass idle timeout** (`timeout(idle, stream.next())` re-created
  each select pass): rejected at bless round 1 (finding C1) — heartbeat
  ticks complete passes and re-anchor the deadline, so idle can never
  fire while heartbeat is on. The idle deadline is anchored to the last
  inbound frame instead.
