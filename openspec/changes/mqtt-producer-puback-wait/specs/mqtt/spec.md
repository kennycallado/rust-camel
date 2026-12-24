## ADDED Requirements

### Requirement: MQTT producer optional publish confirmation

The MQTT producer SHALL support an opt-in `confirmPublish` option (URI
parameter `confirmPublish=true`, default `false`): when enabled and the
resolved outbound QoS is 1, a publish SHALL be reported successful only
after the broker returns PUBACK for it; when enabled and the resolved QoS
is 2, a publish SHALL be reported successful only after the broker
completes the QoS 2 exchange with PUBCOMP (not merely PUBREC). This
confirmation is broker protocol confirmation, not subscriber delivery.
QoS 0 publishes SHALL NOT wait for any confirmation regardless of the
option, and with `confirmPublish=false` (default) QoS 1/2 publishes SHALL
keep the existing fire-and-forget behavior (success once enqueued).

#### Scenario: QoS 1 publish succeeds after PUBACK

- **GIVEN** a producer endpoint with `confirmPublish=true` connected to a broker that answers every QoS 1 publish with PUBACK
- **WHEN** a QoS 1 publish is awaited
- **THEN** the publish future resolves with success and the broker received exactly one PUBLISH for the exchange

#### Scenario: QoS 2 publish completes only on PUBCOMP

- **GIVEN** a producer endpoint with `confirmPublish=true` connected to a broker that answers the QoS 2 publish with PUBREC but withholds PUBCOMP after PUBREL
- **WHEN** a QoS 2 publish is awaited with a short `publishAckTimeoutMs`
- **THEN** the publish fails with the confirmation-timeout error and never reports success from PUBREC alone

#### Scenario: QoS 2 publish answered with PUBACK is not success

- **GIVEN** a producer endpoint with `confirmPublish=true` connected to a broker that answers a QoS 2 PUBLISH with PUBACK
- **WHEN** the QoS 2 publish is awaited
- **THEN** it fails with a `CamelError::ProcessorError` naming the mismatched acknowledgment and is never reported as success

#### Scenario: QoS 2 publish succeeds after PUBCOMP

- **GIVEN** a producer endpoint with `confirmPublish=true` connected to a broker that completes the QoS 2 exchange (PUBREC and PUBCOMP)
- **WHEN** a QoS 2 publish is awaited
- **THEN** the publish future resolves with success after PUBCOMP

#### Scenario: QoS 0 never waits

- **GIVEN** a producer endpoint with `confirmPublish=true`
- **WHEN** a QoS 0 publish is awaited against a broker that sends no acknowledgments
- **THEN** the publish resolves with success without waiting for any PUBACK/PUBCOMP

#### Scenario: Default keeps fire-and-forget

- **GIVEN** a producer endpoint without `confirmPublish` (default) connected to a broker that withholds PUBACK for QoS 1 publishes
- **WHEN** a QoS 1 publish is awaited
- **THEN** the publish resolves with success once enqueued, without broker confirmation

### Requirement: MQTT producer confirmation bounded wait

The MQTT producer confirmation wait SHALL be bounded by `publishAckTimeoutMs`
(URI parameter, milliseconds, default `30000`, validated greater than zero).
For a confirmed publish the bound SHALL start at `Service::call` entry and
cover its entire wait — in-flight permit acquisition, admission into the
client request channel, and the PUBACK/PUBCOMP wait — so a confirmed publish
cannot block indefinitely before its deadline starts, including when
fire-and-forget publishes occupy all in-flight permits. The producer SHALL
report success only when the required confirmation (PUBACK for QoS 1,
PUBCOMP for QoS 2) is observed strictly within the bound: because a wrapped
future may complete after the deadline has already passed, any phase result
observed at or after expiration SHALL be rejected and reported as the
bounded-wait failure (fail-closed). When the broker fails to send the
required confirmation within the bound, or the tracked publish fails
(fresh-session reset after reconnect, driver shutdown), the publish SHALL
fail with a descriptive `CamelError::ProcessorError`; no confirmed publish
SHALL hang indefinitely waiting for confirmation. The error means no broker
confirmation within the bound; delivery after a failure is UNKNOWN: a
publish that failed during permit acquisition was never sent, and once
channel admission has been attempted the publish may never have been
delivered, may have been delivered once, or may be delivered more than once
via client retransmission across reconnects (a channel send can complete
concurrently with the expiration result and cannot be revoked on drop). The
component SHALL NOT retry the publish at the route level and SHALL NOT
close the connection on a confirmation failure; the in-flight permit of a
failed, timed-out, or cancelled publish SHALL be released so later
publishes can proceed, and a pending publish that failed on a fresh-session
reset SHALL NOT be re-sent to the broker by the client session.

#### Scenario: Withheld PUBACK times out with error

- **GIVEN** a producer endpoint with `confirmPublish=true` and `publishAckTimeoutMs=300` connected to a broker that withholds PUBACK
- **WHEN** a QoS 1 publish is awaited
- **THEN** the publish fails within a bounded margin of 300 ms with a `CamelError::ProcessorError` naming the missing PUBACK and the configured timeout

#### Scenario: Confirmation observed after expiration is rejected

- **GIVEN** the producer's deadline-first accept/reject decision evaluated with an inner result ready
- **WHEN** a ready success and a ready error (e.g. `SessionReset`) are assessed at or after expiration
- **THEN** both are reported as the bounded-wait failure; the same success before expiration is reported as success, and the same error before expiration is reported as the confirmation-failure error

#### Scenario: Saturated offline broker still bounds admission

- **GIVEN** a producer endpoint with `confirmPublish=true` and a short `publishAckTimeoutMs` connected to a broker that accepts the connection but withholds CONNACK (rumqttc's protocol window of 100 exceeds the client request channel capacity of 16, so the channel binds first)
- **WHEN** a first wave of 16 concurrent confirmed publishes fills the request channel and exhausts the in-flight permits and then times out, and a second wave of 16 concurrent confirmed publishes is awaited
- **THEN** the first wave fails within its shared deadline, the second wave acquires the released permits and fails within its shared deadline while blocked on channel admission, no publish hangs indefinitely, and the broker received no PUBLISH packet

#### Scenario: Confirmed publish fails bounded when fire-and-forget callers hold all permits

- **GIVEN** a producer endpoint with `confirmPublish=true` connected to a broker that withholds CONNACK; 16 fire-and-forget QoS 0 publishes complete enqueue (filling the request channel and releasing their permits), then 16 further QoS 0 publishes block on channel admission holding every in-flight permit, staged before the confirmed call
- **WHEN** a confirmed QoS 1 publish is awaited
- **THEN** the confirmed publish fails within its deadline while the fire-and-forget callers remain pending, and it does not hang behind them

#### Scenario: Broker drop fails pending publishes and releases permits

- **GIVEN** a producer endpoint with `confirmPublish=true` and the default `cleanSession=true` connected to a broker that CONNACKs, receives the publishes, and drops the connection without acknowledging them, with 16 concurrent confirmed publishes exhausting all in-flight permits
- **WHEN** the client reconnects and the fresh CONNACK arrives before the deadline
- **THEN** every pending publish fails with the confirmation-failure error (fresh-session reset), no failed publish is re-sent to the broker afterwards, the broker received the publishes in request order, and a further publish completes normally only because a permit was released

#### Scenario: Zero timeout rejected by validation

- **GIVEN** an endpoint config with `publishAckTimeoutMs=0`
- **WHEN** endpoint validation runs
- **THEN** validation fails with a config error

#### Scenario: Burst beyond in-flight cap does not deadlock

- **GIVEN** a producer endpoint with `confirmPublish=true` connected to a broker that PUBACKs every QoS 1 publish
- **WHEN** 20 concurrent QoS 1 publishes are awaited (more than the 16-permit in-flight cap)
- **THEN** all 20 publishes complete with success in bounded time, the broker receives all 20 publishes, and no publish hangs

#### Scenario: Cancelled publish releases its permit to a progressing caller

- **GIVEN** a producer endpoint with `confirmPublish=true` connected to a broker that withholds PUBACK for 16 in-flight confirmed publishes whose deadlines are long enough that none expires during the test, exhausting all permits, and a 17th publish with a unique topic blocked on permit acquisition
- **WHEN** one in-flight publish future is dropped before confirmation
- **THEN** its permit is released, the 17th publish acquires it, the broker observes and PUBACKs the uniquely identified publish, the 17th publish completes with success before any other permit expires, and the producer drops cleanly on shutdown

### Requirement: MQTT producer confirmation URI parsing

The MQTT URI parser SHALL accept `confirmPublish` (values `true`/`false`,
anything else rejected as a config error, default `false`) and
`publishAckTimeoutMs` (a non-negative integer, default `30000`), consistent
with the existing camelCase MQTT URI parameters. Both options SHALL be
registered in the component metadata catalog (the MQTT descriptor's URI
options with their defaults) so route configuration lint accepts them
as known options.

#### Scenario: URI params parse and validate

- **GIVEN** the URI `mqtt://broker/out?confirmPublish=true&publishAckTimeoutMs=250`
- **WHEN** the URI is parsed
- **THEN** the endpoint config has `confirm_publish == true` and `publish_ack_timeout_ms == 250`

#### Scenario: New options are known to the component catalog

- **GIVEN** the MQTT component metadata descriptor
- **WHEN** the route configuration lint resolves `confirmPublish` and `publishAckTimeoutMs` options on an mqtt endpoint
- **THEN** both are recognized as known options with their defaults and no unknown-option diagnostic is raised

#### Scenario: Invalid option values rejected

- **GIVEN** a URI with `confirmPublish=maybe` or `publishAckTimeoutMs=abc`
- **WHEN** the URI is parsed
- **THEN** parsing fails with a config error naming the invalid parameter
