# ws-component Specification

## Purpose
The `ws:` component. Its optional client-consumer mode connects outbound,
reconnects, applies backpressure and resource limits, exposes readiness,
health, and observability, and preserves the default server-mode behavior.
## Requirements
### Requirement: Client-consumer mode

A `ws://` or `wss://` endpoint configured with `consumeAsClient=true` and
used as a route's `from:` endpoint SHALL establish an outbound WebSocket
client connection to the endpoint's host/port/path and SHALL create one new
Exchange for each text or binary frame the remote server pushes.

#### Scenario: pushed frames become exchanges

- **GIVEN** a route whose `from:` endpoint is `ws://localhost:PORT/feeds?consumeAsClient=true` and a remote WebSocket server accepting the connection
- **WHEN** the remote server sends three text frames
- **THEN** the route processor receives three exchanges whose input bodies equal the frame payloads and whose `CamelWsMessageType` header is `text`

#### Scenario: binary frame mapping

- **GIVEN** an active client-consumer connection
- **WHEN** the remote server sends one binary frame
- **THEN** the route receives one exchange with a bytes body and `CamelWsMessageType` header `binary`

#### Scenario: control frames are transparent

- **GIVEN** an active client-consumer connection
- **WHEN** the remote server sends ping and pong frames between text frames
- **THEN** no exchanges are created for the ping/pong frames and the text frames are still delivered

#### Scenario: wss client connection

- **GIVEN** a local `wss://` server whose certificate chains to a test CA trusted by the client TLS configuration and a route whose `from:` endpoint is `wss://localhost:PORT/feed?consumeAsClient=true`
- **WHEN** the consumer starts and the server pushes one text frame
- **THEN** the TLS connection is established and the frame reaches the route as an exchange

#### Scenario: subprotocol negotiation on connect

- **GIVEN** a route whose `from:` endpoint includes `consumeAsClient=true&subprotocols=vt1` and a remote server that selects subprotocol `vt1`
- **WHEN** the consumer connects
- **THEN** the upgrade request carries `Sec-WebSocket-Protocol: vt1` and the connection is established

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

### Requirement: Client-consumer startup readiness

The client-consumer SHALL follow `ConsumerStartupMode::Explicit`: it SHALL
signal readiness only after the first outbound connection is established,
and SHALL fail startup when the initial connection cannot be established
within the reconnect policy.

#### Scenario: unreachable remote fails route start

- **GIVEN** a route whose `from:` endpoint is `ws://localhost:PORT/x?consumeAsClient=true` where nothing listens on PORT and the reconnect policy has a small bounded attempt count
- **WHEN** the route starts
- **THEN** consumer startup returns an error and the route does not silently run as a no-op

#### Scenario: reachable remote becomes ready

- **GIVEN** a reachable remote server
- **WHEN** the client-consumer starts and the connection is established
- **THEN** readiness is signalled before any frame delivery

### Requirement: Client-consumer backpressure

The client-consumer SHALL deliver exchanges through the bounded
consumer-to-pipeline channel and SHALL pause reading the WebSocket stream
while the channel is full instead of buffering frames without bound.

#### Scenario: slow route pauses reads

- **GIVEN** an active client-consumer whose route processes exchanges slower than the remote pushes frames
- **WHEN** the delivery channel is full
- **THEN** the consumer stops reading further frames until the channel drains, and no unbounded frame queue grows

### Requirement: Client-consumer lifecycle

The client-consumer SHALL reject double-start, SHALL stop idempotently, and
its receive/reconnect task SHALL observe the consumer cancellation token and
exit promptly (best-effort WebSocket Close) when shutdown is requested,
including while reading, while backpressured on the delivery channel, and
while sleeping between reconnect attempts.

#### Scenario: double-start rejected

- **GIVEN** a started client-consumer
- **WHEN** `start()` is called a second time
- **THEN** the second call returns an error and the running task is unaffected

#### Scenario: shutdown while receiving

- **GIVEN** an active client-consumer connection delivering frames
- **WHEN** shutdown is requested
- **THEN** the task exits promptly without panic, sends a best-effort Close frame, and no further exchanges are submitted

#### Scenario: shutdown during reconnect backoff

- **GIVEN** a client-consumer in a reconnect sequence with a long backoff delay
- **WHEN** shutdown is requested during the delay
- **THEN** the task exits promptly instead of waiting for the delay and remaining attempts

#### Scenario: shutdown while backpressured

- **GIVEN** a client-consumer paused on a full delivery channel
- **WHEN** shutdown is requested
- **THEN** the task exits promptly instead of blocking on the channel send

#### Scenario: stop is idempotent

- **GIVEN** a stopped client-consumer
- **WHEN** `stop()` is called again
- **THEN** the second call returns success without side effects

### Requirement: Client-consumer resource limits

The client-consumer SHALL enforce `maxMessageSize` on inbound frames by
dropping the oversized frame, recording the drop, and keeping the connection
and subsequent frame delivery intact.

#### Scenario: oversized frame dropped, flow continues

- **GIVEN** an active client-consumer configured with `maxMessageSize=1024`
- **WHEN** the remote sends one frame larger than 1024 bytes followed by one small text frame
- **THEN** no exchange is created for the oversized frame, the drop is recorded (log and error metric), and the small frame reaches the route

### Requirement: Client-consumer health

The client-consumer SHALL register a passive health check backed by the
shared connection state (`Connecting | Connected | Reconnecting |
Exhausted`) that opens no probe connections to the remote, healthy only in
the `Connected` state. The server-mode TCP-listener health check SHALL
remain unchanged.

#### Scenario: health reflects connection state

- **GIVEN** a client-consumer whose connection state transitions Connecting then Connected
- **WHEN** the health check runs in each state
- **THEN** it reports unhealthy with `Connecting` and healthy once `Connected`, without opening any TCP connection to the remote

#### Scenario: server health check unchanged

- **GIVEN** a server-mode `ws://` consumer without `consumeAsClient`
- **WHEN** its health check runs
- **THEN** it is the same TCP-listener probe as before the change

### Requirement: Client-consumer observability

Connect observability SHALL be owned solely by the retry helper (per-attempt
retry counters and a single exhaustion error per exhausted sequence); frame
outcomes SHALL be emitted through the lever-gated component-operations
facade, and the call site SHALL NOT add its own metrics for the connect
operation (ADR-0066 D6/D13).

#### Scenario: exhaustion error recorded once

- **GIVEN** a client-consumer whose reconnect policy allows three attempts against an unreachable remote
- **WHEN** the sequence exhausts
- **THEN** three retry attempts are recorded and exactly one connect-exhaustion error is recorded by the retry machinery, with no additional call-site connect metric

#### Scenario: frame outcomes via the facade

- **GIVEN** an active client-consumer delivering two frames
- **WHEN** both frames are submitted to the route
- **THEN** two `ws`/`frame` component-operation observations are recorded through the component-metrics facade, with the success series flowing only when the components metrics lever is enabled

### Requirement: Producer TLS enablement

Enabling the crate-wide tokio-tungstenite TLS feature SHALL make the
unchanged `wss://` producer able to connect over TLS, a side effect of the
client-consumer TLS path; `ws://` producer behavior SHALL be unaffected.

#### Scenario: producer wss connect

- **GIVEN** a local `wss://` server whose certificate chains to a test CA trusted by the test TLS configuration and a producer endpoint at that URL
- **WHEN** the producer sends a message
- **THEN** the TLS connection is established and the exchange completes with the server's response

### Requirement: Server mode default preserved

Without `consumeAsClient`, the `ws://`/`wss://` consumer SHALL behave
identically to the pre-change server-mode consumer.

#### Scenario: absent option keeps server behavior

- **GIVEN** a route whose `from:` endpoint is `ws://localhost:PORT/echo` with no `consumeAsClient` option
- **WHEN** the consumer starts
- **THEN** it binds a listening server and delivers exchanges from inbound connections exactly as before the change

### Requirement: Client-consumer option metadata

The `consumeAsClient` option SHALL be declared in the component's
`ComponentMetadata` URI options (derived from the `#[uri_param]` macro), so
URI linting accepts it without manual catalog edits, and its parsing SHALL
reject invalid values and default to `false` when absent.

#### Scenario: lint accepts the option

- **GIVEN** the production lint catalog built from component metadata
- **WHEN** a route URI uses `consumeAsClient=true`
- **THEN** URI-known linting raises no unknown-option finding

#### Scenario: parsing true, false, and default

- **GIVEN** URIs with `consumeAsClient=true`, `consumeAsClient=false`, and no `consumeAsClient` parameter
- **WHEN** the endpoint config is parsed from each URI
- **THEN** the parsed values are true, false, and false respectively, and `uri_options()` metadata lists the option

#### Scenario: invalid value rejected

- **GIVEN** a URI with `consumeAsClient=yes`
- **WHEN** the endpoint config is parsed
- **THEN** parsing returns an error instead of silently coercing

### Requirement: Consumer stop settle bound follows the configured drain budget

The system SHALL bound the `WsConsumer` stop settle wait by the configured
drain budget (`camel-config` `drain_timeout_ms`) when the stop is driven by a
graceful context shutdown, and SHALL preserve the existing 5 s bound for
reload and suspend stops. On settle expiry the consumer SHALL fail open
(warn + proceed with teardown) with the existing warn fields.

#### Scenario: Graceful stop honors a budget smaller than the old bound

- **GIVEN** a started `WsConsumer` with an in-flight exchange outstanding and
  a propagated drain budget of 500 ms
- **WHEN** `stop()` runs under a paused tokio clock and the budget expires
  before the exchange completes
- **THEN** the settle wait expires at ~the configured 500 ms bound (not 5 s),
  the consumer logs the fail-open warning and proceeds with teardown, and
  `stop()` returns successfully

#### Scenario: Graceful stop honors a budget larger than the old bound

- **GIVEN** a started `WsConsumer` with an in-flight exchange that completes
  6 s into the settle wait (simulated on a paused tokio clock) and a
  propagated drain budget of 10 s
- **WHEN** `stop()` runs
- **THEN** the settle wait does NOT expire at the old 5 s bound, the exchange
  completion is observed before expiry, and `stop()` returns successfully
  without the fail-open warning

#### Scenario: Reload stop keeps the default shutdown bound

- **GIVEN** a route stopped through the registry/reload stop path
- **WHEN** the `WsConsumer` settle wait runs
- **THEN** the settle bound is `DEFAULT_SHUTDOWN_TIMEOUT` (5 s), matching the
  pre-change behavior

#### Scenario: Suspend stop falls back when no budget was propagated

- **GIVEN** a consumer incarnation whose stop-budget slot was never written
- **WHEN** `stop()` runs
- **THEN** the settle bound is the documented fallback constant (5 s)

#### Scenario: Real-IO echo survives under a configured budget

- **GIVEN** a connected WebSocket client with an echo exchange in flight and
  a small configured drain budget propagated to the consumer
- **WHEN** stop is initiated while the echo exchange is still completing
  inside the budget
- **THEN** the echo response is delivered on the connection before teardown
  and the consumer stop completes cleanly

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

### Requirement: subprotocols URI option is optional

The `subprotocols` URI option SHALL be declared optional in the ws/wss
component's `ComponentMetadata` (no `required` flag, empty-string default),
so a `ws://`/`wss://` URI without the parameter raises no
missing-required-option lint finding. Parsing SHALL keep the runtime
behavior: absent parameter → empty subprotocol list; present parameter →
comma-split, whitespace-trimmed list with empty segments filtered.

#### Scenario: plain ws URI lints without missing-required-option

- **GIVEN** the lint catalog built from ws component metadata
- **WHEN** a route endpoint URI is `ws://localhost:8080/path` with no `subprotocols` parameter
- **THEN** URI-known linting raises no missing-required-option finding for `subprotocols`

#### Scenario: absent option parses to an empty list

- **GIVEN** a URI `ws://localhost:8080/path` with no `subprotocols` parameter
- **WHEN** the endpoint config is parsed from the URI
- **THEN** the parsed subprotocol list is empty

#### Scenario: present option parses to the split list

- **GIVEN** a URI with `subprotocols=json,,protobuf,`
- **WHEN** the endpoint config is parsed from the URI
- **THEN** the parsed subprotocol list is `["json", "protobuf"]` (empty segments filtered)

### Requirement: Server-mode upgrade authorization order

In server mode (`ws:`/`wss:` paths), the WebSocket upgrade handler SHALL
evaluate request admission in the order: origin check, then authentication
(`401` on a missing or invalid credential, `503` on provider unavailable),
then authorization (`403` on a denied policy), then the protocol upgrade. No
policy evaluation SHALL run for a request that fails origin or authentication.
For an `Authorized` plan the plan policy SHALL be evaluated once at upgrade
against the admission Exchange (empty body, `CamelWsPath` and
`CamelWsRemoteAddress` headers, carrier installed) before the upgrade is
started; a denied or failed evaluation SHALL reject the HTTP upgrade and
SHALL NOT register the connection in the path's `WsConnectionRegistry`.
Every registered connection SHALL have passed the path's authorization
policy, so server-push targets (`CamelWsSendToAll`, the default broadcast,
and keyed sends) SHALL be limited to admitted connections. The per-frame
`SecurityPolicyLayer` SHALL continue to evaluate every inbound frame that
becomes an Exchange.

#### Scenario: origin rejection precedes authentication

- **GIVEN** a `ws:` route with a compiled `Authorized` security plan and a
  restricted `allow_origin`
- **WHEN** a client attempts an upgrade from a disallowed origin with a
  valid credential
- **THEN** the response is HTTP 403 for the origin and the policy is never
  evaluated

#### Scenario: missing or invalid credential is rejected before authorization

- **GIVEN** a `ws:` route with an `Authorized` plan
- **WHEN** an upgrade presents no credential or an invalid credential
- **THEN** the response is HTTP 401 and the policy is never evaluated

#### Scenario: provider unavailability is rejected before authorization

- **GIVEN** a `ws:` route with an `Authorized` plan and a provider that fails
  as unavailable
- **WHEN** an upgrade presents a credential the provider cannot validate
- **THEN** the response is HTTP 503 and the policy is never evaluated

#### Scenario: authorization denial precedes the upgrade

- **GIVEN** a `ws:` route with an `Authorized` plan whose policy denies the
  presented principal
- **WHEN** the upgrade is evaluated
- **THEN** the response is HTTP 403, the 101 upgrade never completes, and no
  connection is inserted into the path's `WsConnectionRegistry`

#### Scenario: admitted client reaches the 101 upgrade

- **GIVEN** a `ws:` route with an `Authorized` plan whose policy grants the
  presented principal
- **WHEN** the upgrade is evaluated
- **THEN** the response is HTTP 101 Switching Protocols

#### Scenario: server push reaches admitted connections only

- **GIVEN** one admitted and one authorization-rejected client on the same
  `ws:` path
- **WHEN** a producer sends with `CamelWsSendToAll=true`
- **THEN** only the admitted client's socket receives the message and the
  rejected client never established a connection

### Requirement: Server-mode admission state consistency

The WebSocket server mode SHALL keep a path's connection registry, path
config, compiled security plan, and dispatch entry consistent through
admission: all path state SHALL be published before the dispatch entry that
makes the path reachable, and the dispatch entry SHALL be removed before the
path's security plan, config, and registry are removed. Start and stop SHALL
hold the dispatch write guard across all of the path's binding updates (and
removals), so a reader holding the dispatch read guard never observes a
mixed binding — new config, plan, or registry paired with an old dispatch
sender. The upgrade handler SHALL snapshot the path's binding (dispatch
sender, config, compiled plan, connection registry) under the dispatch read
guard before authentication, release the guard for authentication, and
verify the same binding under the guard when registering the connection. The
path's dispatch sender SHALL identify the binding. Start and stop SHALL NOT
expose a dispatch entry without the compiled plan published with it: start
publishes the plan before the dispatch entry and stop removes the dispatch
entry before the plan. Between start and stop, live admission follows the
managed/legacy rules of "Server-mode path security policy change closure"
(a legacy unplanned path is Public pass-through; a managed path whose plan
entry is absent refuses new upgrades with 403). A protected path
(non-`Public` plan) is never admitted as `Public`. An in-flight upgrade
whose binding was removed or replaced SHALL NOT register in either the old
or the replacement registry and SHALL NOT receive server pushes. This
requirement governs first admission; established connections are bounded
by the connection lifetime and re-evaluated on path policy changes under
the "Server-mode connection lifetime" and "Server-mode path security policy
change closure" requirements. Live in-place policy publication SHALL take
the same dispatch write guard, and registration SHALL verify the plan
fingerprint and the authentication snapshot and insert the registry key
under the dispatch read guard.

#### Scenario: start publishes the plan before the dispatch entry

- **GIVEN** a `ws:` route with an `Authorized` plan being started
- **WHEN** an upgrade races with the start
- **THEN** it either observes the path as absent (404) or observes the
  dispatch entry together with the compiled plan; it never observes the
  dispatch entry without the plan

#### Scenario: stop removes the dispatch entry before the plan

- **GIVEN** a started `ws:` route with an `Authorized` plan being stopped
- **WHEN** an upgrade races with teardown
- **THEN** it either observes the path as absent (404) or observes the
  dispatch entry together with the compiled plan; it never observes the
  dispatch entry after the plan is removed

#### Scenario: binding snapshot never observes a mixed binding

- **GIVEN** a path whose binding (config, plan, registry, dispatch sender) is
  being published or removed under the dispatch write guard
- **WHEN** the upgrade handler snapshots the binding under the dispatch read
  guard concurrently
- **THEN** the snapshot is either entirely the old binding, entirely the new
  binding, or absent; it never pairs an old dispatch sender with a new
  config, plan, or registry

#### Scenario: stale upgrade does not enter a replacement binding

- **GIVEN** an upgrade in flight for a path whose binding is replaced (new
  config, plan, dispatch sender, and registry) after the upgrade passed
  admission
- **WHEN** the upgrade completes the protocol handshake
- **THEN** the connection is not registered in the old or the replacement
  registry and receives no server push

### Requirement: Server-mode upgrade protocol limits

The server-mode WebSocket upgrade SHALL apply the snapshotted path
config's `maxMessageSize` as both the protocol-level maximum message size
and maximum frame size before the upgrade completes. An oversized or
fragmented-over-limit message SHALL be rejected during frame processing
before the full message is assembled. The application-level 1009 close
checks SHALL remain, and protocol-level size rejection SHALL close the
connection with close code 1009 (Message Too Big) whenever the transport
permits delivery: the close send SHALL wait, bounded, for outbound queue
capacity instead of dropping immediately when the queue is full, and the
same single deadline SHALL bound enqueueing plus writer-task completion on
protocol rejection; on deadline expiry the writer task SHALL be aborted
and joined so teardown cannot wait indefinitely on a stalled sink.
Messages at or under the limit SHALL be delivered normally.

The frame cap applies to every frame, including Ping, Pong, and Close
control frames. A configured `maxMessageSize` below 125 bytes therefore
rejects control frames larger than the limit (RFC 6455 permits control
frame payloads up to 125 bytes). A configured `maxMessageSize` above
16 MiB raises the frame ceiling above the tungstenite 16 MiB default.

#### Scenario: fragmented message over the limit is rejected before assembly

- **GIVEN** a server-mode consumer configured with `maxMessageSize=10`
- **WHEN** a client sends non-final text fragments whose cumulative size exceeds 10 bytes without completing the message
- **THEN** the server rejects the message at the protocol layer and closes the connection with close code 1009, and the route receives no exchange

#### Scenario: oversized message still closes with 1009

- **GIVEN** a server-mode consumer configured with `maxMessageSize=10`
- **WHEN** a client sends a 100-byte text or binary message
- **THEN** the connection closes with close code 1009

#### Scenario: message within the limit is delivered

- **GIVEN** a server-mode consumer configured with `maxMessageSize=10`
- **WHEN** a client sends a 10-byte text message
- **THEN** the message is delivered and the connection remains open

#### Scenario: full outbound queue still delivers 1009 within the deadline

- **GIVEN** a bounded close-send helper over a full outbound channel
- **WHEN** the receiver drains the channel within the deadline
- **THEN** the close frame with code 1009 is queued and received, not dropped

#### Scenario: stalled writer is aborted at the close deadline

- **GIVEN** protocol rejection with a writer task that does not complete before the close deadline
- **WHEN** the bounded writer shutdown runs
- **THEN** the writer task is aborted and joined at the deadline and teardown completes without waiting indefinitely

#### Scenario: small frame limit applies to control frames

- **GIVEN** a server-mode consumer configured with `maxMessageSize=10`
- **WHEN** a client sends a Ping frame whose payload exceeds 10 bytes
- **THEN** the server rejects the frame at the protocol layer and closes the connection with close code 1009

#### Scenario: configured limit above 16 MiB raises the frame ceiling

- **GIVEN** a server-mode consumer configured with `maxMessageSize=20971520` (20 MiB)
- **WHEN** a client sends a single 17 MiB binary frame
- **THEN** the frame is accepted and the message is delivered, proving the frame ceiling is the configured limit rather than the inherited 16 MiB default

### Requirement: Server-mode connection lifetime

A server-mode `ws:`/`wss:` connection SHALL carry a connection deadline
computed at admission from the authenticated principal's `exp` claim and
from the endpoint's optional `maxConnectionLifetimeMs` URI parameter /
`max_connection_lifetime_ms` component config (default `0` = unlimited).
`exp` SHALL be interpreted only when it is a non-negative JSON integer
number of Unix seconds; a non-integer or negative `exp` contributes no token
deadline. Deadline arithmetic (wall-clock conversion and monotonic
addition) SHALL be checked or saturating and SHALL NOT panic: an already-past
`exp` SHALL yield a deadline of now, an unrepresentable wall-clock value or
monotonic addition SHALL omit that bound, and subsecond wall-clock precision
SHALL be preserved. When both a token deadline and a configured lifetime are
present the earlier applies. At the deadline the server SHALL close the
socket with WebSocket close code 1008 (Policy Violation) and SHALL remove the
connection from the path's `WsConnectionRegistry` at the close decision. The
deadline SHALL stay live while an inbound frame dispatch or an async policy
re-evaluation is pending; a full route channel SHALL NOT postpone it.

The close decision SHALL be linearized by a per-connection gate: the server
SHALL set the connection closed under that gate, SHALL initiate NO
application write that starts after the gate closes (queued pushes are
dropped), and SHALL remove the registry key immediately. If an application
write was in flight at the decision, the writer SHALL abandon it and drop
the sink (disconnect; no close frame interleaved mid-frame). If the writer
is idle, 1008 SHALL be sent when the sink accepts it within a bounded close
deadline; a blocked idle sink SHALL be disconnected instead. Bytes already
handed to TCP before the decision may still arrive at the peer. A connection
whose deadline is already due at admission SHALL NOT be registered and SHALL
close with 1008. When neither an `exp` claim nor a positive configured
lifetime is present the connection SHALL have no lifetime deadline and
existing behavior SHALL be unchanged. In the scenarios of this requirement,
"closes with close code 1008" means the close decision removed the
connection from the registry and the writer was idle with a sink that
accepted the close frame within the bounded close deadline; otherwise the
same decision yields a disconnect without 1008 (see the in-flight write
scenario).

#### Scenario: exp claim closes the connection with 1008 at the deadline

- **GIVEN** a server-mode `ws:` route with an `Authenticated` plan and a
  valid token whose principal claims carry an integer `exp` in the future
- **WHEN** the connection is established and the deadline becomes due
- **THEN** the server closes the connection with close code 1008 and the
  path's `WsConnectionRegistry` no longer contains the connection

#### Scenario: max_connection_lifetime closes earlier than exp

- **GIVEN** a server-mode `ws:` route configured with
  `maxConnectionLifetimeMs=1000` and a token whose `exp` is far in the
  future
- **WHEN** one second of connection lifetime elapses
- **THEN** the server closes the connection with close code 1008 before the
  token `exp` would have expired and removes it from the registry

#### Scenario: no deadline when neither exp nor configured lifetime is present

- **GIVEN** a server-mode `ws:` route with no `maxConnectionLifetimeMs`
  configured and a principal whose claims carry no `exp` (or a non-integer
  `exp`)
- **WHEN** time elapses on an open connection
- **THEN** the connection stays open, remains in the registry, and still
  receives server pushes

#### Scenario: already-expired admission never becomes push-eligible

- **GIVEN** a server-mode `ws:` route and a valid token whose integer `exp`
  is already in the past at admission
- **WHEN** the client connects
- **THEN** the connection is never inserted into the registry and closes
  with close code 1008

#### Scenario: deadline stays live while the route channel is blocked

- **GIVEN** an established connection whose route channel is full so the
  next inbound frame dispatch is pending
- **WHEN** the connection deadline becomes due
- **THEN** the pending dispatch is dropped and the connection closes with
  close code 1008 and leaves the registry

#### Scenario: no application write starts after the close decision

- **GIVEN** an established connection with application pushes queued and
  the connection deadline becomes due
- **WHEN** the writer next polls
- **THEN** the gate is closed before any new application send starts, queued
  pushes are not written, and either the 1008 close frame is sent on an idle
  sink within the bounded close deadline or the sink is dropped (disconnect)

#### Scenario: in-flight application write disconnects instead of 1008

- **GIVEN** an established connection whose writer has an application
  write in flight at the close decision
- **WHEN** the connection deadline becomes due
- **THEN** the writer abandons the write, drops the sink without sending a
  close frame, and the connection is removed from the registry

### Requirement: Server-mode path security policy change closure

The WebSocket component SHALL observe in-place changes to a path's
`WsAppState.path_policies` entry for each established server-mode
connection, observing the change within one re-check tick (1 s). Supported
in-place policy publication SHALL go through
`WsAppState::publish_path_policy`, which holds the path's dispatch write
guard around the update, returns `false` without writing when the path has
no dispatch entry or no connection registry, and otherwise marks the path's
binding managed before it writes the plan. Admission snapshot, registration
verification, and registry insertion SHALL hold the dispatch read guard so
that comparison and insertion are atomic relative to every supported
publication. Registration SHALL verify that the path's current plan
fingerprint matches the plan used during upgrade authentication and that
the current authentication snapshot is equivalent to the one taken before
authentication, and SHALL refuse registration (no registry insert) and
close with 1008 on a mismatch. Provider registry mutation does not take the
dispatch guard; a provider change racing registration SHALL be detected by
the first re-check tick.

A managed path is a path whose binding `finish_start` published with a
compiled security context, or that received any `publish_path_policy`
publication; only a later start without a security context clears the
marker. A managed path SHALL NOT admit a new connection while its
`path_policies` entry is absent (fail closed, 403). A legacy unplanned
endpoint (never managed) SHALL keep the existing Public pass-through.

The authentication snapshot of a protected (`Authenticated` or
`Authorized`) plan SHALL consist of the plan's `provider_ref`, the
`Arc<ProviderEntry>` it resolves to in the context's provider registry
(retained and compared with `Arc::ptr_eq`), and the plan's
`audience_binding` as the single binding identity — there is no fallback
to the resolved provider entry's binding. Present audience bindings SHALL
compare as order- and duplicate-insensitive sets within the authentication
snapshot only; an absent binding
(`None`) and a present empty binding (`Some(empty)`) SHALL NOT be
equivalent. That set normalization SHALL NOT extend to the plan
fingerprint or to `enforce_dispatch`: both compare the raw binding with
exact equality, so an in-place publication that only reorders or duplicates
the plan's audience vector yields a different plan fingerprint, re-checks
the connection, and fails the exact binding equality against the admitted
carrier, closing it with 1008. `provider_ref` SHALL compare exactly; a different provider
entry instance SHALL NOT be equivalent, even with equal content. A context
whose plan `audience_binding` is absent while its resolved provider entry
declares an audience binding is inconsistent: the authentication snapshot
SHALL be absent for that context (fail closed), the upgrade handler SHALL
refuse that upgrade with 401 Unauthorized before credential extraction and
authentication (`camel_auth::kernel_authenticate` is not reached) and SHALL
register no connection, and re-check treats an established connection's
snapshot as non-equivalent to it. A
connection's admitted snapshot SHALL be taken from the admission context
before authentication and SHALL NOT be overwritten afterwards.

For an established connection, an absent policy entry, an absent plan, or a
`Public` plan SHALL NOT close the connection (consumer stop owns teardown),
and these observations SHALL NOT overwrite the admitted snapshot — a
protected → absent/Public → identical protected sequence retains a
still-valid carrier.

On every re-check tick whose current plan is protected, whether or not the
plan fingerprint changed, the connection SHALL resolve the current
authentication snapshot against the current context's providers and SHALL
close with WebSocket close code 1008 when it has no carrier, when the
providers or the provider are missing (fail closed), or when the current
snapshot is not equivalent to the admitted snapshot (the existing carrier
cannot be re-authenticated or re-bound without the credential). When the
snapshots are equivalent and the plan fingerprint differs from the last
observed one, the connection SHALL be checked with `enforce_dispatch` plus,
for `Authorized`, the plan policy `evaluate` against an empty admission
Exchange carrying `CamelWsPath`, `CamelWsRemoteAddress`, and the stored
principal. An evaluation episode starts when the first differing
fingerprint is observed and carries one bounded 2 s budget: a superseding
snapshot detected during evaluation SHALL abort the in-flight evaluation
and evaluate the latest snapshot within the episode's remaining budget
(repeated replacements SHARE the budget and SHALL NOT extend it). A
timeout, budget exhaustion, evaluation error, `Denied`, or any
non-`Granted` decision SHALL close the connection with code 1008. An
evaluation result SHALL be applied only if the current plan fingerprint
still equals the evaluated snapshot and the current authentication snapshot
is still equivalent to the admitted snapshot; a stale result SHALL be
discarded (a stale grant SHALL NEVER keep the socket open) and the current
snapshot judged under the remaining budget. A granted decision under the
current snapshot SHALL keep the connection open and record the new
last-observed plan snapshot while retaining the admitted snapshot.

The revocation close decision (registry key removal and gate close, under
the same per-connection gate/cutoff contract as the connection lifetime)
SHALL occur within at most one tick (1 s) plus the 2 s episode budget;
socket teardown adds at most the bounded close deadline (1 s). A policy
closure SHALL initiate no application write starting after the gate closes
and SHALL follow the lifetime close contract (1008 when idle and accepted
within the bound, otherwise disconnect). It SHALL increment `e:ws:authz`
and emit a warning log without principal claims. Connections that still
satisfy the new plan — including a semantically equivalent replacement plan
whose raw plan fields are equal and whose provider entry instance is the
same — SHALL remain open and continue to receive server pushes. The plan comparison SHALL retain the compared policy `Arc`
instance (no bare-address identity reuse). This requirement covers in-place
publication on a live binding; ordinary route file reload retains its
stop/start teardown (close code 1001). In the scenarios of this
requirement, "closes with close code 1008" means the close decision removed
the connection from the registry and the writer was idle with a sink that
accepted the close frame within the bounded close deadline; otherwise the
same decision yields a disconnect without 1008.

#### Scenario: swap to a stricter role plan closes the connection with 1008

- **GIVEN** a server-mode `ws:` route with an `Authorized` plan requiring
  role `otro` and a connected client whose token principal holds `otro`
- **WHEN** the path policy is published in place with an `Authorized` plan
  requiring a role the principal does not hold
- **THEN** within one re-check tick plus the evaluation budget the
  connection closes with close code 1008 and is removed from the path's
  `WsConnectionRegistry`

#### Scenario: Public-to-protected swap closes the connection with 1008

- **GIVEN** an established connection admitted under a `Public` plan (no
  carrier)
- **WHEN** the path policy is published in place as an `Authenticated` or
  `Authorized` plan
- **THEN** the connection closes with close code 1008 and is removed from
  the registry

#### Scenario: provider or effective audience binding change closes the connection

- **GIVEN** an established connection admitted under a protected plan
- **WHEN** the provider entry changes or the path policy is published in
  place with a plan whose `provider_ref` or raw `audience_binding` differs
  from the admitted plan binding (the plan's `audience_binding` is the
  effective binding; there is no provider fallback, and an order-only
  reordering is not equivalent)
- **THEN** the non-equivalent connection closes with close code 1008 and is
  removed from the registry

#### Scenario: plan audience override masking a provider binding tightening

- **GIVEN** an established connection admitted under a protected plan whose
  present empty audience binding (`Some(empty)`) is its binding identity
  while its resolved provider entry declares a non-empty audience binding
- **WHEN** the path policy is published in place with `audience_binding:
  None` and the same provider entry
- **THEN** the provider binding is not inherited; the published context is
  inconsistent, its authentication snapshot is absent, and the connection
  closes with close code 1008 and is removed from the registry

#### Scenario: in-place audience reordering closes the connection with 1008

- **GIVEN** an established connection admitted under a protected plan whose
  raw audience binding is `["api", "web"]`
- **WHEN** the path policy is published in place with the same audiences
  reordered to `["web", "api"]` and the same provider entry
- **THEN** the plan fingerprint changes and the dispatch exact-binding check
  fails, so the connection closes with close code 1008 and is removed from
  the registry (set normalization applies only to the authentication
  snapshot, not to dispatch equality)

#### Scenario: reloading an established connection into an inconsistent context closes it with 1008

- **GIVEN** an established connection admitted under a consistent protected
  plan whose binding matches its provider entry
- **WHEN** the path policy is published in place with a context whose plan
  `audience_binding` is absent while its resolved provider entry declares an
  audience binding
- **THEN** the connection closes with close code 1008 and is removed from
  the registry

#### Scenario: inconsistent plan-absent bound-provider admission fails closed

- **GIVEN** a path whose security context has a plan with `audience_binding:
  None` and a provider entry that declares an audience binding
- **WHEN** a client attempts an upgrade with a valid credential
- **THEN** the upgrade is rejected with 401 Unauthorized and no connection is
  registered

#### Scenario: protected-absent-protected sequence keeps a valid carrier

- **GIVEN** an established connection admitted under a protected plan
- **WHEN** the path policy entry is removed (or replaced by a `Public`
  plan) and later restored to the identical protected plan
- **THEN** the connection remains open throughout because the original
  admitted binding is retained

#### Scenario: equivalent policy replacement leaves the connection open

- **GIVEN** an established connection admitted under an `Authorized` plan
- **WHEN** the path policy is published in place with a semantically
  equivalent plan that still grants the connection's principal
- **THEN** the connection remains open, stays in the registry, and still
  receives server pushes

#### Scenario: absent policy entry leaves an established connection open

- **GIVEN** an established connection on a managed path whose policy entry
  is removed without removing the dispatch entry
- **WHEN** the next re-check tick runs
- **THEN** the connection remains open and registered

#### Scenario: managed path with a missing plan rejects a new admission

- **GIVEN** a managed path (its published binding carried a security
  context) whose `path_policies` entry is absent while the dispatch entry
  remains
- **WHEN** a client attempts a new upgrade
- **THEN** the upgrade is refused with 403 and no connection is registered;
  a legacy unplanned path (no security context ever published) still passes
  through as Public

#### Scenario: stuck policy evaluation exhausts the episode budget and closes 1008

- **GIVEN** an established connection whose path policy is published in
  place with a plan whose `evaluate` does not complete
- **WHEN** the 2 s evaluation episode budget expires
- **THEN** the connection closes with close code 1008, is removed from the
  registry, and no new application write starts

#### Scenario: replacement during a pending evaluation is not bypassed by a stale grant

- **GIVEN** a policy evaluation in flight for plan A that would grant the
  connection
- **WHEN** plan B is published before the evaluation resolves
- **THEN** the in-flight evaluation is superseded, the stale result for
  plan A is discarded, and the connection is judged against plan B within
  the shared episode budget

#### Scenario: plan replaced during authentication refuses registration

- **GIVEN** an upgrade that authenticated against plan A
- **WHEN** plan B is published under the dispatch write guard before the
  connection registers
- **THEN** registration comparison under the dispatch read guard fails, the
  connection is not inserted into the registry, and closes with close code
  1008

#### Scenario: provider-only change behind identical plan fields closes the connection

- **GIVEN** an established connection admitted under a protected plan whose
  `provider_ref` resolves to provider entry E
- **WHEN** a context with identical plan fields is published in place whose
  providers resolve that `provider_ref` to a different entry (for example
  one with a tighter audience binding), or `register` replaces E in the same
  provider registry without any publication
- **THEN** within one re-check tick the connection leaves the registry and
  closes with close code 1008

#### Scenario: provider replaced during authentication refuses registration

- **GIVEN** an upgrade whose authentication snapshot resolved provider
  entry E
- **WHEN** the provider registry replaces E before the connection registers
- **THEN** registration finds a non-equivalent authentication snapshot,
  the connection is not inserted into the registry, and it closes with
  close code 1008

#### Scenario: first publication on a legacy path marks it managed

- **GIVEN** a legacy unplanned path (started without a security context)
- **WHEN** a protected plan is published with
  `WsAppState::publish_path_policy` and its `path_policies` entry is later
  removed while the dispatch entry remains
- **THEN** a new upgrade is refused with 403 and no connection is
  registered; `publish_path_policy` on a path with no dispatch entry
  returns `false` and writes nothing

### Requirement: Per-frame policy denial keeps the connection open

A per-frame policy denial in the route's `SecurityPolicyLayer` SHALL NOT
close the server-mode WebSocket connection. Content-dependent denials are
per-message; the socket stays registered and continues to receive server
pushes. This is an accepted residual (no close-on-deny for inbound frames).

#### Scenario: denied inbound frame leaves the socket usable

- **GIVEN** a connected server-mode client admitted under an `Authorized`
  plan whose policy denies a non-empty frame body
- **WHEN** the client sends a frame and the policy evaluates to `Denied` on
  the resulting route Exchange
- **THEN** the connection is not closed, remains in the registry, and still
  receives a subsequent broadcast

