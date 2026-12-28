# MQTT Component

MQTT 3.1.1 messaging component for rust-camel. Uses rumqttc under the hood.

## Breaking Changes

### `default = ["tls"]`

TLS is now enabled by default. Previously `default = []` required an explicit `--features tls`
to use TLS connections. This is a breaking change for users compiling without TLS support.

**Migration:** Add `default-features = false` to the dependency to opt out:

```toml
camel-component-mqtt = { path = "...", default-features = false }
```

When TLS is disabled, the `tls` module is conditionally compiled out (`#[cfg(feature = "tls")]`)
and MQTT connections use plain TCP only (`mqtt://` scheme).

### Connection attempt timeout `10s`

Both the consumer and the producer set a 10-second connection timeout with
`NetworkOptions::set_connection_timeout(10)`. The timeout bounds the transport
connect and the MQTT CONNECT/CONNACK handshake for a connection attempt.
rumqttc applies the same 10-second limit separately to network flushes. The two
limits do not share one budget. The timeout does not bound route startup
readiness or the reconnect budget. It is not configurable per endpoint.

## Startup readiness and reconnect

The consumer uses explicit consumer startup. `start()` spawns the consumer loop
and does not mark the route ready. The loop calls `mark_ready()` on the first
CONNACK. A fresh session (`session_present=false`) enqueues the SUBSCRIBE
requests first and does not wait for SUBACK. A retained session
(`session_present=true`) skips SUBSCRIBE and marks ready on CONNACK. A
retryable pre-ready connection error leaves startup pending, and a TLS
handshake error goes through the reconnect policy. A broker URL error, a TLS
configuration setup failure (such as an unreadable CA file or a missing `tls`
feature), or a subscribe failure calls `mark_failed()` immediately. Reconnect
exhaustion calls `mark_failed()` and fails pending startup. Exhaustion after
readiness returns an error but does not revoke a readiness signal already sent.

The consumer reconnect loop uses the effective `NetworkRetryPolicy`: the
endpoint override, or `[components.mqtt.reconnect]` when no override exists.
Defaults are `enabled=true`, `max_attempts=10`, `initial_delay_ms=100`,
`multiplier=2.0`, `max_delay_ms=30000`, and `jitter_factor=0.2`.
`max_attempts=0` is unlimited only while retries are enabled and
`max_attempts_absolute` is unset. `enabled=false` exhausts on the first
connection error. Each retry delay is cancellation-aware. When
the policy is exhausted, the loop records `e:mqtt:reconnect-exhaustion`, calls
`mark_failed()`, and returns a `ProcessorError`. A successful CONNACK resets
the attempt counter.

The producer driver loop uses the same policy delay for connection errors and
retries without exhaustion.

## Metrics

The producer emits
`camel_component_operations_total{component="mqtt",operation="publish",outcome}`
once per returned producer publish result. The consumer emits
`camel_component_operations_total{component="mqtt",operation="consume",outcome}`
once per completed dispatch. `outcome` is `success` or `failure`. An operation
outcome is not a broker confirmation. The effective per-component switch from
`[observability.metrics]` gates only this family.
Dropping a pending producer future before completion, or a cancellation-winning
consumer dispatch, records no outcome. One exception exists. On the confirmed
path (`confirmPublish=true`), a synchronous validation failure records
`publish/failure` and `e:mqtt:publish` before the future is returned. Dropping
that future does not undo the observation.

A failed observation also increments `camel_errors_total` with `e:mqtt:publish`
or `e:mqtt:consume`. The error family is never gated. The consumer also records
`e:mqtt:reconnect-exhaustion` when the reconnect policy is exhausted. Existing
`b-prime:mqtt:*` labels remain.

## Public API

`MqttProducer::new` is public and takes `rt: Arc<dyn RuntimeObservability>` as
its final parameter. `MqttEndpoint::create_producer` supplies the runtime. The
producer passes the runtime to the component metrics facade.

## Feature Flags

| Feature | Description |
|---------|-------------|
| `tls` | TLS support via `rumqttc/use-rustls` (enabled by default) |
| `default` | `["tls"]` |

## Language

**MqttEndpointConfig**:
Configuration for an MQTT endpoint. Route endpoints use the `mqtt://` scheme,
which is the only scheme the component registers. The broker URL uses `mqtt://`
for plain TCP or `mqtts://` for TLS, and the URI parser accepts both prefixes.
The config contains broker reference, topic, QoS, client ID, and connection
parameters.

**MqttBrokerConfig**:
Connection settings for a named MQTT broker defined in `[components.mqtt.brokers.*]`.

## Example dialogue

> "I get a TLS error when connecting to my MQTT broker."
> "TLS is enabled by default (`default = ["tls"]`). The broker URL scheme selects
> plain TCP (`mqtt://`) or TLS (`mqtts://`). Disabling default features
> (`default-features = false`) is optional for builds that do not need TLS
> support."
>
> "My MQTT connection hangs forever."
> "Each connection attempt has a 10-second timeout. The route reports ready
> only after the first CONNACK. A fresh session enqueues SUBSCRIBE first. A
> retained session skips SUBSCRIBE. The consumer retries by the reconnect
> policy and fails pending startup when that policy is exhausted."
>
> "Where can I see MQTT publish and consume outcomes?"
> "The component emits `camel_component_operations_total` with operation
> `publish` or `consume` when the component metrics switch is on. The switch
> gates only this family. A failed observation also increments the error
> family, which is never gated."
