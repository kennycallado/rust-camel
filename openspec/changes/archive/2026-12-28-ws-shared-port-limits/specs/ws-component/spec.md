## ADDED Requirements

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
