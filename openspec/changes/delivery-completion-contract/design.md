# Design: delivery-completion-contract

bd: `rc-h06p3`. Design and specification only. No production code, canonical
spec, docs, or default changes.

## Approach

The mission reads the ticket, the canonical specs (`openspec/specs/mqtt/spec.md`,
`rabbitmq-component/spec.md`, `jms/spec.md`, `component-metrics-emission/spec.md`),
the archived acceptance matrix
(`openspec/changes/archive/2026-12-27-delivery-acceptance-matrix/design.md`),
and the component source and docs at `8fda655b3`. It defines one cross-component
contract in a new capability spec `delivery-completion-semantics/spec.md` and
adds minimal pointer paragraphs to the three canonical component specs that
already carry normative completion text (MQTT, RabbitMQ, JMS). Protocol
differences stay explicit. The contract names behavior that exists today and
marks every absent signal or unproven guarantee as a gap. No default changes.

Canonical component specs exist for three of the four components: MQTT,
RabbitMQ, and JMS. Kafka has no canonical component spec on main. The new
capability spec is therefore the first normative completion text for
`camel-kafka`; authoring a `kafka-component` spec is a follow-up implementation
task.

## Affected artifacts and future implementation crates

- `openspec/changes/delivery-completion-contract/**`: this design, the new
  capability spec, and pointer deltas to `mqtt`, `rabbitmq-component`, and
  `jms`. No spec delta targets a non-existent `kafka` domain.
- Future implementation missions touch `camel-component-mqtt`,
  `camel-component-rabbitmq`, `camel-component-jms` (and `bridges/jms`),
  `camel-component-kafka`, plus `docs/src/components/*.md`.

## Architecture boundaries

The contract is a documentation and specification vocabulary. It introduces no
runtime type, trait, or configuration key. It stays inside the component
boundary: the runtime (ADR-0024) defines route success (`Completed`, `Stopped`,
handled error) and error propagation; each component owns its protocol
acknowledgement, settlement, timeout, and metric labels. ADR-0027 (MQTT 3.1.1,
one connection per endpoint), ADR-0066 (operation outcomes versus
delivery-state metrics), ADR-0067 (JMS message-type forwarding), ADR-0090
(pre-1.0 compatibility policy), and ADR-0012 (log classification) remain
authoritative.

## Stage model

Five stages. A stage is a point in the exchange's life, not a promise that every
protocol reaches every stage. Evidence and outcome are separate: the stage a
signal proves is never larger than what the protocol observed.

| Stage | Definition |
|---|---|
| S0 accepted/queued | The component accepted the call: producer side, the message entered the client or transport request queue (or local send returned); consumer side, the broker delivered a message to the component connection, or the route pipeline accepted an exchange. |
| S1 broker-acknowledged/confirmed | The broker confirmed responsibility for the publish through the broker protocol: MQTT PUBACK (QoS 1) or PUBCOMP (QoS 2); RabbitMQ publisher confirm ack verdict; Kafka delivery report per `acks` (not `acks=0`). JMS has no S1: a provider `send` return is provider acceptance only. |
| S2 delivered/consumed | The broker handed the message to this consumer (the component decoded it and built an exchange). This is not route success. |
| S3 route-succeeded | The route pipeline returned `Ok` (ADR-0024: `Completed`, `Stopped`, or a handled error). |
| S4 acked/committed | The consumer's settlement is applied or requested at the broker. S4-requested is an enqueue with no broker result (MQTT ack queued to the wire, Kafka async offset commit request, `commit_async()`). S4-completed is a settlement with an observed successful result (Kafka successful `commit()` result; JMS acknowledgement executed successfully; the owner-thread decision alone is not S4-completed). RabbitMQ `basic_ack` `Ok` means the frame was written to the channel; AMQP has no separate broker ack for it. |

Stage mapping per component and mode:

| Component | Producer success stage | Consumer S2→S3→S4 |
|---|---|---|
| MQTT `confirmPublish=false` (default) | S0 (enqueued) | auto (default): client ACK handling is route-independent at S2 (not proof of broker settlement), pipeline is fire-and-forget at S0; manual: S3 then S4-requested |
| MQTT `confirmPublish=true` | QoS 1: S1 at PUBACK; QoS 2: S1 at PUBCOMP; QoS 0: S0 | same as above |
| RabbitMQ | S1 at publisher confirm verdict (always) | S3 then `basic_ack` S4 (frame written); failure nacks |
| JMS | provider acceptance (no S1, no S4) | S3 then `COMMIT`; S4-completed only when the acknowledgement call succeeds |
| Kafka | S1 at delivery report within `message.timeout.ms`; `acks=0` stops at S0 | auto: S3 then async commit request S4-requested; manual: `commit()` S4-completed, `commit_async()` S4-requested |

## Producer completion points

### MQTT

- `confirmPublish=false` (default): QoS 0/1/2 publish resolves success once the
  request is enqueued (S0). No broker confirmation. Delivery is unknown if the
  connection drops. In-flight semaphore is 16; request channel capacity is 16.
- `confirmPublish=true`: QoS 1 success only on PUBACK; QoS 2 success only on the
  full PUBCOMP exchange (PUBREC alone is not success; a PUBACK for a QoS 2
  publish is a `ProcessorError` mismatch). QoS 0 never waits.
- `publishAckTimeoutMs` (default `30000`, must be > 0): one deadline anchored at
  `Service::call` entry covering permit acquisition, channel admission, and the
  confirmation wait, for confirmed QoS 1 and QoS 2 publishes only. Deadline-first
  accept/reject: any result observed at or after expiry is the bounded-wait
  failure. A failure during permit acquisition was never sent; once channel
  admission has been attempted the result is unknown (a channel send can
  complete concurrently with expiry and cannot be revoked on drop; client
  retransmission in a resumed session can duplicate). On failure the permit is
  released, the connection stays open, the component does not retry, and a
  pending publish reset by a fresh-session CONNACK is not re-sent.

### RabbitMQ

- Publisher confirms are always enabled on every producer channel (no opt-out).
- One publish succeeds only on a broker confirm verdict (`Ack(None)`) within
  `confirmTimeout` (default `5000` ms).
- `mandatory=true` (default `false`): a `basic.return` for an unroutable publish
  fails the exchange naming exchange and routing key. `Nack` fails the exchange.
- Bounds are scoped: a publish while the connection is down fails when
  connection acquisition exceeds `PUBLISH_DISCONNECTED_BOUND` (2 s), and a fresh
  channel preparation (`channel.open` + `confirm.select`) is bounded by
  `PRODUCER_OPEN_BOUND` (10 s). Both occur before `basic_publish`, so their
  failure means not sent.
- Confirm cleanup differs by lane. Cached InOnly (`mandatory=false`): a confirm
  timeout after `basic_publish` invalidates the cache entry and attempts a
  best-effort channel close bounded by 1 s; the closing attempt is not a
  guarantee that the close completes. Dedicated mandatory: the fresh channel is
  closed after the confirm or timeout with the same best-effort 1 s attempt; a
  cancelled future relies on lapin's drop closer. InOut: the shared direct
  reply-to lane retires its confirm accounting on timeout and does not issue an
  explicit channel close; lane admission before publish is bounded by
  `confirmTimeout`, and a lane timeout or retired lane means the request was
  not published. Lane admission timeout and post-publish confirm timeout both
  surface as `ConfirmTimeout` but prove different things: not sent versus
  delivery unknown. After the request confirm, the reply wait is bounded
  separately by `replyTimeout` (default `30000` ms); a reply timeout leaves
  only the reply unknown.

### JMS

- The Rust producer sends a gRPC `SendRequest`; the bridge calls provider
  `MessageProducer.send` in a fresh AUTO_ACKNOWLEDGE session and returns a
  message ID. Success means the provider's `send` call returned (provider
  acceptance, not S1).
- No broker durability confirmation exists beyond that return. `persistentDelivery`
  (default `true`) sets the `JMSDeliveryMode` header on the exchange, but the
  bridge protocol (`SendRequest`) has no delivery-mode, priority, or TTL field;
  the provider's default delivery mode applies. Marked as gap JMS-013.
- `INVALID_ARGUMENT` is a caller fault (invalid JMS property names) and the
  message was not sent. Any gRPC transport error (`Unavailable`, `DeadlineExceeded`,
  `Unknown`, `Cancelled`) leaves delivery unknown; the component attempts a
  channel refresh and requests a liveness probe through restart if the refresh
  fails. The send is not retried.
- `JMSMessageID` is written to the exchange only when `mapJmsHeaders=true`
  (default); the value is the provider-supplied ID, or an empty string when the
  provider supplied none.

### Kafka

- Typed defaults: `acks` `all` (allowed `0`, `1`, `all`); `message.timeout.ms`
  equals `requestTimeoutMs` (default `30000`, range 1000..3600000). A named
  broker's `rdkafka_config` TOML map is applied after these typed settings and
  can override `acks`, `message.timeout.ms`, `enable.auto.commit`, and
  `enable.idempotence` (reserved keys exclude `bootstrap.servers`, `client.id`,
  and security settings only).
- `requestTimeoutMs` serves two roles: the `FutureProducer::send` queue-full
  admission timeout (the wait for librdkafka's producer queue) and, unless
  overridden through `rdkafka_config`, the `message.timeout.ms` delivery-report
  bound. A queue-full rejection returns an error before enqueue and means not
  sent; a delivery-report timeout after enqueue means delivery unknown.
- Success is the librdkafka delivery report within the effective
  `message.timeout.ms` and sets `CamelKafkaRecordMetadata` (`topic`,
  `partition`, `offset`). `acks=all` waits for in-sync replicas
  (`min.insync.replicas` is a broker setting); `acks=1` waits for the leader;
  `acks=0` succeeds after local send with no broker acknowledgement and maps to
  S0, not S1.
- Permit acquisition (producer semaphore of `maxPollRecords` permits) is not
  bounded by `requestTimeoutMs`; queue admission and the delivery-report bound
  start after the permit is held.
- librdkafka retries internally until `message.timeout.ms`. The component sets
  no route-level retry and does not enable the idempotent producer by default;
  a retry may duplicate a record. A send failure returns `ProcessorError`
  naming the topic; the route error handler owns the signal. The
  component-operation label is `produce`, not `publish`.

## Consumer completion and settlement

### MQTT

- `ackMode=auto` (default): client ACK handling is route-independent and
  happens at client receipt (rumqttc state machine). The consumer uses
  fire-and-forget `ctx.send`; pipeline failure does not affect ACK handling.
  This is not proof of broker settlement or completion, and route failure
  cannot trigger redelivery, while retained-session client retransmission can
  still duplicate QoS 1/2 deliveries.
- `ackMode=manual` (requires `cleanSession=false` for QoS 1/2): the consumer
  awaits `send_and_wait` for received QoS 1/2; QoS 0 is never acked and takes
  the fire-and-forget `ctx.send` path. QoS 1 success queues PUBACK, QoS 2
  success queues PUBREC. Acknowledgement is enqueued after route success and
  is best-effort wire delivery. Pipeline failure returns the error, queues no
  ack, and closes the connection, so the broker redelivers only when the
  session is retained. No completion deadline exists.

### RabbitMQ

- Each engine processes deliveries sequentially: `send_and_wait`, then
  `basic_ack` on `Ok` (S4 after S3). `prefetch` (default `10`) bounds buffered
  unacked deliveries per channel; `concurrentConsumers` (default `1`) engines run
  in parallel.
- On route failure: `basic_nack` with `requeue = requeueOnFailure` (default
  `false`, reject to DLX or drop; no redelivery by default). A stale delivery
  tag (connection generation mismatch) is dropped with no disposition; the
  broker redelivers the unacked message. `ChannelClosed` route-transport loss
  abandons the delivery and closes the channel; the broker redelivers the
  unacked message. Cancel before completion abandons the route future and
  closes the channel; the broker redelivers the unacked message. No completion
  deadline exists.

### JMS

- The bridge session uses `CLIENT_ACKNOWLEDGE` and holds one unacknowledged
  delivery per session. `send_and_wait` `Ok` sends `COMMIT` (acknowledge once);
  `Err` (including `ChannelClosed`) sends `ROLLBACK` or drops the stream. A
  validated `ROLLBACK` recovers the session without acknowledgement. A stream
  drop before the decision closes the session without acknowledgement or
  session recovery, and redelivery then follows provider or broker policy. A
  terminal decision is not proof that settlement succeeded: S4-completed
  requires the acknowledge call to succeed, and a settlement failure leaves the
  result uncertain and fails the stream without a speculative retry. Cancel,
  stop, or disconnect before the decision prevents acknowledgement; after the
  decision it stands. No completion deadline exists. Message availability after
  rollback follows provider or broker policy.
- `acknowledgementMode` and `transactionMode` do not change settlement;
  `transactionMode=Session` warns at startup.
- Durable queue reservations cap each `JMSMessageID` at
  `JMS_MAX_DELIVERY_ATTEMPTS` (default `6`) within one journal domain
  (`(directory, broker key, destination key)`); cross-process or cross-host
  duplicates are bounded at N times the cap where N is the number of distinct
  journal domains consuming the queue within one retention window. With the
  default cap of six, the seventh receipt takes the terminal reject-then-log
  policy: acknowledge once and log the message ID and count.
  This is the documented exception to at-least-once. Non-durable topic
  subscriptions keep a volatile per-subscription counter that is not
  crash-stable; durable topic subscriptions record no journal attempts.
  Broker-native redelivery or expiry limits take precedence where they fire
  first.

### Kafka

- `enable.auto.commit=false` is set by the component in both modes. A
  `rdkafka_config` override can re-enable broker auto-commit, in which case
  broker commits become independent of route success and the route-gated
  commit and replay rules below do not hold.
- Auto mode (`allowManualCommit=false`, default): after `send_and_wait` `Ok`,
  the consumer calls `consumer.commit(offset + 1, CommitMode::Async)` (S4
  requested, not broker-confirmed). Route failure returns the error and
  terminates the consumer task; the record is reprocessed after route restart
  from the last committed offset. A commit side-effect failure also terminates
  the consumer.
- Manual mode (`allowManualCommit=true`): the exchange carries a
  `KafkaManualCommit` extension under `kafka.manual_commit`. `commit()` waits
  for the commit handler's synchronous commit result (S4 completed);
  `commit_async()` enqueues the request and returns after enqueue without
  waiting for the broker result (S4 requested; the handler still executes a
  synchronous commit, but the caller does not await it; a full commit queue
  can delay the enqueue). The pipeline dispatch uses fire-and-forget `ctx.send`; a dispatch
  failure is logged and swallowed. A later commit can advance the committed
  offset past an earlier uncommitted record, so that record is not replayed.
  On shutdown the consumer clears its assignment, unsubscribes, and drains the
  commit handler bounded by `commitTimeoutMs` (default `10000`, range
  100..60000); a commit still pending after the drain may be lost and the
  record reprocessed. The outer consumer `stop()` waits 10 s for the task and
  then aborts it, so a `commitTimeoutMs` above 10 s can be preempted by the
  stop timeout.
- `dlqTopic` and `dlqMaxRetries` are parsed and exposed in metadata but no
  consumer path reads them. They are not part of the contract.

## Failure and uncertainty semantics

- **Not delivered**: a pre-send validation or caller-fault failure means the
  message never left the component: MQTT missing topic or invalid QoS header,
  RabbitMQ serialization failure, disconnected-bound or channel-preparation
  timeout, InOut lane admission timeout, Kafka serialization or permit failure
  before send, JMS `INVALID_ARGUMENT`. A RabbitMQ unroutable `basic.return` or
  broker `Nack` is an explicit negative broker verdict, not unknown.
- **Confirmed**: the protocol acknowledgement defined in the producer table was
  observed within the option bound. Confirmation is broker responsibility,
  never subscriber or route delivery.
- **Unknown**: a timeout or transport failure after the publish attempt. The
  message may not have been delivered, may have been delivered once, or may
  have been delivered more than once. This covers MQTT confirmed timeouts after
  channel admission starts (a permit-acquisition timeout is not sent), RabbitMQ
  confirm timeouts after `basic_publish`, Kafka delivery timeouts after send,
  JMS transport errors, and any cancelled in-flight publish after admission
  (MQTT dropped future, RabbitMQ dropped publish future, dropped bridge future).
- **Retry**: no component retries a publish at route level. Kafka librdkafka
  retries internally within `message.timeout.ms` and is not idempotent by
  default. Callers decide retry and must supply idempotency where duplicates
  are unacceptable.
- **Connection and session**: MQTT closes the consumer connection on manual-ack
  pipeline failure and does not close the producer connection on a confirmation
  timeout; RabbitMQ keeps the connection on a nack or unroutable return, closes
  the affected consumer channel on transport loss, and closes or invalidates a
  producer confirm channel after a timeout; JMS drops the stream when a
  completion is failed or uncertain; Kafka terminates the consumer task on an
  auto-mode route or commit failure.
- **Redelivery and duplicates**: redelivery is conditional, not a blanket
  guarantee. MQTT manual mode redelivers only for an unacknowledged QoS 1/2
  message in a retained session; auto mode never redelivers because of route
  failure, and client retransmission can still duplicate QoS 1/2 deliveries.
  RabbitMQ redelivers unacked messages after a stale tag or channel close, and
  redelivers a rejected message only with `requeueOnFailure=true`; the default
  rejects without requeue. JMS rollback leaves the message available per
  provider policy, and the reservation cap terminal-discards. Kafka reprocesses
  from the committed offset in auto mode; in manual mode a commit advancement
  can skip an earlier record. Duplicate signals: MQTT `CamelMqttDuplicate`;
  RabbitMQ `rabbitmq.redelivered`; JMS unchanged `JMSMessageID`; Kafka topic,
  partition, and offset (no duplicate flag).
- **Idempotency**: no component provides deduplication on the consume side.
  Kafka producers do not enable idempotence. Routing or dedup is the route's
  responsibility (for example the idempotent repository). Known gaps: MQTT
  reconnect loop has no exhaustion bound and route cancellation while holding a
  route is not honored; MQTT readiness precedes CONNACK; sustained burst and
  pending/confirmed metrics remain `rc-h06p3` follow-ups.

## Observable signals

| Component | Success signal | Failure signal | Headers | Metrics emitted | Absent today |
|---|---|---|---|---|---|
| MQTT | producer future `Ok`; consumer route `Ok` | `ProcessorError` (confirmation timeout/mismatch, pipeline error); `Config` | `CamelMqttTopic`, `CamelMqttQos`, `CamelMqttRetained`, `CamelMqttDuplicate`, `CamelMqttPacketId`, `CamelMqttClientId` | error-family labels `b-prime:mqtt:subscribe-failed`, `b-prime:mqtt:ack-failed`, `b-prime:mqtt:pipeline-failed`, `b-prime:mqtt:stop-task-error` | no `camel_component_operations_total` for `mqtt`; no pending/confirmed gauges |
| RabbitMQ | producer confirm `Ok`; route `Ok` then ack | `ConfirmTimeout`, `Unroutable`, `ConfirmNacked`, `PublishFailed`; `b-prime:rabbitmq:reply-publish` | `rabbitmq.redelivered`, `rabbitmq.exchange`, `rabbitmq.routingKey` | `camel_component_operations_total{component="rabbitmq",operation="publish"|"consume",outcome}`; `e:rabbitmq:publish`, `e:rabbitmq:consume` | no pending/confirmed gauges |
| JMS | bridge `SendResponse`; route `Ok` then `COMMIT` | `b-prime:jms:consumer-send`; bridge rejects with `INVALID_ARGUMENT` or transport error | `JMSMessageID` (when `mapJmsHeaders=true`), `JMSDeliveryMode`, `JMSExpiration`, `JMSPriority` (exchange metadata) | error family `b-prime:jms:consumer-send` | no `camel_component_operations_total` for `jms`; no pending/confirmed gauges |
| Kafka | delivery report `Ok` with `CamelKafkaRecordMetadata`; route `Ok` then commit request | `ProcessorError`; `b-prime:kafka:auto-commit-dispatch`, `b-prime:kafka:auto-commit-side-effect`, `b-prime:kafka:manual-commit-dispatch`, `b-prime:kafka:async-commit-reply`, `b-prime:kafka:async-commit-failed`, `e:kafka:recv-exhaustion` | `CamelKafkaTopic`, `CamelKafkaPartition`, `CamelKafkaOffset`, `CamelKafkaGroupId`, `CamelKafkaKey`, `CamelKafkaTimestamp`, `CamelKafkaRecordMetadata` | `camel_component_operations_total{component="kafka",operation="produce"|"consume",outcome}`; `e:kafka:produce`, `e:kafka:consume` | no pending/confirmed gauges; no idempotence or retry gauge |

The uniform family is gated by the effective per-component switch
(`enabled && component_overrides.get(component).unwrap_or(components)` resolved
from `[observability.metrics]`); the error family is never gated. Kafka auto
mode emits one `("kafka","consume")` observation per dispatched message on the
combined route and commit-request result (a route `Ok` with a failed commit
request records `consume/failure`); manual mode emits the `("kafka","consume")`
outcome on the `ctx.send` dispatch result (not on route completion). The
uniform family canon still requires MQTT and JMS to emit it; their absence is
current implementation evidence, not an exemption.

`component-metrics-emission` defines only outcomes for the component operations
family; it defines no pending or confirmed gauges. Pending and confirmed metric
names belong to future implementation missions and must not be promised by this
contract before they exist.

## Timeouts, cancellation, and shutdown

Bounded waits and what they cover:

| Component | Option / constant | Default | Scope |
|---|---|---|---|
| MQTT producer | `publishAckTimeoutMs` | `30000` | one deadline from `call` entry over permit, admission, and confirm for confirmed QoS 1/2; `0` rejected |
| MQTT producer | connect timeout | 10 s | per connection attempt |
| MQTT consumer | stop join | 10 s | aborts the task after the bound |
| RabbitMQ producer | `confirmTimeout` | `5000` | InOut lane admission and one confirm wait; after a timeout the cached channel is invalidated and a 1 s close attempt is issued (InOut lane retired without an explicit close) |
| RabbitMQ producer | `replyTimeout` | `30000` | reply wait after the request confirm |
| RabbitMQ producer | `PUBLISH_DISCONNECTED_BOUND` | `2 s` | connection acquisition while disconnected |
| RabbitMQ producer | `PRODUCER_OPEN_BOUND` | `10 s` | `channel.open` + `confirm.select` |
| RabbitMQ producer | `CHANNEL_CLOSE_BOUND` | `1 s` | best-effort close attempt for cached or dedicated confirm channels, not a close guarantee |
| RabbitMQ consumer | `CONSUMER_START_BOUND` | `60 s` | initial connection acquisition at start |
| RabbitMQ consumer | `CONSUMER_STOP_BOUND` | `10 s` twice | two sequential aggregate budgets: engine join, then owned-channel close |
| RabbitMQ consumer | `RECONNECT_WAIT_BOUND` | `2 s` | each reconnect wait iteration, not total recovery |
| JMS consumer | completion deadline | none | bridge keeps the reservation pending |
| JMS consumer | stop join | 5 s per owned worker | then abort; abort authority over all workers |
| Kafka producer | `requestTimeoutMs` | `30000` | queue-full admission budget and default `message.timeout.ms` delivery-report bound after enqueue; permit wait is unbounded; `rdkafka_config` can override `message.timeout.ms` |
| Kafka consumer | `commitTimeoutMs` | `10000` | commit-handler drain inside the task; outer 10 s stop join/abort can preempt a larger drain |

A cancelled in-flight publish after admission leaves delivery unknown and
releases its permit where one exists.

## Backend capability matrix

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

`rdkafka_config` named-broker entries can override the Kafka typed defaults
above (except reserved keys). The contract states the typed defaults.

## Compatibility notes

1. MQTT `confirmPublish` defaults to `false`: the legacy fire-and-forget contract
   is unchanged. Enabling it opts into broker confirmation and a bounded error.
2. MQTT `ackMode=auto` is the default and acknowledges before route success. The
   manual mode requirement (`cleanSession=false` for QoS 1/2) is already canon;
   this contract adds no new validation.
3. RabbitMQ publisher confirms are always on and `confirmTimeout` defaults to
   `5000`; no default changes. `mandatory=false` and `requeueOnFailure=false`
   remain the documented defaults (`autoDeclare=false` remains the
   Camel-divergent default).
4. Kafka auto-commit is not the broker's auto-commit timer. `enable.auto.commit`
   is false and the consumer commits `offset + 1` asynchronously after route
   success. `docs/src/components/kafka.md` wording that says "auto-commit
   interval" is stale and must be fixed in the Kafka follow-up, not here.
5. Kafka `commit_async()` is not broker-confirmed; `commit()` is. The handler
   executes synchronous commits for both, but only `commit()` awaits the result.
   A `commitTimeoutMs` above the 10 s outer stop join can be preempted by the
   task abort.
6. Kafka `dlqTopic` and `dlqMaxRetries` are accepted, documented as options, and
   unused. They must not be described as a working capability until implemented
   or removed under ADR-0090.
7. JMS `persistentDelivery` (default `true`) is exchange metadata only; the
   bridge does not receive a delivery-mode field. Effective delivery mode is the
   provider default. No default change is claimed.
8. JMS `acknowledgementMode` and `transactionMode` do not alter bridge-managed
   settlement; `transactionMode=Session` warns. Already canon; restated.
9. JMS producer success is provider `send` return, not durable broker commit.
   Transport errors leave delivery unknown and are not retried.
10. MQTT and JMS emit no `camel_component_operations_total` today. This contract
    records that absence and does not claim parity with RabbitMQ and Kafka.
11. Pending/confirmed metrics do not exist in any component. They are future
    work and are not part of this contract's current guarantees.
12. MQTT readiness precedes CONNACK; reconnect has no exhaustion bound; route
    cancellation while a route is held is not honored on stop. These are
    recorded gaps from the acceptance matrix and remain follow-ups.
13. `CamelKafkaRecordMetadata` is a producer-only header; Kafka consumer headers
    carry `CamelKafkaTopic`, `CamelKafkaPartition`, `CamelKafkaOffset`,
    `CamelKafkaGroupId`, `CamelKafkaKey`, and `CamelKafkaTimestamp`.
14. The JMS duplicate signal (`JMSMessageID` on a redelivery) is visible on the
    exchange only when `mapJmsHeaders=true`; Kafka `rdkafka_config` overrides
    apply after typed settings; RabbitMQ consumer stop uses two sequential 10 s
    aggregate budgets and its 2 s reconnect wait is per iteration.

## Provenance citations

- MQTT producer and consumer: `crates/components/camel-mqtt/src/{producer.rs,consumer.rs,config.rs,headers.rs,metadata.rs}`; canon `openspec/specs/mqtt/spec.md` (`MQTT manual-ack drain progress`, `MQTT producer optional publish confirmation`, `MQTT producer confirmation bounded wait`).
- RabbitMQ producer and consumer: `crates/components/camel-rabbitmq/src/{producer.rs,consumer.rs,connection.rs,config.rs,metadata.rs}`; canon `openspec/specs/rabbitmq-component/spec.md` (`Publisher confirms are always enabled`, `Consumer acknowledges only after route completion`, `Reconnect safety for delivery tags`, `Consumer start readiness and failure`).
- JMS: `crates/components/camel-jms/src/{producer.rs,consumer.rs,component.rs,config.rs,metadata.rs}`, `bridges/jms/src/main/java/org/rustcamel/jms/{JmsProducer.java,JmsBridgeService.java}`, `crates/components/camel-jms/proto/jms_bridge.proto`; canon `openspec/specs/jms/spec.md` (`JMS bridge consumer settles each delivery after route completion`, `Durable reservation accounting scope and identity`, `Reservation threshold and reject-then-log poison policy`, `Permanent failures park the slot or fail only the route`).
- Kafka: `crates/components/camel-kafka/src/{producer.rs,consumer.rs,manual_commit.rs,config.rs,broker_config.rs,metadata.rs}`, `crates/components/camel-kafka/CONTEXT.md`; docs `docs/src/components/kafka.md`. No canonical kafka spec exists.
- Metrics: `openspec/specs/component-metrics-emission/spec.md` (`Uniform component operations family`, `Label values are closed sets`).
- Acceptance evidence and gaps: `openspec/changes/archive/2026-12-27-delivery-acceptance-matrix/design.md`.
- MQTT 825/829: `openspec/changes/archive/2026-12-24-mqtt-manual-ack-drain/design.md`, `openspec/changes/archive/2026-12-24-mqtt-producer-puback-wait/design.md`.

## Proposed ADR topic

Record for owner or e_opus approval; do not author the ADR in this mission.

- Topic: `delivery/publication completion semantics (stage model, confirmation,
  uncertainty, and capability matrix)`.
- Decision: adopt the five-stage vocabulary and the per-protocol completion,
  uncertainty, observable-signal, timeout, and capability rules in
  `delivery-completion-semantics`; forbid collapsing protocol differences into
  one generic guarantee; require any new component to state its stage mapping
  and absent signals explicitly.
- Amends: none. Cross-refs: ADR-0024 (`PipelineOutcome`), ADR-0027 (MQTT
  transport), ADR-0066 (metrics binding), ADR-0090 (compatibility policy), and
  the component canon.

## Per-component implementation split

Master files the bd follow-ups after merge. Each slice is one mission sized for
one spec-bless and one plan-bless.

- **MQTT**
  1. Emit `camel_component_operations_total{component="mqtt",operation="publish"|"consume"}` at the producer success/failure boundary and the consumer dispatch boundary; add the operation tests.
  2. Bound the consumer reconnect loop with `NetworkRetryPolicy` exhaustion and surface it to route supervision; honor cancellation while a held route is in flight.
  3. Decide readiness semantics before CONNACK (canon change if changed) or record the explicit "ready on task start" divergence.
  4. Optional pending/confirmed metrics design and implementation.
- **RabbitMQ**
  1. Add the acceptance tests for producer confirm timeout unknown-delivery and consumer ack ordering on stale tags.
  2. Optional pending/confirmed metrics design and implementation.
  3. No default changes; document the confirm-timeout uncertainty rule in the component doc.
- **JMS**
  1. Extend the bridge protocol with delivery mode, priority, and TTL (JMS-013) or document the provider-default contract permanently; update `persistentDelivery` behavior or its option text accordingly.
  2. Emit `camel_component_operations_total{component="jms",operation="send"|"consume"}` and error labels.
  3. Optional pending/confirmed metrics design and implementation.
- **Kafka**
  1. Author the canonical `kafka-component` spec from the completion contract, including consumer headers and the auto-commit truth.
  2. Implement or remove `dlqTopic`/`dlqMaxRetries` under ADR-0090 with a load-time tombstone if removed.
  3. Correct `docs/src/components/kafka.md` auto-commit wording and the `commit_async` contract.
  4. Optional idempotent-producer option and pending/confirmed metrics design.
- **Cross-cutting**
  1. Author the ADR from the proposed topic after owner or e_opus approval.
  2. Add the acceptance tests from all component scenarios.

## Alternatives considered

- One generic "publish/consume complete" guarantee: rejected. It cannot express
  MQTT opt-in confirmation, JMS provider-only return, or Kafka `acks` levels
  without lying.
- Defining pending/confirmed metrics now: rejected. No component emits them and
  the label populations are not settled (ADR-0066 requires contractual label
  populations).
- Changing defaults for parity (for example enabling MQTT `confirmPublish` or
  Kafka idempotence): rejected. Compatibility policy ADR-0090 and the mission
  forbid silent default changes.
- Writing an ADR in this mission: deferred by mission order to owner or e_opus.

## What this change does not do

- No production code, canonical spec, docs, or ADR edit.
- No default change, no bd create or close, no merge, push, or archive.
- No promise for capabilities that do not exist today (pending/confirmed
  metrics, Kafka DLQ, JMS delivery-mode forwarding, JMS/MQTT component
  operations families, MQTT reconnect exhaustion).
