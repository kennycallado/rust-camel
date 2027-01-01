# WebSocket component

This file defines crate-local terms and invariants. See `../CONTEXT.md` for the shared
Component, Endpoint, Consumer, and Producer terms.

## Language

**`WsComponent` / `WssComponent`**:
Components for plain and TLS WebSocket Endpoints. Each Endpoint can create an inbound Consumer or
an outbound Producer.

**`ServerRegistry`**:
Process-wide owner of shared inbound servers. It keys servers by port and keeps them alive after
the last Consumer stops. Paths can register and deregister independently on one server.

**`WsConnectionRegistry`**:
Per-path registry of active WebSocket connections. Producers use it for targeted or broadcast
delivery. The accept path resolves a connection's registry from the accepting
server's owned per-path map on `WsAppState`, so a connection can only register
into its own server's registry (server-scoped). `GLOBAL_CONNECTION_REGISTRIES`
remains the producer-facing full-triple `(host, port, path)` index written by
consumer start/stop.

 **`dispatch_handler`**:
Inbound upgrade handler. It checks path and origin, then runs the unified transport auth kernel
handshake (`WsKernelAuth`) for an `Authenticated` or `Authorized` compiled plan; `Public` is the
compiled access mode that skips credential extraction, not the absence of security. For an
`Authorized` plan the policy runs once at upgrade against an admission Exchange (empty body,
`CamelWsPath` and `CamelWsRemoteAddress` only, carrier installed; no copied handshake headers) and
a denial rejects with 403 before the upgrade with no registry insert; `Public` and `Authenticated`
plans perform no policy evaluation at upgrade. The per-frame policy layer keeps evaluating every
inbound frame. An in-flight upgrade verifies the same binding (dispatch sender identity) before
registering. Admission also computes the connection deadline and refuses an already-expired
connection without a registry insert. A managed path with an absent plan rejects new admission
with 403; a legacy path without a plan stays `Public` pass-through.

## Test seam

`ServerRegistry::new()` builds an isolated pair: a private port map and a private
`TlsReloadRegistry`. It shares no state with the process global.
`WsConsumer::with_server_registry(cfg, rt, reg)` injects that instance;
`WsConsumer::new()` passes `ServerRegistry::global_arc()`. Every method is
instance-scoped, so `reset()`, `ref_count_for_test()`, and `bound_addr_for_test()`
act on the injected instance. `tls_registry()` returns the instance's TLS registry,
so a handler registered by an isolated server is not visible to the global.
Production paths still resolve to the process-global instance — the consumer default
uses `ServerRegistry::global_arc()` (same allocation as `global()`), and the runtime
reload bus reads `TlsReloadRegistry::global()`.
`GLOBAL_CONNECTION_REGISTRIES` is a separate global kept as the producer-facing
exact-key full-triple `(host, port, path)` index; accept-path resolution is
server-scoped `WsAppState` state (bd rc-9xzlw), so this seam is unchanged.

## Client-consumer role

**`WsClientConsumer`**:
Consumer built when a route's `from:` endpoint carries `consumeAsClient=true`. It dials out to the
endpoint's host/port/path as a WebSocket client and turns each pushed frame into one Exchange
(`Text` → String body, `Binary` → bytes body, header `CamelWsMessageType` = `text`/`binary`;
`Ping`/`Pong` are transparent). `consumeAsClient` is a strict boolean URI parameter, default
`false`; absent or `false` keeps the existing server mode (`WsConsumer`), so the option is an
applicability switch, not a third role. In client mode both liveness knobs are consumed:
`heartbeatIntervalMs > 0` sends a WebSocket `Ping` from the frame loop's own `select` arm (no
second writer task; a pending application-frame delivery skips the tick), and `idleTimeoutMs > 0`
arms an idle deadline anchored to the last inbound frame — the consumer's own Pings do not extend
it, any inbound frame resets it, and while a frame delivery is pending the window pauses and
restarts once the delivery completes. On expiry the consumer logs `warn!` (idle interval +
redacted URL) and takes the existing reconnect path; `0` keeps each knob off. Client-consumer
parsing rejects `idleTimeoutMs <= heartbeatIntervalMs` when both are set. Frames larger than
`maxMessageSize` are dropped with a `warn!` and an error metric; the connection and subsequent
frames keep flowing. Concurrency is
`Sequential`; delivery goes through the bounded consumer-to-pipeline channel, so reads pause while
the route is backpressured. Connect observability is owned solely by the retry helper
(ADR-0066 D6/D13); frame outcomes flow through the lever-gated component-metrics facade
(`observe("ws", "frame", failed)`).

**`ClientConnState`**:
Connection lifecycle published on a `watch` channel: `Connecting` (attempt in flight),
`Connected` (handshake done, frames flow), `Reconnecting` (transient failure, bounded reconnect
sequence in flight), `Exhausted` (reconnect policy exhausted). Each disconnect starts ONE fresh
bounded sequence via `NetworkRetryPolicy` (the single canonical surface is `WsConfig.reconnect`;
the flat `reconnect*` URI parameters are tombstoned); exhaustion fails the consumer task so Route
supervision sees it. Startup is
`ConsumerStartupMode::Explicit`: `mark_ready` only after the first successful connect, fail-loud
`Err` when the initial connect exhausts the policy. The passive `ws-client` health check reads the
watch (no probe connections); `Connected` is healthy, every other state is unhealthy.

**TLS posture**:
Production `wss://` client connects use native root certificates (tokio-tungstenite
`rustls-tls-native-roots` feature; connector `None`). The feature is crate-wide, so the unchanged
producer's `connect_async` also becomes TLS-capable — an acknowledged side effect: `wss://`
producer routes that previously failed on connect now work. Tests inject a test-CA connector for
deterministic trust.

## Lifecycle and security invariants

- `ServerRegistry::get_or_spawn` creates at most one server per port. The first registration fixes
  the host and TLS mode. A later registration with the other host fails with
  `CamelError::EndpointCreationFailed` whose message is
  `ws server on port {p} bound to {a}, requested {b}`; a later registration with the other TLS
  mode fails with the existing TLS-mode mismatch error. A rejected caller holds no reference.
  Reuse requires a matching host: surrounding IPv6 brackets are stripped, comparison is
  case-insensitive, and parsed IP addresses are compared when both sides parse (`[::1]` equals
  `::1`); host aliases fail closed (`localhost` does not match `127.0.0.1`, `0.0.0.0` does not
  match `127.0.0.1`). The bind host is distinct from the exact staged-listener map key: for
  `get_or_spawn` it is the requested `host` argument, and for `get_or_spawn_with_listener` it is
  the injected listener's `local_addr().ip()` string.
- `ServerRegistry::release` removes the Consumer reference but does not stop the server. Consumer
  shutdown removes its path, policy, and connection registry.
- `WsConsumer::stop` first settles in-flight work: it waits (bounded by the configured drain
  budget, propagated through the consumer stop-budget slot) on the context-global in-flight gauge
  (rc-nftni claims minted at frame dispatch) before broadcasting `Close(1001)` and removing the
  connection registry, so an exchange inside a delayed route step still echoes back during
  graceful shutdown. On expiry it warns and fails open to the prior teardown. When no budget is
  propagated — suspend, direct stops — the bound falls back to the 5 s
  `WS_STOP_SETTLE_TIMEOUT_FALLBACK` constant. Because the gauge is context-global, suspending an
  idle WS route in a context where another route holds claims can now wait up to the same bound
  before proceeding.
- `WsReloadHandler::matches` matches `wss` servers by port and intentionally ignores host. This
  mirrors the port-keyed `ServerRegistry`.
- Plain WS binds its TCP listener before `ConsumerContext::mark_ready`. WSS also binds its
  listener before delegation (`spawn_server` serves a pre-bound listener via `from_tcp_rustls`);
  `listening()` now signals that the serve/accept loop actually started. `WsConsumer::start`
  awaits `axum_server::Handle::listening()` before signalling readiness. On serve failure
  (`listening()` returns `None`) `start` returns `Err`, so the route
  never marks itself ready on a dead listener. The readiness await is bounded
  (`serve_readiness_bound`: 10s, 1s under cfg(test)); a deadline — the serve task was
  cancelled before its first poll (registry leftover joined via port reuse, rc-oo0c) or is
  stalled — also returns `Err`. The health pin
  (`g:ws:bind-tls`) and the `WsConsumer::stop` error remain secondary failure
  signals for bind errors that surface after readiness. ADR-0007 requires
  such task failures to remain visible to Route supervision.
- Test/operator surface (bd rc-9xsv, port-toctou elimination):
  `ServerRegistry::get_or_spawn_with_listener` accepts a pre-bound
  `tokio::net::TcpListener`, keys the registry by the listener's actual port,
  and returns the entry's stored `bound_addr` (`ServerHandle` payload).
  `WsConsumer::start_with_listener` mirrors it on the consumer side — the
  URI's host:port is informational; the listener is authoritative for
  binding (connection-registry keys use the bound address, see the
  in-code note on the `canonical_host` asymmetry).
- Staged listeners (bd rc-h0aw): `ServerRegistry::stage_listener` parks a
  pre-bound listener under its exact `(host, port)` key, one-shot.
  `get_or_spawn` consumes it only when creating a vacant entry (single
  resolver inside the init winner); an existing entry never touches the
  staged slot. The exact staged-listener map key is distinct from the
  bind-host identity recorded on the server handle: first registration
  fixes the host and TLS mode, and reuse requires a matching host under
  the normalization above. A staged listener on the same port
  under a different host string fails the spawn deterministically
  (`staged listener conflict on port …`) instead of risking `EADDRINUSE`.
  Unclaimed staged listeners are dropped at process end (test bug, not
  runtime hazard).
- For an `Authenticated` or `Authorized` compiled plan, the kernel handshake fails closed: missing
  or invalid credentials reject the upgrade (401) and install no carrier, and the strict dispatch
  check denies a non-Public route whose exchange lacks the carrier; a `Public` plan skips credential
  extraction. For a binding that compiles a plan, the dispatch entry, compiled plan, path config
  and connection registry are published/removed under one dispatch write guard — the plan is
  published before the dispatch entry and the dispatch entry is removed before the plan — so such
  a reachable binding never appears without its compiled plan (a path whose consumer has no
  security context has no compiled plan; that is distinct from a compiled `Public` plan).
  Query-token values are redacted before logging.
- Server-mode connection lifetime: each connection has a deadline from the authenticated
  principal integer `exp` claim (Unix seconds) and from `maxConnectionLifetimeMs` /
  `max_connection_lifetime_ms` (default `0` = unlimited). The earlier bound applies. A
  non-integer or negative `exp` adds no bound. Deadline arithmetic is checked or saturating and
  does not panic. An already-expired connection is not registered and closes with `1008`. At the
  deadline the close decision removes the registry key and closes the per-connection gate. No
  application write starts after the gate closes. An idle sink that accepts the close frame
  within the 1 s close deadline gets close code `1008`. An in-flight application write or a
  blocked sink is disconnected without `1008`. The deadline stays live while an inbound dispatch
  or a policy evaluation is pending.
- In-place policy change closure: supported publication uses
  `WsAppState::publish_path_policy`. It holds the dispatch write guard, returns `false` and
  writes nothing when the path has no dispatch entry or no registry, marks the path managed,
  and writes the plan. Each established connection checks the path policy on a 1 s tick. The
  admitted authentication snapshot holds the plan `provider_ref`, the retained `ProviderEntry`
  identity (compared with `Arc::ptr_eq`), and the plan's `audience_binding` as the single
  binding identity — there is no fallback to the provider entry's binding. Present audience
  bindings compare as normalized order- and duplicate-insensitive sets within the snapshot
  only; absent and present-empty bindings differ. A plan with an absent binding against a
  provider declaring one is inconsistent and fails closed: the admission snapshot is absent
  (the upgrade refuses with 401) and an established connection reloaded into it closes with
  `1008`. The plan fingerprint and `enforce_dispatch` compare the raw binding exactly, so an
  in-place audience reorder changes the fingerprint and closes with `1008`. An equal-content provider rebuild is a different
  `ProviderEntry` instance and closes protected sockets (fail-closed). A missing carrier, missing provider, or non-equivalent snapshot closes with
  `1008`. An equivalent snapshot under a different plan fingerprint runs `enforce_dispatch` and
  the `Authorized` policy evaluation within one shared 2 s episode budget. Replacements share
  that budget. A stale grant is discarded. A timeout, error, or non-`Granted` decision closes
  with `1008`. An absent policy entry, absent plan, or `Public` plan keeps an established
  connection open and does not overwrite the admitted snapshot.
- Managed marker: `finish_start` with a security context or the first `publish_path_policy`
  marks the path managed. Only a later start without a security context clears the marker and
  removes the plan. A managed path with an absent plan refuses new admission with 403. A legacy
  path that was never managed keeps the `Public` pass-through. Stop removes the path state.
- Accepted per-frame denial residual: the route policy layer denies an offending inbound frame
  Exchange, but the WebSocket loop does not close the socket. The connection stays registered
  and still receives server pushes.
- A route may declare `credential_sources` (ADR-0059). The kernel resolves them in declared order
  through the shared camel-auth extraction and authenticates the token; the resulting principal
  rides the kernel carrier and the pipeline policy layer evaluates it. The removed
  `trust_upstream_principal` flag no longer exists and exchange-property principal evidence never
  authorizes. Route load rejects sources the transport cannot carry: `ws:` and `mcp:` forbid
  `query_param`, and `grpc:` forbids `query_param` and `cookie`, while `http:` and `wasm:`
  http-listener sources accept all four. URI logging keeps only the `access_token` and `token`
  defaults as defensively redacted query names; `ws:` has no usable query-parameter source.
- `WsEndpointConfig::fmt` redacts TLS certificate and key paths. ADR-0051 does not classify paths
  as credential bytes, so this crate uses a stricter diagnostic policy.
- ADR-0052 does not apply. `camel-ws` is an inbound data-plane component, not a diagnostic
  endpoint. Its `0.0.0.0` default therefore does not inherit the diagnostic loopback rule.

## Log-level policy

Per ADR-0012, this component's `error!` sites are outside the handler contract:

- **Class (g)** (`spawn_server`, TLS-bind arm): the code first calls
  `force_unhealthy_for_route` with `g:ws:bind-tls`. The health pin is the operator signal.
- **Class (g)** (`spawn_server`, plain-bind arm): the code first calls
  `force_unhealthy_for_route` with `g:ws:bind-plain`. The health pin is the operator signal.
- **Class (e)** (`monitor_ws_server_task`): the shared server task exiting
  unexpectedly (panic or abort) increments `e:ws:server-task-exited` and cancels
  the per-server `server_exited` token. Every `WsConsumer` hosted on that server
  observes the cancellation in its `forward_task` select loop and returns `Err`,
  which camel-core's background-task watcher turns into a per-route
  `CrashNotification` → `FailRoute` → supervision backoff restart (ADR-0007,
  rc-nxml4 — port of the camel-http rc-szmob pattern). A clean exit cancels
  nothing; a serve-error exit cancels without the metric (the bind-arm health pin
  above is its operator signal). Lazy eviction in `get_or_spawn*` keys on the
  serve-future drop guard (`serve_alive`, rc-onm5b): the flag flips at
  serve-task drop on every death mode — exit, serve error, abort, runtime-drop
  cancellation — strictly before the monitor completes, so the next spawn on
  that port rebinds a fresh server instead of rejoining a corpse (a dead
  entry joined via ephemeral port reuse resolves its readiness gate instantly
  while the accept loop is dead — the rc-onm5b flake).

Kernel authentication rejections in `dispatch_handler` log at `warn!` and increment
`e:ws:authn` first; the metric is the operator signal.

A policy revocation close increments `e:ws:authz` and logs at `warn!` without principal
claims; the metric is the operator signal. A lifetime expiry close logs at `info!` with the
connection key and path only.

Client-consumer oversized-frame drops log at `warn!` and increment
`increment_errors(route_id, "e:ws:client-frame-drop")` first; the metric is the operator signal.
The client-consumer idle timeout in `run_frame_loop` logs at `warn!` with the idle window and the
redacted URL, because an idle-driven loss is the operator-actionable half-open-connection
signature. The split with the routine disconnect sites is deliberate — ordinary EOF, stream
error, and polite `Close` disconnects stay `info!`; only the idle expiry is WARN (a polite close
is routine, so a `warn!` there would flood).
Client dispatch failure (route channel closed) increments
`b-prime:ws:client-dispatch` and the task returns `Err` — no log, the error return
is the signal.

- **Class (b′)** (`WsConsumer::finish_start`): the server-side forward loop's
  pipeline send failure (route channel closed) increments
  `b-prime:ws:message-dispatch` and the loop exits — no log, the metric is the
  only signal. Distinct from the client-consumer dispatch failure above, which
  uses `b-prime:ws:client-dispatch` and returns `Err`.

Each `error!` site keeps the level for loud log visibility and carries `// log-policy: outside-contract`.
