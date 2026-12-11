# ws-component Delta

## MODIFIED Requirements

### Requirement: Client-consumer reconnection

The client-consumer SHALL reconnect after connection loss using the
endpoint's reconnect policy (`NetworkRetryPolicy`) and SHALL resume frame
delivery on the re-established connection without route restart. Each
disconnect SHALL start one fresh bounded reconnect sequence. With
`idleTimeoutMs > 0`, connection loss additionally means: no frame of ANY
kind (data, Ping, Pong, or Close) arrived within `idleTimeoutMs`,
measured from the last inbound frame or from connection establishment
when no frame has arrived yet, except that the window does not accrue
while an application-frame delivery is pending and starts afresh when
that delivery completes; the consumer's own outgoing heartbeat
Ping SHALL NOT extend that window. The idle-driven loss SHALL be logged
at WARN with the idle interval and the redacted URL; ordinary
disconnects (EOF, stream error, polite Close frame) SHALL keep the
existing info-level disconnect log. This is dead-config remediation per
`dead-config-policy` ("No silently ignored config fields"): the
client-consumer now consumes `heartbeatIntervalMs` and `idleTimeoutMs`
instead of silently ignoring them.

#### Scenario: disconnect then reconnect resumes delivery

- **GIVEN** an active client-consumer connection with reconnect enabled
- **WHEN** the remote server drops the connection and later accepts a new one and pushes a further frame
- **THEN** the consumer reconnects within the policy bounds and the further frame reaches the route

#### Scenario: policy exhaustion surfaces failure

- **GIVEN** a client-consumer whose remote is unreachable and whose reconnect policy is exhausted
- **WHEN** the reconnect attempts run out
- **THEN** the consumer task reports failure instead of retrying silently forever

#### Scenario: mid-session idle silence is connection loss despite own heartbeats

- **GIVEN** a client-consumer with `consumeAsClient=true&heartbeatIntervalMs=1000&idleTimeoutMs=3000` whose remote sent one data frame and then stops sending entirely (a half-open connection with no FIN/RST)
- **WHEN** no inbound frame of any kind arrives for 3000 ms while the consumer keeps sending its own Pings at the 1000 ms interval
- **THEN** the consumer logs the idle-driven loss at WARN naming the idle interval and the redacted URL and publishes `Reconnecting` at the 3000 ms mark — not later — because its own Pings do not extend the idle window, and it starts one fresh bounded reconnect sequence

## ADDED Requirements

### Requirement: Client-consumer liveness knobs

In client-consumer mode the endpoint SHALL consume `heartbeatIntervalMs`
and `idleTimeoutMs` (defaults `0` = off): with `heartbeatIntervalMs > 0`
the frame loop SHALL send a WebSocket Ping at that interval from its
select loop without a second writer task; a pending application-frame
delivery SHALL win over a heartbeat tick (the tick is skipped, no
interleaved Ping). With `idleTimeoutMs > 0` the frame read SHALL be
armed with an idle deadline that ANY received frame resets — data, Ping,
Pong, or Close. While an application-frame delivery is pending, the idle
window SHALL be paused and SHALL restart when the delivery completes —
a slow route channel is local backpressure, not a dead peer. Control
frames remain transparent: a Ping/Pong is never an exchange and never a
health transition; it only resets the activity clock. For
client-consumer configuration (`consumeAsClient=true`), parsing SHALL
reject `idleTimeoutMs > 0` combined with `heartbeatIntervalMs >=
idleTimeoutMs` with an error naming both parameters — at URI parse and
again after component-level config overrides; server-mode configuration
SHALL NOT be subject to this rejection and server-mode semantics of the
same two knobs SHALL be unchanged.

#### Scenario: heartbeat ping sent at interval and reading continues

- **GIVEN** a client-consumer with `consumeAsClient=true&heartbeatIntervalMs=1000` and a test server that records every received message
- **WHEN** paused time advances past the heartbeat interval
- **THEN** the server has received a Ping and a subsequently pushed text frame is still delivered as an exchange

#### Scenario: pending delivery skips the heartbeat tick

- **GIVEN** a client-consumer with `consumeAsClient=true&heartbeatIntervalMs` set whose route channel is full so a read text frame is parked as a pending delivery
- **WHEN** a heartbeat tick elapses while the delivery is pending
- **THEN** no Ping is interleaved on the wire before the pending frame is dispatched, and frame order is preserved

#### Scenario: any frame resets the idle clock

- **GIVEN** a client-consumer with `consumeAsClient=true&idleTimeoutMs` set and a remote that sends only Ping and Pong frames (no data) inside the idle window
- **WHEN** paused time advances across several idle windows
- **THEN** the consumer does not reconnect, keeps the connection open, and creates no exchanges for the control frames

#### Scenario: idle window pauses during pending delivery

- **GIVEN** a client-consumer with `consumeAsClient=true&idleTimeoutMs` set whose route channel stays full holding one delivered frame longer than `idleTimeoutMs` while the remote stays live
- **WHEN** the channel drains and the pending delivery completes
- **THEN** the delivery completes successfully, the idle window restarts, and the consumer does not publish `Reconnecting`

#### Scenario: idle expiry takes the existing reconnect path

- **GIVEN** a client-consumer with `consumeAsClient=true&idleTimeoutMs` set whose remote accepts connections but never sends anything from connection establishment
- **WHEN** paused time advances past `idleTimeoutMs`
- **THEN** the consumer publishes `Reconnecting` and attempts one fresh bounded reconnect sequence against the same upgrade request

#### Scenario: idle not greater than heartbeat rejected

- **GIVEN** a client-consumer URI `consumeAsClient=true` with `heartbeatIntervalMs=90000&idleTimeoutMs=30000` (and likewise the equal case `heartbeatIntervalMs=30000&idleTimeoutMs=30000`)
- **WHEN** the endpoint configuration is parsed
- **THEN** parsing fails with an error naming `idleTimeoutMs` and `heartbeatIntervalMs`

#### Scenario: component-level override creating the combination is rejected

- **GIVEN** a client-consumer URI with `consumeAsClient=true&idleTimeoutMs=90000` alone and a component config overriding `heartbeat_interval_ms = 120000`
- **WHEN** `build_endpoint_config` applies the component-level override
- **THEN** building fails with an error naming `idleTimeoutMs` and `heartbeatIntervalMs` (the TOML keys `heartbeat_interval_ms`/`idle_timeout_ms` included)

#### Scenario: each knob alone is accepted

- **GIVEN** a client-consumer URI with only `heartbeatIntervalMs=30000` and one with only `idleTimeoutMs=90000`, both with `consumeAsClient=true`
- **WHEN** each endpoint configuration is parsed
- **THEN** both parse successfully: the first has a positive heartbeat interval and a zero idle timeout, the second has a positive idle timeout and a zero heartbeat interval

#### Scenario: defaults keep current behavior

- **GIVEN** a client-consumer URI without `heartbeatIntervalMs` or `idleTimeoutMs`
- **WHEN** the endpoint is parsed and the consumer runs
- **THEN** both knobs resolve to `0` (off): no Ping is sent and no idle deadline is armed, exactly as before this change

#### Scenario: server-side semantics unchanged

- **GIVEN** a server-mode `ws://` endpoint (no `consumeAsClient`) with `heartbeatIntervalMs` and `idleTimeoutMs` set
- **WHEN** a client connection idles past `idleTimeoutMs`, including a configuration where the idle timeout is not greater than the heartbeat interval
- **THEN** the server-side handler behaves exactly as before this change (heartbeat task, idle close with code 1000) and parsing does not reject the configuration, because the new rejection applies only to client-consumer configuration
