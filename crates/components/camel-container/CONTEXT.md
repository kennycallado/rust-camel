# camel-container

Docker container lifecycle component for rust-camel. Producer operations: list, run, start, stop, remove, exec, and network management (create/connect/disconnect/list/remove). Consumer mode: subscribes to Docker daemon events or container logs and emits one Exchange per event/log line.

## Language

**ContainerEndpoint**:
Endpoint for `container:<operation>` URIs; routes the operation through the Docker daemon.
_Avoid_: docker address, container address

**ContainerProducer**:
Producer that performs container operations (list/run/start/stop/remove/exec/network-create/network-connect/network-disconnect/network-list/network-remove).
_Avoid_: container operator, docker sender

**ContainerConsumer**:
Consumer that subscribes to Docker daemon events and emits one Exchange per event.
_Avoid_: event subscriber, docker listener

**ContainerTracker**:
Internal state that records created containers for cleanup on shutdown; safe for hot-reload.
`CONTAINER_TRACKER` is one process-global static shared by all `CamelContext` instances and tests in the process. This accepted trade-off preserves cleanup state across route hot-reload. It does not provide the multi-context or test isolation of the component-owned `ProviderMap` in ADR-0020.
_Avoid_: container registry, container state

**Auto-pull**:
When a `run` operation references an image not present locally, the producer pulls it before creating the container.
_Avoid_: image fetch, automatic pull

**allowHeaderOverrides**:
Endpoint boolean parameter (default `false`) that opts a container producer into reading the seven gated input headers (`CamelContainerAction`, `CamelContainerImage`, `CamelContainerVolumes`, `CamelContainerCmd`, `CamelContainerId`, `CamelContainerNetwork`, `CamelContainerName`). This is the ADR-0032 trust boundary: exchange data is untrusted and must not choose the operation, image, binds, or command unless the endpoint explicitly opts in.
_Avoid_: header runtime enable, dynamic headers flag

**allowedBindSources**:
Endpoint parameter listing comma-separated absolute host paths that header-sourced volume mounts may use as bind sources (default empty). Entries are normalized lexically; `/`, `..` components, and relative sources fail endpoint creation with `InvalidUri`. A header-sourced bind source is accepted only when it equals or lies under an allowed entry (path-component prefix). Named volumes stay allowed; endpoint-URI `volumes` mounts are not affected.
_Avoid_: bind allowlist, host path filter

**Header-override gate**:
The fail-closed check at producer entry that rejects any present gated header with `ProcessorError` naming it when `allowHeaderOverrides` is `false`. It runs before operation resolution and any Docker call, and it treats result headers on the input side as gated too: `CamelContainerId` from `run`, `CamelContainerNetwork` from `network-create`, and consumer stamps such as the logs consumer's `CamelContainerId` fail a downstream default producer. Endpoint configuration wins when the option is off.
_Avoid_: header check, override filter

## Log-level policy

Per ADR-0012.

**Labels wired in Phase B (commit 5dcb80e1):**
All 4 sites are category (e) outside-contract: the Docker daemon operation failed and the route cannot meaningfully retry (daemon down, image not found, container ID invalid). Each site calls `runtime.metrics().increment_errors(route_id, label)` then logs at `error!` with `// log-policy: outside-contract`:
- `e:container:events-connect` (`ContainerConsumer::start_events_consumer`, initial connection failure)
- `e:container:events-stream` (`ContainerConsumer::start_events_consumer`, event stream broken mid-flight)
- `e:container:logs-connect` (`ContainerConsumer::start_logs_consumer`, initial connection failure)
- `e:container:logs-stream` (`ContainerConsumer::start_logs_consumer`, log stream broken mid-flight)

## Example dialogue

> "What happens if the Docker daemon goes down while consuming events?"
> "The container consumer's reconnect loop retries with exponential backoff. If all retries are exhausted, it records an error via `increment_errors` with label `e:container:events-connect`, logs at `error!` with `// log-policy: outside-contract`, and returns the error."

> "Can I track created containers for cleanup?"
> "Yes — the ContainerTracker records every container created by a `run` operation. On shutdown, it removes orphaned containers. The tracker is safe for hot-reload: stopping and restarting a route does not lose tracked containers."
> "Is ContainerTracker isolated per CamelContext?"
> "No. `CONTAINER_TRACKER` is process-global, so cleanup state is shared across contexts and tests in the same process. This is an accepted trade-off for retaining cleanup state across route hot-reload."

> "A route sets `CamelContainerImage` on an exchange and calls `container:run`. It used to work. Why does it fail now?"
> "Container header overrides are opt-in. With `allowHeaderOverrides` unset (default `false`), the producer's entry gate sees the gated header and fails with `ProcessorError` naming `CamelContainerImage` before any Docker call. Set `allowHeaderOverrides=true` on that endpoint if the exchange source is trusted, or move the value into the endpoint URI and stop setting the header."

> "We chained `container:run` into `container:start` and only opted in on the first endpoint. Why does the second fail?"
> "Result headers are gated headers on the input side. `run` writes `CamelContainerId` into the exchange; the downstream `container:start` still sees it as input. Without `allowHeaderOverrides=true` its gate rejects `CamelContainerId`. The same applies to `CamelContainerNetwork` after `network-create` and to the logs consumer's `CamelContainerId` stamp. A sequential container route needs the opt-in on every downstream producer that reads a prior result header."
