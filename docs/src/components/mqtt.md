# MQTT

The MQTT component publishes to and consumes from MQTT 3.1.1 brokers. The Consumer subscribes to topic filters and submits one Exchange per incoming publish. The Producer is a Tower `Service<Exchange>` that publishes the Exchange body to a topic.

The mqtt-example wires a timer-driven producer and a log consumer against a Mosquitto broker started by testcontainers:

```rust,ignore
{{#include ../../../examples/mqtt-example/src/main.rs:mqtt-producer-route}}
```

<details>
<summary>YAML equivalent</summary>

```yaml
routes:
  - id: mqtt-producer
    from: "timer:tick?period=3000&repeatCount=2"
    steps:
      - set_body: "hello-mqtt"
      - to: "mqtt://test/sensors/temp"
```

The example reads the broker port from a testcontainers container. Substitute your real broker name and credentials in `Camel.toml` under `[components.mqtt.brokers]`.

</details>

```rust,ignore
{{#include ../../../examples/mqtt-example/src/main.rs:mqtt-consumer-route}}
```

<details>
<summary>YAML equivalent</summary>

```yaml
routes:
  - id: mqtt-consumer
    from: "mqtt://test/sensors/#"
    steps:
      - to: "log:info?showHeaders=true"
```

Wildcard subscriptions (`sensors/#`) match every topic under the prefix. `+` matches a single level.

</details>

## URI

```text
mqtt://<broker_name>[/<topic>][?query]
```

`<broker_name>` is a logical key, not a host:port. The component resolves it to a `MqttBrokerConfig` declared in `Camel.toml` under `[components.mqtt.brokers.<name>]`. The broker `url` field selects plain TCP (`mqtt://`) or TLS (`mqtts://`). The path segment becomes the default subscription filter for the Consumer and the default publish topic for the Producer. Use the `topics` query parameter for multi-filter subscriptions.

| Parameter | Default | Description |
| --- | --- | --- |
| `qos` | `1` | Quality of Service: `0` (AtMostOnce), `1` (AtLeastOnce), or `2` (ExactlyOnce) |
| `confirmPublish` | `false` | Producer only. When `false` (default), a publish succeeds once enqueued, regardless of QoS. When `true`, QoS 1 waits for PUBACK and QoS 2 waits for PUBCOMP. QoS 0 does not wait for broker acknowledgement. Strict `true` or `false` |
| `publishAckTimeoutMs` | `30000` | Producer only: bound for confirmed QoS 1 and QoS 2 publishes. One deadline covers permit acquisition, channel admission, and confirmation for those publishes. Must be greater than 0 |
| `ackMode` | `auto` | `auto` acks on delivery. `manual` acks after the pipeline succeeds |
| `cleanSession` | `true` | Must be `false` when `ackMode=manual` and QoS 1 or 2 |
| `retain` | `false` | Retain published messages on the broker |
| `keepAliveSecs` | `60` | MQTT keep-alive interval in seconds |
| `maxPayloadBytes` | `262144` | Incoming payload limit (256 KB) |
| `clientId` | auto | Override the auto-generated client ID |
| `topics` | path | Comma-separated topic filters. Repeated `topics=` keys allowed |

Invalid `qos`, `ackMode`, `confirmPublish`, or `publishAckTimeoutMs` values fail endpoint creation with `CamelError::Config`.

## Consumer

`mqtt://<broker>/sensors/#` subscribes to a topic filter. The Consumer opens a TCP connection to the broker, subscribes, and feeds each incoming publish into the route as an Exchange. The Exchange body carries the MQTT payload. The headers carry `CamelMqttTopic`, `CamelMqttQos`, `CamelMqttRetained`, `CamelMqttDuplicate`, `CamelMqttClientId`, and `CamelMqttPacketId` (the last only for QoS 1 and 2).

Route startup waits for broker readiness. The consumer marks the route ready on the first CONNACK. A fresh session enqueues the SUBSCRIBE requests first and does not wait for SUBACK. A retained session (`session_present=true`) skips SUBSCRIBE and marks ready on CONNACK. A retryable connection error leaves startup pending, and a TLS handshake error goes through the reconnect policy. A broker URL error, a TLS configuration setup failure (such as an unreadable CA file or a missing `tls` feature), or a subscribe failure marks startup failed immediately. Reconnect exhaustion marks pending startup failed. Exhaustion after readiness does not revoke readiness already signalled. This readiness rule is separate from the 10-second connection-attempt timeout.

The consumer reconnect loop is bounded by the effective `NetworkRetryPolicy`. The endpoint override wins. The `[components.mqtt.reconnect]` settings apply when no override exists. `max_attempts=0` is unlimited only while retries are enabled and `max_attempts_absolute` is unset. `enabled=false` exhausts on the first connection error. On exhaustion, the consumer records `e:mqtt:reconnect-exhaustion`, marks pending startup failed, and returns a `ProcessorError`. A successful CONNACK resets the attempt counter.

Each route Consumer opens its own TCP connection. v1 has no shared connection pool ([ADR-0027](https://github.com/kennycallado/rust-camel/blob/main/docs/adr/0027-mqtt-component-3-1-1-per-endpoint-connections.md)). Account for the per-route connection when you size your broker.

Manual ack with QoS 1 or 2 requires `cleanSession=false`. With `cleanSession=true` the broker discards session state on reconnect and unacknowledged messages cannot be redelivered. Validation rejects the unsafe combination at endpoint creation. The ack decision uses the received packet QoS, not the subscription QoS. A subscription at QoS 1 can still receive QoS 0 messages, and those messages must never be manually acked. With `ackMode=manual`, the consumer completes the route pipeline first and then queues the acknowledgement: `PUBACK` for received QoS 1, `PUBREC` for received QoS 2. The acknowledgement follows MQTT-route success, not downstream completion. If the route hands the exchange to `seda:` with the default `waitForTaskToComplete=IfReplyExpected` and an `InOnly` pattern, the producer returns at enqueue, so the broker can accept the acknowledgement before the downstream route has processed the exchange; a downstream failure or loss of queued work after acceptance is not recoverable through MQTT redelivery. To acknowledge only after the downstream work completes, send `InOut` (`waitForTaskToComplete=IfReplyExpected` with `exchangePattern=InOut`) or use `waitForTaskToComplete=Always` on the seda endpoint (Single mode — fanout rejects reply-waiting configurations). See [SEDA](seda.md) for the full semantics.

## Producer

`mqtt://<broker>/sensors/temp` publishes the Exchange body to a topic. Each route endpoint creates a Tower `Service<Exchange>` Producer. Each Producer opens its own TCP connection to the broker (ADR-0027).

The body becomes the MQTT payload. The URI path sets the default publish topic and QoS. The headers `CamelMqttTopic`, `CamelMqttQos`, and `CamelMqttRetain` override the defaults for that exchange. `CamelMqttTopic` must not contain `+` or `#`.

Connection retries use the shared `NetworkRetryPolicy` with exponential backoff and jitter. Every backoff sleep is cancellation-aware and stops when the route shuts down. The driver loop logs retried connection errors at `warn!`. It has no runtime handle so it cannot call `error!` with a replacement signal. The producer driver loop retries connection errors without exhaustion.

The public `MqttProducer::new` constructor takes a final `rt: Arc<dyn RuntimeObservability>` parameter for the component metrics facade. `MqttEndpoint::create_producer` supplies the runtime.

## Metrics and errors

When the effective component metrics switch is on, the component emits `camel_component_operations_total{component="mqtt",operation,outcome}`. The Producer records one `publish` observation per returned publish result. The Consumer records one `consume` observation per completed dispatch. `outcome` is `success` or `failure`. An operation outcome is not a broker confirmation. The switch comes from `[observability.metrics]` and gates only this family.

Dropping a pending Producer future or cancelling a Consumer dispatch records no outcome. One exception exists. With `confirmPublish=true`, a synchronous validation failure records `publish/failure` before the future is returned. Dropping that future does not undo the observation.

A failed observation also increments `camel_errors_total` with `e:mqtt:publish` or `e:mqtt:consume`. The error family is never gated. The Consumer records `e:mqtt:reconnect-exhaustion` when the reconnect policy is exhausted. The existing `b-prime:mqtt:*` labels remain.

## Configuration

Brokers live in `Camel.toml` under `[components.mqtt.brokers]`. The URI references the broker by name. Credentials stay in the config file, never in the route:

```toml
[default.components.mqtt]
client_id_prefix = "camel"

[default.components.mqtt.brokers.my-broker]
url = "mqtt://mqtt.example.com:1883"
username = "app-user"
password = "app-secret"
```

The `url` field accepts `mqtt://` (plain TCP) or `mqtts://` (TLS). `mqtts://` requires the `tls` cargo feature. The default features include TLS, so connections use rustls out of the box. To compile without TLS, disable default features:

```toml
camel-component-mqtt = { version = "0.20", default-features = false }
```

The component redacts the broker password in `Debug` output. mTLS (client certificate authentication) is not yet supported in v1.

## Connection lifecycle

Every Consumer and every Producer opens one TCP connection to the broker. The component uses no shared connection in v1. Each connection attempt has a 10-second timeout. The timeout bounds the transport connect and the MQTT CONNECT/CONNACK handshake for that attempt. rumqttc applies the same 10-second limit separately to network flushes. The two limits do not share one budget. The timeout does not bound route startup readiness or the reconnect budget. The producer driver loop retries connection errors without exhaustion. If the consumer exhausts its reconnect budget, it marks pending startup failed.

The auto-generated `client_id` follows the pattern `{prefix}-{route_id}-{hash6}` and truncates to 23 bytes (the MQTT 3.1.1 portable maximum). The hash input is the full endpoint URI for producers and the broker name plus subscription list for consumers. Set the `clientId` URI parameter to override.

**Reference**: [MQTT crate CONTEXT](https://github.com/kennycallado/rust-camel/blob/main/crates/components/camel-mqtt/CONTEXT.md). Architecture decisions: [ADR-0027](https://github.com/kennycallado/rust-camel/blob/main/docs/adr/0027-mqtt-component-3-1-1-per-endpoint-connections.md). Example source: [`examples/mqtt-example`](https://github.com/kennycallado/rust-camel/tree/main/examples/mqtt-example).
