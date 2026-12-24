# Proposal: mqtt-producer-puback-wait

## Why

bd rc-926so (user report on 0.74.0): the `camel-mqtt` producer resolves
`publish().await` once the publish is enqueued into the rumqttc request
channel (`producer.rs:228-231`). When the broker is down, QoS 1/2 publishes
silently sit in the client queue while the route reports success; if the
process exits, the message is lost without any error (observed: API 200 but
the recipient got nothing). QoS 1 and QoS 2 exist precisely to get broker
confirmation; the producer currently discards it. The confirmation this
change adds is **broker protocol confirmation** (PUBACK/PUBCOMP received
from the broker), not subscriber delivery: whether any subscriber actually
received the message remains unknowable at publish time and stays the
consumer-side acknowledgment concern covered by the existing canon spec.

## What Changes

- Add an opt-in producer option `confirmPublish` (URI parameter, camelCase
  consistent with existing `ackMode`/`cleanSession`/`keepAliveSecs`; default
  `false`) that makes QoS 1 publishes wait for PUBACK and QoS 2 publishes
  wait for PUBCOMP before `publish().await` returns success.
- Add a bounded-wait timeout option `publishAckTimeoutMs` (default 30000,
  validated > 0) so a withheld PUBACK/PUBCOMP or a dead broker surfaces a
  `CamelError::ProcessorError` instead of an unbounded hang.
- Implement via rumqttc-v4-next 0.34.0's native `AsyncClient::publish_tracked`
  → `PublishNotice` (resolves on `Qos1(PubAck)` / `Qos2Completed(PubComp)`);
  no manual `Incoming::PubAck/PubComp` observation and no driver changes.
- QoS 0 is unaffected (no protocol ack exists; stays fire-and-forget).
- Default stays fire-and-forget for QoS 1/2 (compatibility: existing routes
  keep today's semantics); the change adds the option and documents the
  semantics in the openspec spec delta only (docs/** is out of scope).
- Extend the `#[cfg(test)]` fake broker harness (`test_broker.rs`) with a
  producer script (PUBACK/PUBREC/PUBCOMP control, withheld acks, dropped
  connections) and add deterministic producer tests.

Out of scope: docs/** edits, `tests/` integration surface changes, camel-cli,
consumer behavior, TLS, MQTT 5, default-behavior change of `confirmPublish`.

## Acceptance criteria

- With `confirmPublish=true`: QoS 1 publish succeeds only after the broker
  sends PUBACK; QoS 2 succeeds only after PUBCOMP (not merely PUBREC).
- Broker withholds PUBACK/PUBCOMP → publish fails within the configured
  `publishAckTimeoutMs` with a descriptive `CamelError::ProcessorError`.
- QoS 0 and `confirmPublish=false` (default) keep fire-and-forget behavior.
- A burst of >16 concurrent confirmed publishes does not deadlock and
  respects the `MAX_INFLIGHT` semaphore accounting.
- `cargo test -p camel-component-mqtt` passes; `openspec validate` passes.

## Risk budget

Low. The default path (option off) reuses the existing `client.publish`
call unchanged. The confirmed path adds one oneshot wait per publish.
In-scope crates: `camel-component-mqtt` only.

Bd: rc-926so
