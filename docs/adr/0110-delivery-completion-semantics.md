# ADR-0110: Delivery and publication completion semantics (stage model, confirmation, uncertainty, and capability matrix)

- Date: 2026-12-31
- Status: Proposed (2026-12-31). Flips to Accepted on owner or master merge to main.
- Source: bd rc-4v76j (discovered from rc-h06p3), e_opus ruling 2026-12-27, OpenSpec change delivery-completion-adr.
- Amends: none
- Cross-refs: [ADR-0024](0024-pipeline-outcome-replaces-camel-error-stopped.md), [ADR-0027](0027-mqtt-component-3-1-1-per-endpoint-connections.md), [ADR-0066](0066-metrics-collector-binding-and-lifetime.md), [ADR-0090](0090-pre-1.0-compatibility-policy.md)

## Context

MQTT, RabbitMQ, JMS, and Kafka share one route model, but they had no shared completion vocabulary. Each component named success and failure in its own terms, and the differences in confirmation and settlement stayed implicit.

The archived change `delivery-completion-contract` (mission 844, 2026-12-27) recorded the contract in `openspec/specs/delivery-completion-semantics/spec.md`.

The e_opus ruling of 2026-12-27 approved the ADR topic. This ADR records the decision and changes no runtime behavior.

## Decision

`openspec/specs/delivery-completion-semantics/spec.md` is the normative source for every rule, option name, default, and bound. This ADR records the decision and cites the spec. It does not restate every rule.

### 1. Five-stage completion vocabulary

The `Delivery completion stage vocabulary` requirement defines five stages. S0 is accepted or queued. S1 is broker-acknowledged or confirmed. S2 is delivered or consumed. S3 is route-succeeded. S4 is acked or committed. S4 splits into S4-requested and S4-completed. S4-requested is an enqueue with no broker result. S4-completed is a settlement with an observed successful result.

Evidence and outcome are separate. A component claims only the stage its protocol observed and never a later stage. S3 is a route `Ok` under [ADR-0024](0024-pipeline-outcome-replaces-camel-error-stopped.md), meaning `Completed`, `Stopped`, or a handled error. S3 is independent of producer confirmation and consumer settlement.

A JMS provider send return is provider acceptance and not S1. Kafka `acks=0` is S0. A Kafka `commit_async()` return of `Ok(())` proves S4-requested only and not broker settlement, and a closed channel returns `Err`. A successful `commit()` proves S4-completed.

### 2. Per-protocol completion rules

The four subsections summarize the producer success stage and the consumer settlement point for each protocol. The spec owns all option values.

#### MQTT

The `MQTT producer completion semantics` requirement makes the producer report S0 by default, regardless of QoS. With `confirmPublish=true`, a QoS 1 publish succeeds after PUBACK and a QoS 2 publish succeeds after PUBCOMP. The `MQTT consumer settlement semantics` requirement makes auto mode rely on route-independent client ACK handling at receipt. That handling is not proof of broker settlement. Manual mode waits for route completion on QoS 1 and QoS 2 messages and enqueues PUBACK or PUBREC only after `Ok`. QoS 0 stays fire-and-forget in both modes and is never acknowledged. MQTT transport follows [ADR-0027](0027-mqtt-component-3-1-1-per-endpoint-connections.md).

#### RabbitMQ

The `RabbitMQ producer completion semantics` requirement always enables publisher confirms and reports S1 only on a broker `Ack(None)` verdict within `confirmTimeout`. The `RabbitMQ consumer settlement semantics` requirement submits each delivery with `send_and_wait` and applies `basic_ack` only after route success. A route failure nacks with `requeue=true` only when `requeueOnFailure=true`.

#### JMS

The `JMS producer completion semantics` requirement reports success at provider acceptance after the bridge returns a `SendResponse`. That success is not S1 and not S4. The `JMS consumer settlement semantics` requirement settles at the owner thread terminal decision. `COMMIT` acknowledges once and a validated `ROLLBACK` recovers without acknowledgement. A cancel, stop, or disconnect before the decision prevents acknowledgement. S4-completed requires the acknowledge call to succeed.

#### Kafka

The `Kafka producer completion semantics` requirement succeeds at S1, or at S0 for `acks=0`, after a successful delivery report within the effective `message.timeout.ms`. The `Kafka consumer settlement semantics` requirement disables broker auto-commit in both modes unless `rdkafka_config` overrides it. Auto mode requests a commit after route success. Manual mode exposes `KafkaManualCommit`, where `commit()` waits for the result and proves S4-completed, and `commit_async()` returns after enqueue at S4-requested only.

### 3. Uncertainty and duplicates

The `Failure uncertainty and duplicate contract` requirement classifies a publish result as not delivered, confirmed, or unknown. A RabbitMQ `basic.return` or `Nack` is an explicit negative verdict and not unknown. No component retries a publish at route level. librdkafka internal retries and MQTT retained-session retransmission can still duplicate a message. Redelivery is conditional per protocol. A not-sent result is in the not-delivered class. Deduplication is the responsibility of the route.

### 4. Observable signals

The `Observable signals contract` requirement names only the signals that components emit today. Metrics binding follows [ADR-0066](0066-metrics-collector-binding-and-lifetime.md). The gated `camel_component_operations_total` family covers MQTT and RabbitMQ at `publish` and `consume`, and Kafka at `produce` and `consume`. JMS emits no operations family today. This ADR records that gap as implementation evidence, not as an exemption and not as an absence of error signals.

The error family `camel_errors_total` stays observable when the component switch is off. Duplicate signals differ by protocol. MQTT uses `CamelMqttDuplicate`. RabbitMQ uses `rabbitmq.redelivered`. JMS uses the same `JMSMessageID`, visible only when `mapJmsHeaders=true`. Kafka uses topic, partition, and offset with no duplicate flag. Pending and confirmed metrics are absent in all four components.

### 5. Timeouts, cancellation, and shutdown

The `Timeouts cancellation and shutdown contract` requirement owns every bound. This section states what each bound proves, without repeating numeric defaults.

- MQTT uses one confirmed QoS 1 and QoS 2 deadline that covers permit acquisition, request-channel admission, and confirmation from call entry. A permit acquisition failure means not sent. A failure at or after the request-channel admission attempt means delivery unknown. A matching PUBACK or PUBCOMP before the deadline confirms delivery.
- RabbitMQ `confirmTimeout` bounds InOut lane admission and the confirm wait. A pre-publish admission timeout means not delivered. A post-publish confirm timeout means delivery unknown. `Nack` or `basic.return` is an explicit negative verdict. A `replyTimeout` expiry after request confirmation leaves the request S1-confirmed and only the reply unknown.
- JMS has no settlement deadline. Caller rejection means not sent. A post-attempt transport error means delivery unknown.
- Kafka queue rejection before enqueue means not sent. A delivery-report timeout after enqueue means delivery unknown. The producer permit wait has no bound. `commitTimeoutMs` bounds the commit drain inside the task, and the outer stop join bound can preempt it.

A cancelled in-flight publish after admission leaves delivery unknown.

### 6. Capability matrix summary

The `Backend capability matrix` requirement publishes the matrix. The table below reproduces it.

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

Kafka typed defaults are overridable through a named-broker `rdkafka_config` entry, except reserved keys. The completion contract covers `acks`, `message.timeout.ms`, `enable.auto.commit`, and `enable.idempotence`. Re-enabling broker auto-commit invalidates the route-gated commit and replay rules. The spec is the authority if a cell and the spec differ.

### 7. No generic guarantee

The decision forbids collapsing protocol differences into one generic publish or consume completion guarantee.

### 8. Rule for new components

A new component must state its stage mapping, its absent signals, and its completion and uncertainty rules in this vocabulary.

## Consequences

### Easier

- One shared vocabulary across MQTT, RabbitMQ, JMS, and Kafka.
- A matrix that separates supported capabilities from absent ones.
- Explicit uncertainty classes for route error handling and deduplication.

### Harder

- Each follow-up slice must close gaps without changing defaults.
- Routes still own deduplication because no component supplies one completion answer.
- Documentation must keep the matrix and the spec aligned.

## Alternatives considered

- **One generic completion guarantee:** rejected because it cannot express MQTT opt-in confirmation, JMS provider-only return, or Kafka `acks` levels without lying.
- **Silent default changes for parity:** rejected under [ADR-0090](0090-pre-1.0-compatibility-policy.md).
- **Promising pending or confirmed metrics:** rejected because no component emits them.

## What this ADR does not claim

- It does not change runtime behavior.
- It does not restate every normative rule. The spec carries the rules.
- It does not change any default.
- It does not claim that pending or confirmed metrics exist.
- It does not claim that JMS emits the operations family yet.
- Component gaps belong to per-component follow-up slices.
