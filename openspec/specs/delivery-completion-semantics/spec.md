# delivery-completion-semantics Specification

## Purpose
TBD - created by archiving change delivery-completion-contract. Update Purpose after archive.
## Requirements
### Requirement: Delivery completion stage vocabulary

The contract SHALL define five completion stages: S0 accepted/queued, S1
broker-acknowledged/confirmed, S2 delivered/consumed, S3 route-succeeded, and
S4 acked/committed. S4 SHALL distinguish S4-requested (an enqueue with no broker
result: MQTT queued acknowledgement, Kafka asynchronous commit request,
`commit_async()`) from S4-completed (a settlement with an observed successful
result: Kafka `commit()` success, JMS acknowledgement executing successfully).
A JMS terminal decision is not evidence that settlement succeeded; a failed or
uncertain settlement SHALL NOT be recorded as S4-completed and SHALL fail the
stream. Evidence and outcome SHALL be separate: a component SHALL name the
stage its success signal proves and SHALL NOT claim a later stage than its
protocol observed. S1 SHALL require a broker-protocol acknowledgement; a JMS
provider send return is provider acceptance and SHALL NOT be named S1. Kafka
`acks=0` success SHALL be S0, not S1. Route success (S3) SHALL mean the pipeline
returned `Ok` per ADR-0024 (`Completed`, `Stopped`, or a handled error) and
SHALL be independent of producer confirmation and consumer settlement.

#### Scenario: Producer success claims only the observed stage

- **GIVEN** an MQTT producer with default `confirmPublish=false` and a RabbitMQ producer with default publisher confirms
- **WHEN** a QoS 1 MQTT publish and a RabbitMQ publish each return success
- **THEN** the MQTT success proves S0 only and the RabbitMQ success proves S1

#### Scenario: Route success is independent of settlement

- **GIVEN** a RabbitMQ consumer delivery whose route returns `Ok` and whose `basic_ack` frame write fails
- **WHEN** the consumer reports the route and disposition results
- **THEN** the route result is S3 success and the consumer records no `consume` success observation for the undisposed delivery

#### Scenario: Provider acceptance is not broker confirmation

- **GIVEN** a JMS producer send whose bridge returns `SendResponse` with `JMSMessageID` `id-1`
- **WHEN** the stage is classified
- **THEN** the stage is provider acceptance only, with no S1 broker confirmation and no S4 settlement

#### Scenario: Kafka acks zero is S0

- **GIVEN** a Kafka producer with `acks=0`
- **WHEN** the send returns success
- **THEN** the stage is S0 local send and no S1 broker acknowledgement is claimed

#### Scenario: Failed JMS settlement is not S4-completed

- **GIVEN** a JMS delivery whose route returns `Ok` and whose `msg.acknowledge()` throws
- **WHEN** the bridge settles the delivery
- **THEN** the result is uncertain, the stream fails, and the stage is not recorded as S4-completed

### Requirement: MQTT producer completion semantics

The MQTT producer SHALL report success at S0 when `confirmPublish` is absent or
`false` (default), regardless of QoS. With `confirmPublish=true` and a resolved
QoS of 1, a publish SHALL succeed only after PUBACK. With a resolved QoS of 2,
a publish SHALL succeed only after PUBCOMP; PUBREC alone and a PUBACK for a
QoS 2 publish SHALL NOT be success. A QoS 0 publish SHALL NOT wait for any
confirmation and the `publishAckTimeoutMs` deadline SHALL apply only to
confirmed QoS 1 and QoS 2 publishes. One `publishAckTimeoutMs` deadline
(default `30000`, greater than zero) SHALL start at `Service::call` entry and
cover permit acquisition, request-channel admission, and the confirmation wait.
A result observed at or after the deadline SHALL fail. A failure during permit
acquisition SHALL be classified not sent. Once request-channel admission has
been attempted, a failure SHALL be classified delivery unknown (a channel send
can complete concurrently with expiry and cannot be revoked on drop; a resumed
session can also retransmit). A failed or timed-out confirmed publish SHALL
release its in-flight permit, SHALL NOT close the connection, and SHALL NOT be
retried by the component. A validation failure SHALL issue zero send attempts.

#### Scenario: Default fire-and-forget is acceptance only

- **GIVEN** an MQTT producer with no `confirmPublish` option and a broker that withholds PUBACK
- **WHEN** a QoS 1 publish with topic `orders` is awaited
- **THEN** it resolves success after enqueue (S0) and the contract classifies delivery as unknown

#### Scenario: Confirmed QoS 1 succeeds on PUBACK

- **GIVEN** an MQTT producer with `confirmPublish=true` and a broker that answers a QoS 1 publish with PUBACK
- **WHEN** the publish is awaited
- **THEN** it resolves success after the PUBACK and not before

#### Scenario: Confirmed QoS 2 succeeds only on PUBCOMP

- **GIVEN** an MQTT producer with `confirmPublish=true`, `publishAckTimeoutMs=300`, and a broker that answers PUBREC and withholds PUBCOMP
- **WHEN** a QoS 2 publish is awaited
- **THEN** it fails with the confirmation-timeout `ProcessorError` naming `300ms` within 1 s of call entry and never succeeds from PUBREC alone

#### Scenario: Expiry during permit acquisition is not sent

- **GIVEN** an MQTT producer with `confirmPublish=true` and `publishAckTimeoutMs=300`, all 16 in-flight permits held by fire-and-forget callers, and a confirmed publish blocked on permit acquisition
- **WHEN** the confirmed publish is awaited
- **THEN** it fails within 1 s of call entry with the bounded-wait `ProcessorError` naming `300ms` and the contract classifies the result as not sent

#### Scenario: Expiry after channel admission is unknown

- **GIVEN** an MQTT producer with `confirmPublish=true` and `publishAckTimeoutMs=300` whose publish passed permit acquisition and attempted request-channel admission against a broker that withholds CONNACK and PUBACK
- **WHEN** the publish fails at the deadline
- **THEN** the contract classifies the result as delivery unknown and notes that a resumed session can duplicate

#### Scenario: Timeout keeps connection and does not retry

- **GIVEN** an MQTT producer with `confirmPublish=true`, a broker that observes the PUBLISH and withholds PUBACK, and a stable connection for the bounded test window
- **WHEN** an admitted publish times out and the call returns the confirmation-timeout `ProcessorError`
- **THEN** the connection stays open, the in-flight permit is released, and the broker observes exactly one PUBLISH from the component for that exchange

#### Scenario: Validation failure has zero send attempts

- **GIVEN** an MQTT producer and an exchange with string `CamelMqttQos` value `"9"`
- **WHEN** the publish is called
- **THEN** it fails with `CamelError::Config` and the broker receives zero PUBLISH packets for that exchange; a numeric header value instead falls back to the endpoint QoS

#### Scenario: QoS 0 never waits

- **GIVEN** an MQTT producer with `confirmPublish=true` and a broker that sends no acknowledgements
- **WHEN** a QoS 0 publish is awaited
- **THEN** it resolves success within 1 s without waiting for PUBACK or PUBCOMP

### Requirement: RabbitMQ producer completion semantics

The RabbitMQ producer SHALL always enable publisher confirms and SHALL report
success at S1 only when a broker confirm verdict (`Ack(None)`) is observed
within `confirmTimeout` (default `5000` ms). A confirm timeout or a confirm nack
SHALL fail the exchange. With `mandatory=true`, an unroutable publish returned
by the broker SHALL fail the exchange naming the exchange and routing key.
Connection acquisition while disconnected SHALL be bounded by 2 s
(`PUBLISH_DISCONNECTED_BOUND`), and fresh confirm-channel preparation
(`channel.open` + `confirm.select`) SHALL be bounded by 10 s
(`PRODUCER_OPEN_BOUND`); both happen before `basic_publish`, so their failure
means not sent. Confirm cleanup SHALL differ by lane: a cached InOnly
(`mandatory=false`) confirm timeout after `basic_publish` invalidates the cache
entry and attempts a best-effort channel close bounded by 1 s; a dedicated
`mandatory=true` channel is closed after its result with the same best-effort
1 s attempt; an InOut shared direct reply-to lane retires its confirm
accounting on timeout without an explicit channel close. The 1 s close is a
best-effort attempt and not a guarantee that the close completes. For InOut,
lane admission before publish SHALL be bounded by `confirmTimeout`; a lane
timeout means the request was not published, a retired lane SHALL return
`RabbitError::Disconnected`, and a post-publish confirm timeout means delivery
unknown. Lane admission timeout and post-publish confirm timeout both return
`ConfirmTimeout`, but only the post-publish case leaves delivery unknown. A broker `Nack` or `basic.return` SHALL be an explicit
negative verdict, not unknown. The producer SHALL NOT retry a publish at route
level. After a successful InOut request confirm, the reply wait SHALL be
bounded separately by `replyTimeout` (default `30000` ms).

#### Scenario: Confirm within bound is success

- **GIVEN** a RabbitMQ producer with default `confirmTimeout=5000`, the effective `rabbitmq` component metrics switch enabled, and a broker that confirms the publish
- **WHEN** the exchange is sent
- **THEN** it returns success after the confirm and exactly one `("rabbitmq","publish","success")` observation is recorded

#### Scenario: Cached channel confirm timeout is unknown and best-effort closed

- **GIVEN** a RabbitMQ producer with default `mandatory=false`, `confirmTimeout=1000`, and a broker that stalls the confirm after accepting the publish
- **WHEN** the exchange is sent
- **THEN** it fails with a confirm-timeout error, the cached channel is invalidated, a bounded close attempt of at most 1 s is issued, and the contract classifies delivery as unknown

#### Scenario: Mandatory channel confirm timeout is unknown and best-effort closed

- **GIVEN** a RabbitMQ producer with `mandatory=true`, `confirmTimeout=1000`, and a broker that stalls the confirm after accepting the publish
- **WHEN** the exchange is sent
- **THEN** it fails with a confirm-timeout error, its dedicated channel gets a bounded close attempt of at most 1 s, and the contract classifies delivery as unknown

#### Scenario: Disconnected bound is not sent

- **GIVEN** a RabbitMQ producer whose broker connection stays down for more than 2 s
- **WHEN** the exchange is sent
- **THEN** it fails within the bounded wait before `basic_publish` and the contract classifies the result as not sent

#### Scenario: Channel preparation bound is not sent

- **GIVEN** a RabbitMQ producer whose `channel.open` plus `confirm.select` exchange does not complete within 10 s
- **WHEN** the exchange is sent
- **THEN** it fails before `basic_publish` and the contract classifies the result as not sent

#### Scenario: Mandatory unroutable publish is an explicit negative verdict

- **GIVEN** a RabbitMQ producer with `mandatory=true`, the effective `rabbitmq` component metrics switch enabled, and a routing key with no bound queue
- **WHEN** the exchange is sent
- **THEN** it fails naming the exchange and routing key, the classification is an explicit negative verdict and not unknown, and exactly one `("rabbitmq","publish","failure")` observation is recorded

#### Scenario: InOut lane timeout is not sent

- **GIVEN** a RabbitMQ InOut producer with `mandatory=true` and `confirmTimeout=1000`, and a reply lane busy for the whole bound
- **WHEN** the request is attempted
- **THEN** it fails with `ConfirmTimeout`, zero `basic_publish` calls are issued, and the contract classifies the result as not sent

#### Scenario: InOut retired lane returns Disconnected

- **GIVEN** a RabbitMQ InOut producer with `mandatory=true` whose selected reply session is retired after it is acquired but before admission completes (an already-retired cached session is replaced before admission)
- **WHEN** the request is attempted
- **THEN** it fails with `RabbitError::Disconnected` and zero `basic_publish` calls are issued

#### Scenario: InOut post-publish confirm timeout is unknown

- **GIVEN** a RabbitMQ InOut producer with `confirmTimeout=1000`, a lane admitted, one `basic_publish` issued, and the confirm withheld for the bound
- **WHEN** the timeout fires
- **THEN** it fails with `ConfirmTimeout`, exactly one `basic_publish` occurred, and the contract classifies delivery as unknown

#### Scenario: InOut reply timeout leaves only the reply unknown

- **GIVEN** a RabbitMQ InOut request whose request confirm succeeds and whose reply exceeds `replyTimeout=30000`
- **WHEN** the exchange fails
- **THEN** the request is classified S1 confirmed and only the reply is unknown

### Requirement: JMS producer completion semantics

The JMS producer SHALL report success when the bridge `Send` RPC returns a
`SendResponse`, meaning provider acceptance after `MessageProducer.send`
returned; the producer SHALL NOT claim broker durability, S1, or S4. An
`INVALID_ARGUMENT` bridge rejection SHALL be a caller fault with no send
attempt and SHALL be classified not sent. Any gRPC transport error after the
send attempt SHALL leave delivery unknown; the producer SHALL attempt a channel
refresh and request a liveness probe through restart when the refresh fails,
and SHALL NOT retry the send. `JMSMessageID` SHALL be written to the exchange
only when `mapJmsHeaders=true` (default) and SHALL carry the provider-supplied
ID, or an empty string when the provider supplied none. The contract SHALL
record that `persistentDelivery`, `priority`, and `timeToLive` are exchange
metadata only while the bridge `SendRequest` carries no delivery-mode,
priority, or TTL field, so the provider default delivery mode applies.

#### Scenario: Bridge send return is provider acceptance

- **GIVEN** a JMS producer with default `mapJmsHeaders=true`, `persistentDelivery=true`, and a bridge that returns `JMSMessageID` `id-1`
- **WHEN** the send completes
- **THEN** the exchange carries `JMSMessageID=id-1` and the stage is provider acceptance only, not S1 or S4

#### Scenario: Header mapping disabled omits the message id

- **GIVEN** a JMS producer with `mapJmsHeaders=false` and a bridge that returns `JMSMessageID` `id-1`
- **WHEN** the send completes
- **THEN** the exchange carries no `JMSMessageID` header and the RPC still succeeds

#### Scenario: Caller fault never degrades to unknown

- **GIVEN** a JMS send whose headers contain a broker-rejected property name such as `X-Bad-Name`
- **WHEN** the bridge returns `INVALID_ARGUMENT` naming the property
- **THEN** the producer returns an error and the contract classifies the result as not sent

#### Scenario: Transport error leaves delivery unknown and is not retried

- **GIVEN** a JMS producer whose `Send` RPC fails with `UNAVAILABLE`
- **WHEN** the producer returns the error
- **THEN** the component issues exactly one send attempt, attempts a channel refresh, requests a liveness probe through restart when the refresh fails, and the contract classifies delivery as unknown

#### Scenario: Delivery mode option is metadata only

- **GIVEN** a JMS endpoint with `persistentDelivery=false`
- **WHEN** the producer sends a message
- **THEN** the exchange carries `JMSDeliveryMode=NON_PERSISTENT` and the bridge `SendRequest` carries no delivery-mode field

### Requirement: Kafka producer completion semantics

The Kafka producer SHALL set typed defaults `acks=all` and
`message.timeout.ms = requestTimeoutMs` (default `30000` ms). A publish SHALL
succeed at S1, or at S0 when `acks=0`, when the librdkafka delivery report
returns success within the effective `message.timeout.ms`, and SHALL then carry
`CamelKafkaRecordMetadata` with topic, partition, and offset. `requestTimeoutMs`
SHALL serve both the `FutureProducer::send` queue-full admission timeout and,
unless overridden through `rdkafka_config`, the `message.timeout.ms`
delivery-report bound: a queue-full rejection before enqueue is classified not
sent, while a delivery-report timeout after enqueue is classified delivery
unknown. Permit acquisition from the producer semaphore SHALL NOT be bounded by
`requestTimeoutMs`. A named-broker `rdkafka_config` TOML map applied after the
typed settings can override `acks`, `message.timeout.ms`, `enable.auto.commit`,
and `enable.idempotence` (reserved keys excluded). librdkafka retries within
`message.timeout.ms` SHALL NOT be described as idempotent; the component does
not enable the idempotent producer by default. The producer operation metric
SHALL use `component="kafka"` and `operation="produce"`.

#### Scenario: Acks all requires a delivery report

- **GIVEN** a Kafka producer with default `acks=all`, `requestTimeoutMs=30000`, the effective `kafka` component metrics switch enabled, and a broker that acknowledges the record
- **WHEN** the exchange is sent
- **THEN** success returns after the delivery report with `CamelKafkaRecordMetadata`, the stage is S1, and exactly one `("kafka","produce","success")` observation is recorded

#### Scenario: Queue-full rejection is not sent

- **GIVEN** a Kafka producer whose librdkafka producer queue stays full past `requestTimeoutMs=1000` after permit acquisition
- **WHEN** the exchange is sent
- **THEN** the send fails before enqueue and the contract classifies the result as not sent

#### Scenario: Delivery timeout after enqueue is unknown

- **GIVEN** a Kafka producer with `requestTimeoutMs=1000` and unreachable brokers after the record is enqueued
- **WHEN** the delivery report deadline expires
- **THEN** it fails with a `ProcessorError` naming the topic and the contract classifies delivery as unknown

#### Scenario: Acks zero does not claim broker confirmation

- **GIVEN** a Kafka producer with `acks=0`
- **WHEN** the send succeeds
- **THEN** the contract records S0 local send only and no S1 broker acknowledgement

#### Scenario: Internal retry is not idempotence

- **GIVEN** a Kafka producer with default configuration whose record is retried by librdkafka within `message.timeout.ms`
- **WHEN** the delivery report succeeds
- **THEN** the contract records that a duplicate record is possible because the component enables no idempotence by default

#### Scenario: Named broker overrides typed defaults

- **GIVEN** a named Kafka broker with `rdkafka_config = { acks = "1", "message.timeout.ms" = "5000" }`
- **WHEN** the producer client is built
- **THEN** the applied settings are `acks=1` and `message.timeout.ms=5000`, and the contract states that the typed defaults are overridable

### Requirement: MQTT consumer settlement semantics

With `ackMode=auto` (default) the MQTT consumer SHALL rely on route-independent
client ACK handling at receipt and SHALL submit the exchange with
fire-and-forget `send`. This ACK handling is not proof of broker settlement or
completion; route failure cannot trigger redelivery, while retained-session
client retransmission can still duplicate QoS 1/2 deliveries. With
`ackMode=manual` the consumer SHALL await route completion with `send_and_wait`
for received QoS 1/2 messages; a received QoS 0 message SHALL take the
fire-and-forget `send` path and SHALL never be acknowledged. On `Ok` it SHALL
enqueue PUBACK for received QoS 1 and PUBREC for received QoS 2. On route
failure in manual mode it SHALL return the error, enqueue no ack, and close the
connection; redelivery then occurs only for an unacknowledged QoS 1/2 message
in a retained session. Manual ack SHALL require `cleanSession=false` for QoS 1
and 2.

#### Scenario: Auto mode ACK handling is route-independent

- **GIVEN** an MQTT consumer with `ackMode=auto` and a route that fails on one QoS 1 delivery
- **WHEN** the delivery is processed
- **THEN** client ACK handling has already emitted PUBACK, the contract does not claim broker settlement, and duplicate deliveries are not excluded

#### Scenario: Manual mode acks only after route success

- **GIVEN** an MQTT consumer with `ackMode=manual`, `cleanSession=false`, and a route that returns `Ok` on a QoS 1 publish
- **WHEN** the publish is processed
- **THEN** PUBACK is enqueued only after the route returns `Ok`

#### Scenario: Manual mode pipeline failure closes without ack

- **GIVEN** an MQTT consumer with `ackMode=manual`, `cleanSession=false`, and a route that returns `Err` on a QoS 1 publish
- **WHEN** the publish is processed
- **THEN** the consumer returns the error, emits no PUBACK for that packet, and closes the connection

#### Scenario: Manual mode QoS 0 uses fire-and-forget dispatch

- **GIVEN** an MQTT consumer with `ackMode=manual` receiving a QoS 0 publish
- **WHEN** the route is slow and the publish is dispatched
- **THEN** the consumer submits with fire-and-forget `send` without awaiting route completion and emits no acknowledgement for that publish

### Requirement: RabbitMQ consumer settlement semantics

The RabbitMQ consumer SHALL submit each delivery with `send_and_wait` and apply
`basic_ack` only after route success. On route failure it SHALL apply
`basic_nack` with `requeue=true` only when `requeueOnFailure=true` (default
`false`, reject without requeue). A delivery whose connection generation no
longer matches SHALL be dropped with no disposition, and the broker redelivers
the unacknowledged message. A `ChannelClosed` route-transport loss SHALL
abandon the delivery with no disposition and close the consumer channel. Cancel
before completion SHALL abandon the route and close the channel so the broker
redelivers the unacknowledged message. `prefetch` (default `10`) SHALL bound
buffered unacked deliveries per channel and `concurrentConsumers` (default `1`)
SHALL run parallel engines. `CONSUMER_START_BOUND` (60 s) SHALL bound start
connection acquisition. Stop SHALL run two sequential aggregate
`CONSUMER_STOP_BOUND` budgets of 10 s each: first the engine join, then the
owned-channel close; the two budgets are sequential, not one shared deadline.
`RECONNECT_WAIT_BOUND` (2 s) SHALL bound each reconnect wait iteration, not
total recovery.

#### Scenario: Ack follows route success

- **GIVEN** a RabbitMQ consumer with default options, the effective `rabbitmq` component metrics switch enabled, and a route that blocks and then returns `Ok`
- **WHEN** the route completes
- **THEN** `basic_ack` is applied after the route success and exactly one `("rabbitmq","consume","success")` observation is recorded

#### Scenario: Default failure rejects without requeue

- **GIVEN** a RabbitMQ consumer with default `requeueOnFailure=false`, the effective `rabbitmq` component metrics switch enabled, and a failing route
- **WHEN** the delivery is processed
- **THEN** the consumer nacks with `requeue=false`, the message is not redelivered by default, and exactly one `("rabbitmq","consume","failure")` observation is recorded

#### Scenario: Requeue opt-in redelivers

- **GIVEN** a RabbitMQ consumer with `requeueOnFailure=true` and a failing route
- **WHEN** the delivery is processed
- **THEN** the consumer nacks with `requeue=true` and the broker redelivers with `rabbitmq.redelivered=true`

#### Scenario: Stale tag is dropped for redelivery

- **GIVEN** a RabbitMQ delivery dispatched before a connection generation change
- **WHEN** the route completes on the old generation
- **THEN** no ack or nack is sent for that tag, the broker redelivers the unacknowledged message, and no consume operation outcome is recorded

#### Scenario: ChannelClosed abandons without disposition

- **GIVEN** a RabbitMQ delivery whose route returns `ChannelClosed`
- **WHEN** the consumer engine observes it
- **THEN** the delivery receives no ack or nack, the consumer channel is closed, and the broker redelivers the unacknowledged message

#### Scenario: Stop uses two sequential aggregate ten-second budgets

- **GIVEN** a RabbitMQ consumer with two engines that do not exit on cancellation and one opened channel
- **WHEN** `stop()` runs
- **THEN** the engine join is bounded by 10 s, outstanding engines are aborted after that bound, and the owned-channel close then receives its own separate 10 s bound

### Requirement: JMS consumer settlement semantics

The JMS bridge consumer SHALL settle each delivery at the owner thread's
terminal decision: `COMMIT` acknowledges exactly once, a validated `ROLLBACK`
recovers the session without acknowledgement, and a cancel, stop, or disconnect
before the decision prevents acknowledgement and closes without session
recovery. A decision already taken SHALL stand even if
the response is lost. A terminal decision SHALL NOT prove settlement succeeded:
S4-completed requires the acknowledge call to succeed, and a settlement failure
SHALL leave the result uncertain and fail the stream without a speculative
retry. A stream drop before the decision SHALL neither recover the session nor
guarantee redelivery. Settlement SHALL NOT have a completion deadline.
`acknowledgementMode` and `transactionMode` SHALL NOT change bridge-managed
settlement. Message availability after rollback SHALL follow provider or broker
policy. Stop SHALL join each owned worker for 5 s, then abort it, with abort
authority over every worker. Durable queue reservations SHALL cap each
`JMSMessageID` at `JMS_MAX_DELIVERY_ATTEMPTS` (default `6`) within one journal
domain (`(directory, broker key, destination key)`); cross-process or
cross-host duplicates are bounded at N times the cap, where N is the number of
distinct journal domains consuming the queue within one retention window, and
broker-native redelivery or expiry limits take precedence where they fire
first. With the default cap of six, the seventh receipt SHALL take the terminal
reject-then-log policy: acknowledge once and log the message ID and count. Non-durable topic subscriptions keep a volatile counter that is not
crash-stable; durable topic subscriptions record no journal attempts. The
duplicate signal (`JMSMessageID` on a redelivered message) is visible on the
exchange only when `mapJmsHeaders=true`.

#### Scenario: Successful route commits once

- **GIVEN** a JMS consumer delivery whose route returns `Ok` and whose acknowledgement succeeds
- **WHEN** the completion is sent
- **THEN** the bridge acknowledges the message exactly once, records S4-completed, and a duplicate completion does not acknowledge again

#### Scenario: Failed route rolls back and recovers without acknowledgement

- **GIVEN** a JMS consumer delivery whose route returns `Err`
- **WHEN** the Rust consumer sends a validated `ROLLBACK`
- **THEN** the bridge recovers the session, emits no acknowledgement, and leaves the message available per provider policy

#### Scenario: Pre-decision stream drop neither recovers nor acknowledges

- **GIVEN** a JMS delivery with no terminal decision and a subscription stream that breaks before the decision
- **WHEN** the bridge observes the stream drop
- **THEN** it closes without acknowledging and without session recovery, and redelivery follows provider or broker policy

#### Scenario: Settlement failure stays uncertain

- **GIVEN** a JMS delivery whose route returns `Ok` and whose `msg.acknowledge()` throws
- **WHEN** the bridge settles the delivery
- **THEN** the stream fails without a second acknowledgement attempt and the result is uncertain, not S4-completed

#### Scenario: Cancel before decision prevents acknowledgement

- **GIVEN** a JMS delivery with no terminal decision yet
- **WHEN** the route is cancelled
- **THEN** the bridge closes the session without acknowledging and without session recovery, and the message remains available for redelivery per provider policy

#### Scenario: Stop joins workers for five seconds

- **GIVEN** a JMS consumer whose owned worker does not exit on cancellation
- **WHEN** `stop()` runs
- **THEN** the worker is joined for at most 5 s, aborted after the bound, and no worker remains detached

#### Scenario: Reservation cap is terminal within its journal domain

- **GIVEN** a queue message rolled back on six reservations under the default `JMS_MAX_DELIVERY_ATTEMPTS=6` and no earlier broker-native redelivery limit
- **WHEN** the bridge receives it a seventh time
- **THEN** it acknowledges once and logs the message ID and count at `error!` without forwarding to another destination
- **AND** across N distinct journal domains consuming the queue within one retention window, duplicates are bounded at N times the cap

#### Scenario: Durable topic subscriptions skip the journal

- **GIVEN** a topic consumer with both `clientId` and `subscriptionName` set
- **WHEN** it consumes and rolls back a message
- **THEN** no queue reservation journal record is written and the broker owns redelivery

### Requirement: Kafka consumer settlement semantics

The Kafka consumer SHALL disable broker auto-commit in both modes unless
overridden through `rdkafka_config`; when an override re-enables broker
auto-commit, broker commits become independent of route success and the
route-gated commit and replay rules in this requirement SHALL NOT hold. In auto
mode (`allowManualCommit=false`, default) it SHALL submit with `send_and_wait`
and request an asynchronous commit of `offset + 1` (S4-requested) only after
route success; a route failure or commit side-effect failure SHALL return an
error that terminates the consumer task so the record replays from the last
committed offset. In manual mode (`allowManualCommit=true`) it SHALL expose
`KafkaManualCommit` and SHALL NOT commit until the route calls `commit()` or
`commit_async()`; a later commit can advance past an earlier uncommitted record
so that record is not replayed. `commit()` SHALL wait for the commit result
(S4-completed on success), while `commit_async()` SHALL return after enqueue
without waiting for the broker result (S4-requested), and a full commit queue
can delay the enqueue. On shutdown the consumer SHALL clear its assignment,
unsubscribe, and drain the commit handler bounded by `commitTimeoutMs`
(default `10000` ms); the outer `stop()` joins the task for 10 s and then
aborts it, so a larger `commitTimeoutMs` can be preempted. `dlqTopic` and
`dlqMaxRetries` SHALL NOT be described as routing failed records while no
consumer path reads them.

#### Scenario: Auto mode commits after route success only

- **GIVEN** a Kafka consumer with default options, the effective `kafka` component metrics switch enabled, and a route that returns `Ok` for a record at `offset=5`
- **WHEN** the record is processed
- **THEN** an asynchronous commit request for `offset=6` follows route success and exactly one `("kafka","consume","success")` observation is recorded

#### Scenario: Route Ok with failed commit request records consume failure

- **GIVEN** a Kafka auto-mode consumer with the effective `kafka` component metrics switch enabled, a route that returns `Ok`, and a commit client whose asynchronous commit request fails
- **WHEN** the record is processed
- **THEN** the consumer returns the commit `ProcessorError`, terminates the task, and records exactly one `("kafka","consume","failure")` observation

#### Scenario: Route failure terminates the consumer for replay

- **GIVEN** a Kafka consumer with default options, broker auto-commit disabled, and a route that returns `Err` for a record
- **WHEN** the record is processed
- **THEN** no commit is requested, the consumer returns to route supervision, and the record replays from the last committed offset after restart

#### Scenario: Manual mode exposes the commit handle

- **GIVEN** a Kafka consumer with `allowManualCommit=true`
- **WHEN** a record is dispatched
- **THEN** the exchange carries a `KafkaManualCommit` extension and no offset commit occurs before the route commits

#### Scenario: commit waits for the commit result

- **GIVEN** a `KafkaManualCommit` handle and a commit handler whose broker commit is gated
- **WHEN** `commit()` is awaited and the gate is held for 200 ms
- **THEN** `commit()` stays pending until the gate releases, then returns the handler result, and the contract records S4-completed only on success

#### Scenario: commit_async returns before the broker result

- **GIVEN** a `KafkaManualCommit` handle and a commit handler whose broker commit is gated
- **WHEN** `commit_async()` is awaited while the gate is held
- **THEN** it returns `Ok` before the gate releases, the queued commit remains pending at the gated handler, and the contract records S4-requested

#### Scenario: Shutdown drain timeout is observed at the gated handler

- **GIVEN** a manual-commit Kafka consumer with `commitTimeoutMs=100` whose commit handler is blocked at a gated broker commit
- **WHEN** `stop()` runs and the gate is held for 1 s
- **THEN** the task-side drain logs the pending-commits-may-be-lost warning after the 100 ms bound while the handler is still gated, and the outer stop completes within its 10 s join bound

#### Scenario: DLQ options are not an implemented capability

- **GIVEN** a Kafka endpoint with `dlqTopic=failed` and `dlqMaxRetries=3` and a route that fails in auto mode
- **WHEN** the record is processed
- **THEN** the consumer terminates the route for replay and sends no record to `failed`

### Requirement: Failure uncertainty and duplicate contract

The contract SHALL classify a publish result as not delivered, confirmed, or
unknown. A pre-send validation or caller fault, an MQTT validation failure with
zero send attempts, a RabbitMQ disconnected or channel-preparation timeout
before `basic_publish`, an InOut lane admission timeout, and a Kafka queue-full
rejection before enqueue SHALL be not delivered. A RabbitMQ `basic.return` or
`Nack` SHALL be an explicit negative verdict, not unknown. A protocol
confirmation within its bound SHALL be confirmed. A timeout or transport
failure after the publish attempt SHALL be unknown: the message may be absent,
present once, or duplicated. No component SHALL resend a route publish; only
librdkafka internal retries exist and are not idempotent by default, and an
MQTT retained-session client retransmission can duplicate. Redelivery SHALL be
conditional per component: MQTT redelivers only an unacknowledged QoS 1/2
message in a retained session and never because of route failure in auto mode;
RabbitMQ default rejects without requeue; JMS leaves the message available per
provider policy and terminal-discards at the reservation cap; Kafka replays
from the committed offset, which a later manual commit can advance past an
earlier record. Duplicate signals SHALL be `CamelMqttDuplicate` for MQTT,
`rabbitmq.redelivered` for RabbitMQ, unchanged `JMSMessageID` for JMS (visible
on the exchange only when `mapJmsHeaders=true`), and topic, partition, and
offset for Kafka (no duplicate flag). Deduplication SHALL be the route's
responsibility.

#### Scenario: Unknown delivery is explicit

- **GIVEN** a confirmed MQTT QoS 1 publish whose `publishAckTimeoutMs=300` expired after channel admission, a RabbitMQ publish whose `confirmTimeout=1000` expired after `basic_publish`, a Kafka publish whose `requestTimeoutMs=1000` expired after enqueue, and a JMS send whose RPC returned `UNAVAILABLE`
- **WHEN** each call returns an error
- **THEN** the contract classifies all four as delivery unknown

#### Scenario: Caller fault is not unknown

- **GIVEN** an MQTT publish with string `CamelMqttQos` value `"9"`
- **WHEN** the call fails validation with `CamelError::Config`
- **THEN** the contract classifies the result as not delivered and the broker receives zero PUBLISH packets for that exchange

#### Scenario: RabbitMQ pre-publish timeout is not unknown

- **GIVEN** a RabbitMQ producer whose broker connection stays down for more than 2 s
- **WHEN** the call fails
- **THEN** the contract classifies the result as not delivered before `basic_publish`

#### Scenario: No route-level publish resend

- **GIVEN** a publish that fails after admission or enqueue on any of the four producers
- **WHEN** the exchange returns to the route error handler
- **THEN** the component issues no component-level resend, while librdkafka internal retries and MQTT retained-session client retransmission are permitted transport behaviors
- **AND** given a validation failure before any send attempt, zero attempts are issued

#### Scenario: Duplicate signals differ by component

- **GIVEN** a redelivered message on each of the four consumers with `mapJmsHeaders=true` on the JMS consumer
- **WHEN** the exchange reaches the route
- **THEN** MQTT carries `CamelMqttDuplicate`, RabbitMQ carries `rabbitmq.redelivered`, JMS carries the same `JMSMessageID`, and Kafka carries the same topic, partition, and offset with no duplicate flag

#### Scenario: Redelivery is conditional per component

- **GIVEN** a failing route on each consumer with default options
- **WHEN** the failure is processed
- **THEN** MQTT auto mode still has route-independent ACK handling, RabbitMQ rejects without requeue and does not redeliver, JMS recovers the session leaving availability to the provider, and Kafka restarts from the last committed offset

### Requirement: Observable signals contract

The contract SHALL name only signals the components emit today. RabbitMQ,
Kafka, and MQTT SHALL emit
`camel_component_operations_total{component,operation,outcome}` gated by the
effective per-component switch
(`enabled && component_overrides.get(component).unwrap_or(components)` resolved
from `[observability.metrics]`): RabbitMQ at `operation="publish"` and
`operation="consume"`, Kafka at `operation="produce"` and `operation="consume"`,
and MQTT at `operation="publish"` and `operation="consume"`. MQTT SHALL record
one `publish` outcome per returned producer publish result and one `consume`
outcome per completed consumer dispatch, with `outcome="success"` or
`outcome="failure"`. A dropped producer future and a cancelled dispatch SHALL
record no outcome, except that a confirmed publish (`confirmPublish=true`)
whose synchronous validation fails records `publish/failure` and
`e:mqtt:publish` before the future is returned; dropping that future does not
undo the observation. A failed MQTT observation SHALL also increment the error
family with `e:mqtt:publish` or `e:mqtt:consume`. MQTT SHALL record
`e:mqtt:reconnect-exhaustion` when the consumer reconnect policy is exhausted.
Kafka auto mode SHALL observe one
`consume` outcome per dispatched message on the combined route and
commit-request result (a route `Ok` with a failed commit request records
`consume/failure`), while manual mode SHALL observe the `consume` outcome on the
`ctx.send` dispatch result. The uniform family canon
(`component-metrics-emission`) still requires JMS to emit the family; JMS's
current absence SHALL be recorded as implementation evidence, not as an
exemption. Error-family labels SHALL remain observable when the component
switch is off. Pending and confirmed gauges SHALL be recorded as absent in all
four components and SHALL NOT be promised by this contract.

#### Scenario: RabbitMQ and Kafka operation outcomes

- **GIVEN** the effective component switch enabled for `rabbitmq` and `kafka`, a RabbitMQ publish completes successfully, and a Kafka produce completes successfully
- **WHEN** metrics are scraped
- **THEN** the scrape contains exactly one `("rabbitmq","publish","success")` and one `("kafka","produce","success")` observation

#### Scenario: MQTT and JMS current absence is evidence not exemption

- **GIVEN** the observable-signals requirement, the named MQTT tests `producer_records_publish_success_fire_and_forget`, `producer_records_publish_success_confirmed`, `producer_records_publish_failure_on_validation_error`, `producer_records_publish_failure_on_confirmation_timeout`, `producer_switch_off_suppresses_ops_but_keeps_error`, `consumer_records_consume_success_and_failure`, `consumer_records_consume_success_on_noack_dispatch`, `consumer_switch_off_suppresses_ops_but_keeps_error`, `reconnect_exhaustion_fails_loop_and_marks_startup_failed`, and `reconnect_exhaustion_after_ready_returns_err`, a source scan of `camel-component-jms` for `component_metrics`, and the JMS consumer error-label site in `crates/components/camel-jms/src/consumer.rs` that records `b-prime:jms:consumer-send`
- **WHEN** the MQTT test results, the JMS source scan results, and the JMS error-label site are checked
- **THEN** the named MQTT tests prove one `("mqtt","publish",outcome)` observation per returned publish result and one `("mqtt","consume",outcome)` observation per completed dispatch, with the component switch gating only the operations family (both switch-off tests keep their error-family entry) and the error-family labels `e:mqtt:publish` on a publish failure, `e:mqtt:consume` on a dispatch failure, and `e:mqtt:reconnect-exhaustion` on reconnect exhaustion (existing `b-prime:mqtt:*` labels remain), while the JMS `component_metrics` scan finds no `camel_component_operations_total` emission and the JMS consumer error-label site records `b-prime:jms:consumer-send`, so JMS absence remains implementation evidence and not an exemption, and the `component-metrics-emission` uniform family canon still applies to JMS

#### Scenario: Error family is not gated

- **GIVEN** an MQTT pipeline failure or a JMS consumer send failure with the component metrics switch off
- **WHEN** the failure is recorded
- **THEN** `b-prime:mqtt:pipeline-failed` or `b-prime:jms:consumer-send` is still recorded and the uniform component operations family is suppressed

#### Scenario: Pending and confirmed metrics are absent

- **GIVEN** the observable-signals requirement and a source scan for pending or confirmed gauges in all four components
- **WHEN** the metrics names are checked
- **THEN** the requirement states that no pending or confirmed metric exists today, names no metric for future use, and no gauge is found

### Requirement: Timeouts cancellation and shutdown contract

The contract SHALL bound and name each operation's wait and what the bound
covers. MQTT confirmed publish SHALL use the single deadline from
`Service::call` entry over permit acquisition, admission, and confirmation, for
confirmed QoS 1/2 only. RabbitMQ producer SHALL use `confirmTimeout` (InOut lane
admission and confirm), `replyTimeout` after a successful request confirm, the
2 s disconnected connection bound and 10 s channel-preparation bound before
`basic_publish`, and a best-effort 1 s channel close bound. RabbitMQ consumer
SHALL bound start acquisition at 60 s, run two sequential aggregate 10 s
`CONSUMER_STOP_BOUND` budgets (engine join, then owned-channel close), and
bound each reconnect wait iteration at 2 s. The MQTT consumer stop SHALL join
for 10 s then abort. JMS consumer SHALL have no completion deadline, SHALL
settle only on a terminal decision whose failure stays uncertain, and SHALL join
each owned worker for 5 s then abort. Kafka producer SHALL use
`requestTimeoutMs` for queue admission and, unless overridden, the delivery
report bound after enqueue, and SHALL leave permit acquisition unbounded. Kafka
consumer SHALL bound the commit drain by `commitTimeoutMs` inside the task, and
the outer 10 s stop join/abort CAN preempt a larger drain. A cancelled in-flight
publish after admission SHALL leave delivery unknown and SHALL release its
permit where one exists.

#### Scenario: MQTT deadline is fail-closed

- **GIVEN** a confirmed MQTT QoS 1 publish whose inner result is ready at or after the configured `publishAckTimeoutMs=300`
- **WHEN** the deadline-first decision is evaluated
- **THEN** both a ready success and a ready error are reported as the bounded-wait failure within 1 s of call entry

#### Scenario: RabbitMQ timeout invalidates the channel

- **GIVEN** a cached RabbitMQ confirm channel whose publish times out under `confirmTimeout=1000`
- **WHEN** the timeout fires
- **THEN** the cached channel is invalidated, a close attempt bounded by 1 s is issued, and a later publish uses a fresh channel

#### Scenario: JMS has no completion deadline

- **GIVEN** a JMS delivery whose route holds for a fixed 5 s and returns `Ok`, with no cancel, disconnect, stop, or shutdown
- **WHEN** the bridge holds the reservation during the 5 s interval
- **THEN** at 5 s the reservation is still pending and `COMMIT` then acknowledges once

#### Scenario: Kafka commit drain is bounded at the handler

- **GIVEN** a Kafka manual-commit consumer with a pending commit, `commitTimeoutMs=100`, and a commit handler blocked at a gated broker commit
- **WHEN** the consumer stops while the gate is held
- **THEN** the commit-handler drain logs pending commits as possibly lost after the 100 ms bound while the gate is still held

### Requirement: Backend capability matrix

The contract SHALL publish one capability matrix covering publish
confirmation, confirmation timeout, unroutable detection, delivery mode,
component-level publish retry, consumer ack after route, ack mode options,
redelivery on failure, duplicate signal, dead-letter or terminal policy,
idempotent producer, and pending or confirmed metrics for MQTT, RabbitMQ, JMS,
and Kafka. Each cell SHALL state the per-component value and an absent
capability SHALL be marked absent. The matrix SHALL be part of this capability
spec, not only of the design narrative.

| Capability | MQTT | RabbitMQ | JMS | Kafka |
|---|---|---|---|---|
| Publish broker confirmation | opt-in `confirmPublish=true` (QoS 1/2); default off | always | none (provider `send` return only) | per `acks` (default `all`); `acks=0` is S0 |
| Confirmation timeout | `publishAckTimeoutMs` 30000 | `confirmTimeout` 5000 | none | `requestTimeoutMs` 30000 after send |
| Unroutable publish detection | not applicable (topic model) | `mandatory=true` only | not applicable at send | not applicable (topic append) |
| Delivery mode option | QoS 0/1/2 (`qos` default 1) | `persistent` default true (mode 2) | `persistentDelivery` default true, not forwarded to bridge (gap) | n/a (replication via `acks`) |
| Component-level publish retry | none | none | none | none (librdkafka internal only) |
| Consumer ack after route | manual mode only; auto acks on receipt | yes, always | yes, always (bridge-managed) | auto commit after route; manual via handle |
| Consumer ack mode option | `ackMode` auto/manual; manual requires `cleanSession=false` for QoS 1/2 | n/a | `acknowledgementMode` accepted, ignored; `transactionMode=Session` warns | `allowManualCommit` default false |
| Redelivery on failure | unacked QoS 1/2 in a retained session only (manual) | unacked after stale tag/channel close; reject-requeue only with `requeueOnFailure=true` | rollback leaves message available per provider policy; reservation cap terminal-discards | auto: restart from committed offset; manual: until a later commit advances |
| Duplicate signal | `CamelMqttDuplicate` | `rabbitmq.redelivered` | none (same `JMSMessageID`) | none (use topic/partition/offset) |
| Dead-letter / terminal | none | broker DLX via `queueArguments` | reservation cap terminal reject-then-log | `dlqTopic`/`dlqMaxRetries` parsed but not implemented |
| Idempotent producer | none | none | none | not enabled by default (librdkafka default) |
| Pending/confirmed metrics | absent | absent | absent | absent |

Kafka typed defaults are overridable by a named-broker `rdkafka_config` entry
(except reserved keys); the matrix states the typed defaults.

#### Scenario: Publish confirmation row is exact

- **GIVEN** the capability matrix in the `delivery-completion-semantics` spec
- **WHEN** the `Publish broker confirmation` row is resolved
- **THEN** the four cells read `opt-in confirmPublish=true (QoS 1/2); default off`, `always`, `none (provider send return only)`, and `per acks (default all); acks=0 is S0`

#### Scenario: Absent capabilities are marked absent

- **GIVEN** the capability matrix in the `delivery-completion-semantics` spec
- **WHEN** the `Pending/confirmed metrics` row and the JMS `Delivery mode option` cell are resolved
- **THEN** the pending/confirmed row reads `absent` in all four cells and the JMS delivery-mode cell reads `persistentDelivery default true, not forwarded to bridge (gap)`

#### Scenario: Defaults are unchanged by the contract

- **GIVEN** the matrix defaults and the component config sources on main
- **WHEN** the defaults are compared for `confirmPublish`, `publishAckTimeoutMs`, `confirmTimeout`, `replyTimeout`, `mandatory`, `requeueOnFailure`, `allowManualCommit`, `commitTimeoutMs`, `requestTimeoutMs`, `acks`, and `persistentDelivery`
- **THEN** every value matches the source default and no default changes in this change

### Requirement: Compatibility notes and no silent default changes

The change SHALL record compatibility differences as explicit notes. It SHALL
NOT change defaults, code, or canonical specs directly. It SHALL record the
Kafka documentation mismatch about auto-commit, the JMS delivery-mode metadata
gap, the unused Kafka DLQ options, and the absent JMS component operation
metrics as follow-up work. The MQTT component operation metrics, readiness, and
reconnect gaps are resolved and are no longer follow-up work.

#### Scenario: MQTT default is unchanged

- **GIVEN** the contract and the change
- **WHEN** the MQTT producer defaults are compared with `crates/components/camel-mqtt/src/config.rs` and `uri.rs` on main
- **THEN** `confirmPublish` remains `false` and `publishAckTimeoutMs` remains `30000`

#### Scenario: Kafka documentation mismatch is recorded not fixed

- **GIVEN** `docs/src/components/kafka.md` on main stating that auto-commit uses an interval
- **WHEN** the named check `changed-paths-allowlist` runs `{ git diff --name-only --no-renames $(git merge-base HEAD main); git diff --name-only --no-renames; git ls-files --others --exclude-standard; }` in the worktree
- **THEN** every listed path starts with `openspec/changes/mqtt-completion-reconciliation/`, or is `crates/components/camel-mqtt/CONTEXT.md` or `docs/src/components/mqtt.md`, so no path under `docs/src/components/kafka.md` is modified or created, and `design.md` records the follow-up to correct the wording

#### Scenario: Proposed ADR stays outside the change

- **GIVEN** the proposed ADR topic in `design.md`
- **WHEN** the named check `changed-paths-allowlist` runs `{ git diff --name-only --no-renames $(git merge-base HEAD main); git diff --name-only --no-renames; git ls-files --others --exclude-standard; }` in the worktree
- **THEN** every listed path starts with `openspec/changes/mqtt-completion-reconciliation/`, or is `crates/components/camel-mqtt/CONTEXT.md` or `docs/src/components/mqtt.md`, so no path under `docs/adr/` is created or modified by this change

