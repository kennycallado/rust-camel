# camel-component-ws

> WebSocket client/server component for rust-camel

## Overview

`camel-component-ws` adds WebSocket endpoints to rust-camel for inbound server consumers, outbound client consumers, and outbound client producers.

## URI Format

```text
ws://host:port/path[?options]
wss://host:port/path[?options]
```

## Features

- **Server Consumer**: accept incoming WebSocket connections and feed route exchanges
- **Client Consumer**: dial out to a remote WebSocket server; each pushed frame becomes a route exchange (`consumeAsClient=true`)
- **Client Producer**: connect to remote WebSocket endpoints and send/receive frames
- **Server-send mode**: send to all local clients (broadcast) or specific connections
- **TLS**: secure server/client URIs via `wss://` (rustls, no OpenSSL dependency)
- **Runtime enforcement**: max connections, message size, heartbeat, and idle timeout
- **Health Check**: Async TCP listener probe for WebSocket server connectivity

## Installation

Add to your `Cargo.toml`:

```toml
[dependencies]
camel-component-ws = "*"
```

## URI Parameters

| Parameter | Default | Description |
|-----------|---------|-------------|
| `maxConnections` | `100` | Maximum concurrent connections for the endpoint path |
| `maxMessageSize` | `65536` | Maximum inbound message size (bytes) |
| `consumeAsClient` | `false` | Consumer dials out as a WebSocket client; each pushed frame becomes one exchange |
| `sendToAll` | `false` | Default producer behavior for local server-send mode |
| `heartbeatIntervalMs` | `0` | Ping interval in milliseconds (`0` disables heartbeat) |
| `idleTimeoutMs` | `0` | Idle timeout in milliseconds (`0` disables timeout) |
| `maxConnectionLifetimeMs` | `0` | Maximum server-mode connection lifetime in milliseconds (`0` disables; the earlier of the token `exp` and this bound applies) |
| `connectTimeoutMs` | `10000` | Client connect timeout in milliseconds (10s) |
| `responseTimeoutMs` | `30000` | Client response timeout in milliseconds |
| `allowOrigin` | `*` | Allowed Origin header for WS upgrade requests |
| `tlsCert` | _(none)_ | TLS certificate path (required for `wss` consumer) |
| `tlsKey` | _(none)_ | TLS private key path (required for `wss` consumer) |

## Exchange Headers

| Header | Direction | Description |
|--------|-----------|-------------|
| `CamelWsConnectionKey` | Consumer → route | Unique connection key for the current client |
| `CamelWsPath` | Consumer → route | Request path that received the message |
| `CamelWsRemoteAddress` | Consumer → route | Remote peer socket address |
| `CamelWsSendToAll` | Route → producer | If `true`, producer broadcasts to all local clients |
| `sendToAll` | Route → producer | Fallback for `CamelWsSendToAll` (checked if not set) |
| `CamelWsMessageType` | Route → producer; client consumer → route | Outbound type: `text` (default) or `binary`; client consumer sets it from the wire frame type |

## Usage (DSL)

### WebSocket Consumer Route

```rust
use camel_builder::RouteBuilder;
use camel_component_ws::WsComponent;
use camel_core::CamelContext;

let mut ctx = CamelContext::new();
ctx.register_component("ws", Box::new(WsComponent));

ctx.add_route(
    RouteBuilder::from("ws://0.0.0.0:9000/chat?maxConnections=200")
        .process(|ex| async move {
            // ex.input contains CamelWsConnectionKey / CamelWsPath / CamelWsRemoteAddress
            Ok(ex)
        })
        .build()?
).await?;
```

In server mode, `maxMessageSize` is applied at the protocol layer on upgrade as both the
message limit and the frame limit. An oversized or fragmented-over-limit message is rejected
before assembly; the connection closes with code 1009 when the transport permits delivery
(bounded close-send deadline). The frame cap also covers control frames (Ping, Pong, Close),
so a `maxMessageSize` below 125 bytes rejects larger control frames; a limit above 16 MiB
raises the frame ceiling above the tungstenite 16 MiB default.

### Connection lifetime and policy closure

A server-mode connection has a deadline. The deadline uses the authenticated principal integer
`exp` claim (Unix seconds) and the `maxConnectionLifetimeMs` URI parameter or the
`max_connection_lifetime_ms` component option (default `0` = unlimited). The earlier bound
applies. A non-integer or negative `exp` adds no bound. An already-expired connection is not
registered and closes with close code `1008`. At the deadline the server removes the registry
key at the close decision and closes the connection gate. No application write starts after the
gate closes. An idle sink that accepts the close frame within the 1 s close deadline gets close
code `1008`. An in-flight application write or a blocked sink is disconnected without `1008`.
The deadline stays live while an inbound dispatch or a policy evaluation is pending.

In-place policy publication uses `WsAppState::publish_path_policy`. It holds the dispatch write
guard, returns `false` and writes nothing when the path has no dispatch entry or no registry,
marks the path managed, and writes the plan. Each established connection checks the path policy
on a 1 s tick. The admitted authentication snapshot holds the plan `provider_ref`, the retained
`ProviderEntry` identity, and the effective audience binding (the plan binding when present,
else the provider entry binding). An equal-content provider rebuild is a different entry
instance and closes protected sockets (fail-closed). A missing carrier, missing provider, or
non-equivalent snapshot closes with `1008`. An equivalent snapshot under a changed plan runs
`enforce_dispatch` and the `Authorized` policy evaluation in one shared 2 s evaluation episode.
Replacements share that episode budget. A stale grant is discarded. A timeout, error, or
non-`Granted` decision closes with `1008`. An absent policy entry, absent plan, or `Public` plan
keeps an established connection open and keeps the admitted snapshot.

The first policy publication marks the path managed. `finish_start` with a security context
also marks it managed. Only a later start without a security context clears the marker and
removes the plan. A managed path with an absent plan refuses new admission with 403. A legacy
path that was never managed keeps the `Public` pass-through. Stop removes the path state.

A per-frame policy denial is an accepted residual. The route policy layer denies the offending
inbound frame Exchange, but the WebSocket loop does not close the socket. The connection stays
registered and still receives server pushes.

### WebSocket Client Consumer

```rust
let route = RouteBuilder::from("ws://127.0.0.1:9000/feeds?consumeAsClient=true")
    .process(|ex| async move {
        // ex.input contains the pushed frame body (String for text, bytes for binary)
        // and CamelWsMessageType = "text" | "binary"
        Ok(ex)
    })
    .build()?;
```

`consumeAsClient=true` turns the `from:` endpoint into an outbound client: the consumer dials the
remote server and creates one exchange per pushed frame. Text frames arrive as String bodies,
binary frames as bytes, with `CamelWsMessageType` set to `text` or `binary`; ping/pong frames are
handled transparently. Frames larger than `maxMessageSize` are dropped (warn log + error metric)
and the connection stays up.

- **Reconnect**: on disconnect the consumer runs one fresh bounded reconnect sequence governed by
  `WsConfig.reconnect` (a `NetworkRetryPolicy` — set it via the `[components.ws.reconnect]` TOML
  section or programmatically on `WsComponent::with_config`). Frames resume on the re-established
  connection without a route restart; policy exhaustion fails the consumer task so route
  supervision sees it.
- **Startup**: readiness is signalled only after the first successful connect. An unreachable
  remote fails route start once the policy is exhausted (no silent no-op route).
- **wss**: `wss://` client-consumer URIs work with native root certificates. As a crate-wide side
  effect of the TLS feature, `wss://` producer routes also connect over TLS now.

### WebSocket Client Producer

```rust
let route = RouteBuilder::from("direct:send")
    .to("ws://127.0.0.1:9000/chat?responseTimeoutMs=5000")
    .build()?;
```

### Local Server Broadcast

```rust
use serde_json::Value;

let route = RouteBuilder::from("direct:broadcast")
    .set_header("CamelWsSendToAll", Value::Bool(true))
    .set_header("CamelWsMessageType", Value::String("text".into()))
    .to("ws://127.0.0.1:9000/chat")
    .build()?;
```

### Local Server Targeted Send

```rust
use serde_json::Value;

let route = RouteBuilder::from("direct:target")
    .set_header(
        "CamelWsConnectionKey",
        Value::String("conn-a,conn-b".to_string())
    )
    .to("ws://127.0.0.1:9000/chat")
    .build()?;
```

### Secure WSS Consumer

```rust
let route = RouteBuilder::from(
    "wss://0.0.0.0:9443/secure?tlsCert=/etc/certs/server.pem&tlsKey=/etc/certs/server.key"
)
.build()?;
```

## Camel.toml Example

```toml
[default.components.ws]
max_connections = 200
max_message_size = 131072
heartbeat_interval_ms = 15000
idle_timeout_ms = 60000
max_connection_lifetime_ms = 0
connect_timeout_ms = 5000
response_timeout_ms = 10000
```

Explicitly configured component-level options override URI parameters; URI parameters override the
built-in defaults. `heartbeat_interval_ms` and `idle_timeout_ms` also act on client-consumer
(`consumeAsClient=true`) endpoints: component-level values override URI values, and the
client-consumer parse rejection of `idleTimeoutMs <= heartbeatIntervalMs` applies there too.

### Reconnection config

Reconnection is configured once, as a structured policy — there is no URI override:

```toml
[components.ws.reconnect]
enabled = true
max_attempts = 5
initial_delay_ms = 1000
multiplier = 2.0
max_delay_ms = 30000
jitter_factor = 0.0
# max_attempts_absolute = 10  # optional hard cap on total attempts
```

In a profile document, nest it as `[default.components.ws.reconnect]`. The flat URI parameters
`reconnect`, `reconnectMaxAttempts` and `reconnectDelayMs` were removed. Routes that still carry
them fail at endpoint creation with an error naming `[components.ws.reconnect]` (TOML) or
`reconnect_policy` (code); move their values into the section above. Without the section, the ws
defaults apply (enabled, 5 attempts, 1000 ms initial delay, no jitter).

## Health Check

The `camel-component-ws` component registers an async health check via `AsyncHealthCheck`.

- **Probe**: Opens a TCP connection to the WebSocket server listener
- **Healthy**: TCP socket bound and accepting connections
- **Degraded**: TCP connect fails or times out

Health checks are exposed via the health server:

```toml
[observability.health]
enabled = true
port = 8080
```

## Documentation

- [API Documentation](https://docs.rs/camel-component-ws)
- [Repository](https://github.com/kennycallado/rust-camel)

## License

Apache-2.0

## Contributing

Contributions are welcome! Please see the [main repository](https://github.com/kennycallado/rust-camel) for details.
