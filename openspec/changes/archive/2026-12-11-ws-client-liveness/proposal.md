# Proposal: ws-client-liveness

## Why

In client-consumer mode (`consumeAsClient=true`) the `ws:`/`wss:` consumer
never sends a Ping and reads with `stream.next()` under no timeout
(`client_consumer.rs:447`). A half-open TCP connection (NAT/conntrack expiry,
peer restart — no FIN/RST) parks the task forever: the route looks healthy,
the lease renews, nothing is logged. A preprod telephony pod received no
events for days; only a rollout restart recovered it (bd `rc-azanb`).

Meanwhile `heartbeatIntervalMs` and `idleTimeoutMs` are parsed into
`WsEndpointConfig` (`config.rs:441-455`) but consumed only by the
server-side handler (`lib.rs:1145-1181`). In client mode they are silently
ignored — exactly what `openspec/specs/dead-config-policy` ("No silently
ignored config fields") forbids.

Peer facts from the field report: the PBX answers a client Ping immediately;
its own Pings are irregular (7.5 s and 52 s observed) and it sends nothing
while idle. Silence alone is therefore not a signal — only "no frame of any
kind for `idleTimeoutMs`" is.

This deliberately reverses the client-side liveness exclusion recorded
when the client-consumer landed
(`openspec/changes/archive/2026-09-03-ws-client-consumer/proposal.md`:
"client authentication/heartbeat/masking options" excluded;
`camel-ws/CONTEXT.md` still says client heartbeat emission was
"deliberately excluded"). The field evidence above is the reason the
exclusion no longer holds; defaults remain off, so the reversal changes
nothing for operators who do not set the knobs.

## What Changes

- Client mode only: with `heartbeatIntervalMs > 0` the frame loop sends
  `Message::Ping` at that interval from a select arm (no second writer
  task). A pending application-frame delivery wins over a heartbeat tick —
  the tick is skipped, no interleaved Ping.
- Client mode only: with `idleTimeoutMs > 0` the frame read is armed with
  an idle deadline measured from the last inbound frame (the consumer's
  own Pings do not extend it). ANY inbound frame (data, Ping, Pong,
  Close) resets the clock; while a frame delivery is pending the window
  pauses and restarts when it completes. On expiry the consumer takes
  the existing reconnect path (one fresh bounded reconnect sequence per
  disconnect — not stacked).
- The idle-driven loss is logged at WARN with the idle interval and the
  redacted URL and publishes `ClientConnState::Reconnecting` (existing
  state, not double-sent). Ordinary EOF/stream-error/Close disconnects keep
  their info-level log — a polite close is routine.
- New load-time rejection, client-consumer configuration only
  (`consumeAsClient=true`): `idleTimeoutMs > 0` requires
  `idleTimeoutMs > heartbeatIntervalMs` when both are set. Either knob
  alone is allowed. Defaults stay `0` = off. Server-mode configurations
  are not subject to the rejection and their handler semantics are
  unchanged.
- Spec delta on `ws-component`: MODIFIED *Client-consumer reconnection*
  (both existing scenarios preserved verbatim), ADDED client-liveness
  requirement incl. a scenario pinning server-side semantics unchanged.

Excluded: server-side handler (`lib.rs:1145-1181`), reconnect policy and
backoff, send timeout, the backpressure contract for application messages,
control frames becoming exchanges or health transitions, any crate outside
`crates/components/camel-ws`.

## Acceptance criteria

- Deterministic paused-time tests: heartbeat sends Ping and keeps reading;
  idle expiry reconnects with WARN; control-frame activity resets idle;
  pending delivery skips the heartbeat tick (frame order asserted);
  0/0 defaults change nothing; `idle <= heartbeat` rejected, each knob
  alone accepted.
- Existing client-consumer tests pass unchanged.
- `openspec validate ws-client-liveness --type change` passes.

## Risk budget

Low. One crate, one layer, defaults off. The only behavior change for
current users is that previously-dead client-mode knobs now act (only when
explicitly set) and a previously-invalid-combination-free parse gains one
cross-field rejection. No API surface changes outside the crate.

Affected crates: `camel-component-ws`. bd: `rc-azanb`.
