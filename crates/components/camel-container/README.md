# camel-component-container

> Docker container component for [rust-camel](https://github.com/kennycallado/rust-camel)

## Overview

The Container component provides Docker container lifecycle management for rust-camel routes. It supports **producer** operations (list, run, start, stop, remove, exec, network management) and **consumer** mode (subscribe to Docker events).

## Features

- **Batteries Included**: Auto-pull images, auto-remove containers, sensible defaults
- **Container Lifecycle**: Create, start, stop, and remove containers
- **Volume Mounts**: Bind-mount host paths into containers
- **Command Exec**: Execute commands inside running containers
- **Network Management**: Create, connect, disconnect, list, and remove Docker networks
- **Event Streaming**: Subscribe to Docker daemon events (formatted for readability)
- **Container Tracking**: Track created containers for cleanup on shutdown (hot-reload safe)
- **Header-based Control**: Override operations and parameters via exchange headers (opt-in via `allowHeaderOverrides=true`)
- **Automatic Cleanup**: Orphaned containers are removed if start fails after create
- **Reconnection**: Consumer automatically reconnects on connection failures
- **Health Check**: Async Docker daemon ping probe
- **Graceful Shutdown**: Clean cancellation via `CancellationToken`

## Installation

Add to your `Cargo.toml`:

```toml
[dependencies]
camel-component-container = "*"
```

## URI Format

```
container:<operation>[?options]
```

## Operations

| Operation            | Mode     | Description                                |
| -------------------- | -------- | ------------------------------------------ |
| `list`               | Producer | List all containers                        |
| `run`                | Producer | Create and start a container from an image |
| `start`              | Producer | Start an existing container                |
| `stop`               | Producer | Stop a running container                   |
| `remove`             | Producer | Remove a container                         |
| `exec`               | Producer | Execute a command inside a running container |
| `network-create`     | Producer | Create a Docker network                    |
| `network-connect`    | Producer | Connect a container to a network           |
| `network-disconnect` | Producer | Disconnect a container from a network      |
| `network-remove`     | Producer | Remove a Docker network                    |
| `network-list`       | Producer | List Docker networks                       |
| `events`             | Consumer | Subscribe to Docker daemon events          |
| `logs`               | Consumer | Stream logs from a container               |

## URI Options

| Option                 | Default                       | Description                                                                                                                                                                  |
| ---------------------- | ----------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `image`                | -                             | Container image for `run` operation                                                                                                                                          |
| `name`                 | -                             | Container name for `run` operation                                                                                                                                           |
| `cmd`                  | -                             | Command to run in container (e.g., `sleep 30`)                                                                                                                               |
| `ports`                | -                             | Port mappings in format `hostPort:containerPort` (e.g., `8080:80,8443:443`)                                                                                                  |
| `env`                  | -                             | Environment variables in format `KEY=value` (e.g., `FOO=bar,BAZ=qux`)                                                                                                        |
| `network`              | -                             | Network mode (`bridge`, `host`, `none`, or custom network name). When unset, Docker uses `bridge` by default.                                                                |
| `volumes`              | -                             | Volume mounts in format `source:target[:ro\|rw]` separated by `,`                                                                                                            |
| `user`                 | -                             | User for exec operation                                                                                                                                                      |
| `workdir`              | -                             | Working directory for exec operation                                                                                                                                         |
| `detach`               | `false`                       | Run exec in background                                                                                                                                                       |
| `driver`               | `bridge`                      | Network driver for `network-create`                                                                                                                                          |
| `force`                | `false`                       | Force network-disconnect                                                                                                                                                     |
| `containerId`          | -                             | Container ID or name for `exec`, lifecycle (`start`/`stop`/`remove`), network-connect/disconnect operations, and the `logs` consumer; config fallback for those operations          |
| `follow`               | `true`                        | Follow log output (logs consumer only)                                                                                                                                       |
| `timestamps`           | `false`                       | Include timestamps in logs (logs consumer only)                                                                                                                              |
| `tail`                 | `all`                         | Number of lines to show from end of logs (e.g., `100`)                                                                                                                       |
| `autoPull`             | `true`                        | Automatically pull image if not present locally                                                                                                                              |
| `autoRemove`           | `true`                        | Automatically remove container when it exits                                                                                                                                 |
| `host`                 | `unix:///var/run/docker.sock` | Docker host (Unix socket only)                                                                                                                                               |
| `allowHeaderOverrides` | `false`                       | Accept the gated input headers listed under Input Headers (ADR-0032 security opt-in)                                                                                         |
| `allowedBindSources`   | empty                         | Comma-separated absolute host paths permitted as header-sourced bind sources; each entry is normalized lexically, and `/`, `..`, and relative entries fail endpoint creation |

## Headers

### Input Headers (for operations)

All seven input headers below are honored **only** when the endpoint sets
`allowHeaderOverrides=true` (default `false`). When `allowHeaderOverrides` is
`false`, the producer fails closed: if any one of the seven headers is present
on the exchange, the producer returns `ProcessorError` naming that header
before resolving the operation and before any Docker call. Endpoint
configuration is the only source when the option is off.

| Header                   | Description                                                                       |
| ------------------------ | --------------------------------------------------------------------------------- |
| `CamelContainerAction`   | Override operation (`list`, `run`, `start`, `stop`, `remove`, `exec`, `network-create`, etc.) |
| `CamelContainerImage`    | Container image (required for `run`)                                              |
| `CamelContainerId`       | Container ID (required for `start`, `stop`, `remove`)                             |
| `CamelContainerName`     | Container name (optional for `run`)                                               |
| `CamelContainerCmd`      | Override exec command                                                             |
| `CamelContainerNetwork`  | Network name/ID (network operations)                                              |
| `CamelContainerVolumes`  | Override volume mounts (`run` operation)                                          |

> **Warning — breaking change**: With `allowHeaderOverrides=true`,
> `CamelContainerAction` can change the operation of any endpoint (for example
> a `stop` endpoint can become `run` or `exec`), and the other six headers
> supply the image, volumes, command, container id, network, and name. Treat
> every untrusted exchange source (HTTP, Kafka/JMS/RabbitMQ, file) as able to
> select the container operation and parameters.
>
> Result headers are gated headers on the input side. A `run` producer writes
> `CamelContainerId`, a `network-create` producer writes
> `CamelContainerNetwork`, and the `logs` consumer stamps `CamelContainerId`.
> A sequential container route therefore needs `allowHeaderOverrides=true` on
> every downstream producer (for example `container:run` into
> `container:start` or `container:network-create` into
> `container:network-connect`) that reads a prior producer's or consumer's
> result header. Without the opt-in, the downstream producer fails naming that
> header.
>
> Header-sourced volume mounts (`CamelContainerVolumes`) allow named volumes
> without `allowedBindSources`. Host bind mounts from headers require the
> source to equal or lie under an `allowedBindSources` entry; `/`, any `..`
> component, and relative sources are rejected. A named volume stays allowed
> even though an operator-created `local` volume with `o=bind` can itself be a
> host bind.
> Endpoint-URI `volumes` mounts keep their existing semantics and are not
> gated by `allowedBindSources`.
>
> Previously, these headers were always honored. Routes that set any of the
> seven headers without `allowHeaderOverrides=true` now fail closed and must be
> updated.

### Output Headers (from responses)

| Header                       | Description                                                         |
| ---------------------------- | ------------------------------------------------------------------- |
| `CamelContainerActionResult` | Operation result (`success`)                                        |
| `CamelContainerId`           | Created container ID (from `run`), or container ID for logs         |
| `CamelContainerExecId`       | Exec instance ID (detached exec)                                    |
| `CamelContainerExitCode`     | Command exit code (`exec` operation)                                |
| `CamelContainerNetwork`      | Created network ID (`network-create`)                               |
| `CamelContainerLogStream`    | Log stream type: `stdout`, `stderr`, `console` (logs consumer only) |
| `CamelContainerLogTimestamp` | Log timestamp when `timestamps=true` (logs consumer only)           |

## Usage

### Simple Container Run (Batteries Included)

The simplest way to run a container - just specify the image:

```rust
use camel_builder::{RouteBuilder, StepAccumulator};
use camel_component_container::ContainerComponent;

let route = RouteBuilder::from("timer:tick?period=60000")
    .to("container:run?image=alpine:latest&cmd=sleep 30&autoRemove=true")
    .to("log:info?showHeaders=true")
    .build()?;
```

This will:

1. Pull `alpine:latest` if not present (`autoPull=true` by default)
2. Run `sleep 30` in the container
3. Auto-remove the container when it exits (`autoRemove=true`)

### Listing Containers

```rust
use camel_builder::{RouteBuilder, StepAccumulator};
use camel_component_container::ContainerComponent;

let route = RouteBuilder::from("timer:tick?period=60000")
    .to("container:list")
    .to("log:info?showBody=true")
    .build()?;
```

### Running a Container with Custom Name

```rust
let route = RouteBuilder::from("direct:run-container")
    .set_header("CamelContainerImage", Value::String("alpine:latest".into()))
    .set_header("CamelContainerName", Value::String("my-alpine".into()))
    .to("container:run?allowHeaderOverrides=true")
    .to("log:info?showHeaders=true")
    .build()?;
```

### Running a Web Server with Port Mapping

```rust
// Run nginx with port 8080 on host → 80 in container
let route = RouteBuilder::from("timer:start?delay=5000&repeatCount=1")
    .to("container:run?image=nginx:latest&ports=8080:80&autoRemove=false")
    .to("log:info?message=Web server running at http://localhost:8080")
    .build()?;
```

> **Note**: If port mapping doesn't work on your system (firewall issues), use `network=host` instead. The container will share the host's network stack and ports don't need mapping:
>
> ```rust
> .to("container:run?image=nginx:latest&network=host&autoRemove=false")
> // nginx will be accessible at http://localhost:80
> ```

### Running a Container with Environment Variables

```rust
// Run a container with custom environment variables
let route = RouteBuilder::from("timer:start?delay=5000&repeatCount=1")
    .to("container:run?image=postgres:15&env=POSTGRES_PASSWORD=secret,POSTGRES_DB=mydb&ports=5432:5432")
    .to("log:info?message=Database running on localhost:5432")
    .build()?;
```

### Stopping and Removing a Container

```rust
let route = RouteBuilder::from("direct:cleanup")
    .set_header("CamelContainerId", Value::String("container-123".into()))
    .to("container:stop?allowHeaderOverrides=true")
    .to("container:remove?allowHeaderOverrides=true")
    .build()?;
```

### Subscribing to Docker Events

Events are formatted for readability:

```
[CREATE] Container my-container (alpine:latest)
[START]  Container my-container
[DIE]    Container my-container (exit: 0)
[DESTROY] Container my-container
```

```rust
let route = RouteBuilder::from("container:events")
    .to("log:info?showBody=true")
    .build()?;
```

### Dynamic Operation via Header

```rust
// Override operation at runtime
let route = RouteBuilder::from("direct:container-op")
    .set_header("CamelContainerAction", Value::String("list".into()))
    .to("container:run?allowHeaderOverrides=true")  // Base URI, overridden by header
    .build()?;
```

### Streaming Container Logs

The `logs` consumer streams log output from a container:

```rust
// Stream logs from a container
let route = RouteBuilder::from("container:logs?containerId=my-app&timestamps=true")
    .to("log:info?showHeaders=true")
    .build()?;
```

Each log line becomes an exchange with:

- **Body**: The log line content
- **CamelContainerId**: Container ID/name
- **CamelContainerLogStream**: `stdout` or `stderr`
- **CamelContainerLogTimestamp**: Timestamp (when `timestamps=true`)

Options:

- `follow=true` (default): Stream new logs as they arrive
- `follow=false`: Get historical logs and exit
- `tail=100`: Get last 100 lines only
- `timestamps=true`: Include Docker timestamps

```yaml
# YAML DSL example
routes:
  - id: "nginx-logs"
    from: "container:logs?containerId=nginx-demo&timestamps=true"
    steps:
      - log: "[${header.CamelContainerLogStream}] ${body}"
```

### Running a Container with Volumes

```rust
let route = RouteBuilder::from("timer:start?delay=5000&repeatCount=1")
    .to("container:run?image=nginx:latest&volumes=/host/html:/usr/share/nginx/html:ro&ports=8080:80&autoRemove=false")
    .to("log:info?message=nginx serving from /host/html")
    .build()?;
```

Multiple volumes are comma-separated:

```rust
.to("container:run?image=postgres:15&volumes=/data/pg:/var/lib/postgresql/data,/data/backup:/backup&autoRemove=false")
```

Header-sourced volumes (`CamelContainerVolumes`) require
`allowHeaderOverrides=true`. Host bind sources must be listed in
`allowedBindSources` (comma-separated absolute paths); named volumes stay
allowed without it. `/`, `..` components, and relative sources are rejected:

```rust
let route = RouteBuilder::from("direct:run-with-volumes")
    .set_header(
        "CamelContainerVolumes",
        Value::String("/srv/app/data:/data:ro,named-cache:/cache".into()),
    )
    .to("container:run?image=alpine:latest&allowHeaderOverrides=true&allowedBindSources=/srv/app")
    .build()?;
```

Endpoint-URI `volumes` mounts (above) are not gated by `allowedBindSources`
and keep their existing semantics.

### Executing Commands in Containers

Attached (waits for output):

```rust
let route = RouteBuilder::from("direct:exec")
    .set_header("CamelContainerId", Value::String("my-container".into()))
    .set_header("CamelContainerCmd", Value::String("uname -a".into()))
    .to("container:exec?allowHeaderOverrides=true")
    .to("log:info?showBody=true")
    .build()?;
```

Detached (runs in background):

```rust
let route = RouteBuilder::from("direct:exec-bg")
    .set_header("CamelContainerId", Value::String("my-container".into()))
    .to("container:exec?cmd=sleep 60&detach=true&allowHeaderOverrides=true")
    .to("log:info?showHeaders=true")
    .build()?;
```

With user and working directory:

```rust
let route = RouteBuilder::from("direct:exec-user")
    .set_header("CamelContainerId", Value::String("my-container".into()))
    .to("container:exec?cmd=ls -la&user=root&workdir=/app&allowHeaderOverrides=true")
    .to("log:info?showBody=true")
    .build()?;
```

### Network Operations

```rust
let route = RouteBuilder::new()
    .route_id("network-demo")
    .from("direct:net-create")
    .to("container:network-create?driver=bridge")
    .set_header("CamelContainerNetwork", Value::String("my-net".into()))
    .to("log:info?showHeaders=true")
    .build()?;

let route = RouteBuilder::new()
    .route_id("network-connect")
    .from("direct:net-connect")
    .set_header("CamelContainerId", Value::String("my-container".into()))
    .set_header("CamelContainerNetwork", Value::String("my-net".into()))
    .to("container:network-connect?allowHeaderOverrides=true")
    .build()?;

let route = RouteBuilder::new()
    .route_id("network-list")
    .from("timer:tick?period=60000")
    .to("container:network-list")
    .to("log:info?showBody=true")
    .build()?;

let route = RouteBuilder::new()
    .route_id("network-disconnect")
    .from("direct:net-disconnect")
    .set_header("CamelContainerId", Value::String("my-container".into()))
    .set_header("CamelContainerNetwork", Value::String("my-net".into()))
    .to("container:network-disconnect?force=true&allowHeaderOverrides=true")
    .build()?;

let route = RouteBuilder::new()
    .route_id("network-remove")
    .from("direct:net-remove")
    .set_header("CamelContainerNetwork", Value::String("my-net".into()))
    .to("container:network-remove?allowHeaderOverrides=true")
    .build()?;
```

## Error Handling

The component provides clear, actionable error messages:

- **Image not found**: `Image 'foo' not found locally. Set autoPull=true to pull automatically, or run: docker pull foo`
- **Auth required**: `Authentication required for image 'private/image'. Configure Docker credentials: docker login`
- **Container conflict**: `Container name 'my-container' already exists. Use a unique name or remove the existing container first`
- **Missing headers**: Specific messages indicating which header is required
- **Connection failures**: Clear Docker daemon connection errors

## Known Limitations

- **Local sockets only**: TCP/TLS Docker hosts are not supported; use a Unix socket or Windows named pipe
- **No event filtering**: The `events` consumer receives all Docker events
- **No SELinux labels**: Volume mount options `:z` and `:Z` are not supported
- **No image operations**: `pull`, `build`, `push`, `tag` are not implemented (use `autoPull=true` instead)

## Example: Full Lifecycle

```rust
use std::time::{SystemTime, UNIX_EPOCH};
use camel_component_api::{CamelError, Value};
use camel_builder::{RouteBuilder, StepAccumulator};
use camel_component_container::{ContainerComponent, HEADER_CONTAINER_NAME};
use camel_component_direct::DirectComponent;
use camel_component_log::LogComponent;
use camel_component_timer::TimerComponent;
use camel_core::context::CamelContext;

#[tokio::main]
async fn main() -> Result<(), CamelError> {
    let mut ctx = CamelContext::new();
    ctx.register_component(TimerComponent::new());
    ctx.register_component(LogComponent::new());
    ctx.register_component(DirectComponent::new());
    ctx.register_component(ContainerComponent::new());

    // Run a container every 20s with auto-pull and auto-remove
    let route = RouteBuilder::from("timer:lifecycle?period=20000")
        .route_id("container-lifecycle")
        .process(|mut exchange| async move {
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis();
            let name = format!("example-{}", timestamp);
            exchange.input.set_header(HEADER_CONTAINER_NAME, Value::String(name));
            Ok(exchange)
        })
        .to("container:run?image=alpine:latest&cmd=sleep 15&autoRemove=true&allowHeaderOverrides=true")
        .to("log:info?showHeaders=true")
        .build()?;

    ctx.add_route_definition(route).await?;
    ctx.start().await?;

    tokio::signal::ctrl_c().await.ok();
    ctx.stop().await?;
    Ok(())
}
```

## YAML DSL

The container component works with the YAML DSL:

```yaml
routes:
  - id: "container-monitor"
    from: "timer:tick?period=60000"
    steps:
      - log: "Listing containers..."
      - to: "container:list"
      - to: "log:info?showBody=true"

  - id: "run-container"
    from: "timer:run?period=30000"
    steps:
      - to: "container:run?image=alpine:latest&cmd=sleep 10&autoRemove=true"
      - to: "log:info?showHeaders=true"

  - id: "container-events"
    from: "container:events"
    steps:
      - log: "${body}"
```

## Cleanup on Shutdown

Containers created via `run` operation are tracked globally. Call `cleanup_tracked_containers()` on shutdown to force-remove any containers that are still running:

```rust
use camel_component_container::cleanup_tracked_containers;

#[tokio::main]
async fn main() -> Result<(), CamelError> {
    // ... setup routes and context ...

    ctx.start().await?;

    tokio::signal::ctrl_c().await.ok();
    ctx.stop().await?;

    // Cleanup any tracked containers (important for hot-reload)
    cleanup_tracked_containers().await;

    Ok(())
}
```

This is especially important for:

- **Hot-reload scenarios**: Prevents orphaned containers when the application restarts
- **Long-running containers**: Ensures cleanup even if containers haven't finished naturally
- **Graceful shutdown**: Guarantees no containers are left behind

Note: With `autoRemove=true` (the default), Docker will automatically remove containers when they exit naturally. The cleanup function handles cases where the application exits before containers finish.

## Global Configuration

Configure default Docker host in `Camel.toml` that applies to all Container endpoints:

```toml
[default.components.container]
docker_host = "unix:///var/run/docker.sock"  # Docker daemon socket (default)
```

### Non-default Docker Socket

```toml
[production.components.container]
docker_host = "unix:///run/user/1000/docker.sock"
```

Remote TCP/TLS Docker hosts are not supported. `docker_host` accepts Unix sockets and Windows named pipes only.

URI parameter `host` always overrides global default:

```rust
// Uses global docker_host
.to("container:list")

// Overrides to use different host
.to("container:list?host=unix:///var/run/docker.sock")
```

## Health Check

The `container` component registers an async health check via `AsyncHealthCheck`.

- **Probe**: Docker daemon ping via `Docker::ping()`
- **Healthy**: Docker daemon responds to ping
- **Unhealthy**: Docker daemon unreachable or ping fails/times out

Health checks are exposed via the health server:

```toml
[observability.health]
enabled = true
port = 8080
```

## Documentation

- [API Documentation](https://docs.rs/camel-component-container)
- [Repository](https://github.com/kennycallado/rust-camel)

## License

Apache-2.0

## Contributing

Contributions are welcome! Please see the [main repository](https://github.com/kennycallado/rust-camel) for details.
