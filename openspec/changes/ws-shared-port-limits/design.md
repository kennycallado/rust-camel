# Design: ws-shared-port-limits

## Approach

### Probe facts (recorded before implementation)

- **Host reaches `get_or_spawn`.** `WsConsumer::start`
  (`lib.rs:1966-1975`) passes `&self.cfg.inner.host` to `get_or_spawn`.
  Each endpoint builds its own `WsEndpointConfig` from its URI
  (`WsComponent::create_endpoint` → `build_endpoint_config`), so both
  routes pass their own URI host.
- **Controller gate reads each route's own URI.**
  `bind_key_from_uri` (`camel-core/src/lifecycle/adapters/route_controller_trait.rs:53`)
  parses `managed.from_uri` per route and classifies `loopback` from that
  URI only; `enforce_bind_exposure_gate` (`camel-auth/src/bind_gate.rs:49`)
  receives that per-route `loopback` flag. The gate is sound per route;
  the bug is the shared server accepting a different host. Task 1
  re-runs the existing `camel-core` `bind_key_tests` and
  `bind_exposure_gate` suites as executable acceptance evidence.
- **Current shared-port behavior (red probe).** A temporary lib test
  bound `0.0.0.0:0` via `get_or_spawn_with_listener`, then called
  `get_or_spawn("127.0.0.1", port, …)`. Result:
  `PROBE addr1=0.0.0.0:40437 second_result=Ok("OK-ATTACHED")` — the
  second route attached with no error. Probe reverted after capture.
- **axum/tungstenite defaults.** `axum` 0.8.9 depends on
  `tokio-tungstenite` 0.29 / `tungstenite` 0.29;
  `WebSocketConfig::default()` in tungstenite 0.29 sets
  `max_message_size = Some(64 << 20)` and `max_frame_size = Some(16 << 20)`.
  `WebSocketUpgrade::max_message_size(usize)` and `max_frame_size(usize)`
  set these fields before the upgrade task runs. Checks happen in
  tungstenite frame handling: `check_max_size` on a single data frame and
  `IncompleteMessage::extend(..., max_message_size)` on each continuation
  frame, before assembly completes.
- **HTTP parity reference.** `camel-http` keys its `ServerRegistry` by
  `(host, port)` (`camel-http/src/lib.rs:954`). WebSocket keeps the
  port-keyed map; Linux cannot bind both `0.0.0.0:p` and `127.0.0.1:p`,
  so reuse must fail closed instead.

### Task 1 — shared-port host mismatch (bd `rc-075s8`)

- Add `bound_host: String` to `ServerHandle`, set by `spawn_server` from
  the authoritative host: for `get_or_spawn` the requested host string
  (the staged/bind key), for `get_or_spawn_with_listener` the listener's
  `local_addr().ip().to_string()`. Bind-host identity is separate from
  the staged-listener map key; staging keeps its exact raw `(host, port)`
  key. Normal and injected identities are compared only on reuse.
- Add a host equivalence helper: strip surrounding `[` `]` from both
  values, compare case-insensitively, or compare as parsed `IpAddr` when
  both parse. `localhost` is not aliased to `127.0.0.1` (fail closed);
  `[::1]` equals `::1`.
- Add a shared reuse-compatibility check used by both `get_or_spawn` and
  `get_or_spawn_with_listener`: keep the existing TLS-mode check and its
  error text; then return
  `EndpointCreationFailed("ws server on port {p} bound to {a}, requested {b}")`
  on host mismatch. Same-host reuse is unchanged.
- Replace the port-only rollback with identity-checked rollback: capture
  the entry's `Arc<OnceCell<ServerHandle>>` (the cell the caller
  incremented) and, on spawn error or mismatch rejection, call
  `release_entry_ref(port, &cell)`, which decrements `ref_count` and
  removes the entry only when the map entry still holds that same cell
  (`Arc::ptr_eq`). A dead-server eviction that replaced the entry is
  never decremented by the rejected caller. Apply to all four rollback
  sites (spawn error and mismatch in both entry points).

### Task 2 — protocol-layer message/frame limits (bd `rc-0zbmv`)

- In `dispatch_handler`, after `WebSocketUpgrade::from_request` and
  before `on_upgrade`, compute `limit = path_config.max_message_size as
  usize` from the snapshotted path config and call
  `ws.max_message_size(limit).max_frame_size(limit)`.
- Keep the existing application-level 1009 checks in `ws_handler`.
- Protocol-level rejection surfaces as a stream `Err` whose axum error
  wraps tungstenite 0.29 `Capacity(MessageTooLong)` (display "Space limit
  exceeded: Message too long: …"). Detection walks the axum error source
  chain and matches the stable tungstenite 0.29 display substring
  `Message too long`; it does NOT downcast, because axum wraps tungstenite
  0.29 while this crate imports the direct `tungstenite` 0.30 / 0.30
  client types, so a downcast would miss.
- In the `Err(e)` arm, when that condition matches, send a 1009 close
  frame through a bounded async helper
  `send_close_with_backpressure(tx, msg, context, deadline)
  -> bool` that wraps `tokio::time::timeout_at(deadline, tx.send(msg))`.
  Unlike `try_send_with_backpressure` (which calls `try_send` and drops
  immediately on a full queue), this helper waits until the shared
  deadline for queue capacity, so a full 32-slot outbound queue does not
  drop the 1009 close when the writer becomes writable in time.
- Use ONE deadline (1 s from protocol rejection, `tokio::time::Instant`)
  for both enqueueing the 1009 close and writer completion. Record the
  rejection so the teardown path knows it is the bounded protocol-close
  path: drop `out_tx`, then await the writer task with
  `timeout_at(deadline, &mut writer)`. On expiry call `writer.abort()`
  and `writer.await` to join the aborted task, so teardown cannot wait
  indefinitely on a stalled `sink.send` (`lib.rs` writer loop and final
  `writer.await`). Extract this as helper
  `shutdown_writer_within(writer: &mut JoinHandle<()>,
  deadline) -> bool` so the stalled-writer regression can exercise it.
- Add one orchestrating helper used by `ws_handler` for protocol
  rejection: `async fn finish_protocol_close(out_tx: mpsc::Sender<WsMessage>,
  writer: &mut JoinHandle<()>, deadline: tokio::time::Instant) -> bool`.
  It sends the 1009 close with `send_close_with_backpressure` on the given
  deadline, drops `out_tx`, then calls `shutdown_writer_within(writer,
  deadline)` with the SAME deadline. The `ws_handler` `Err(e)` arm only
  records the deadline (and logs/breaks); it sends no close frame itself.
  `finish_protocol_close` sends the Close during teardown on the recorded
  deadline. The paused-time regression calls `finish_protocol_close`
  directly, so a reset of the deadline between enqueueing and writer
  shutdown inside that helper fails the test.
- Frame-cap side effects (documented and tested): `max_frame_size` applies
  to every frame, including Ping, Pong, and Close control frames. A
  configured `maxMessageSize` below 125 bytes therefore rejects control
  frames larger than the limit (RFC 6455 allows control payloads up to 125
  bytes); a configured value above 16 MiB raises the frame ceiling above
  the tungstenite default. Tests cover the small-limit control-frame
  rejection, the raised-ceiling acceptance of a 17 MiB frame with a
  configured limit above 16 MiB, a full-queue regression where the
  receiver (writer) drains within the deadline and receives the 1009 close
  frame, and a stalled-writer regression where the writer task is aborted
  and joined at the deadline.

## Affected crates

- `camel-component-ws`: `src/lib.rs` (registry host check, upgrade
  limits, 1009-on-capacity close, tests), `CONTEXT.md`, `README.md`.
- `docs/src/components/ws-soap.md`: minimal wording for host mismatch and
  upgrade limits.
- Change directory only: `openspec/changes/ws-shared-port-limits/**`.

## Architecture boundaries

Components layer only. No API, DSL, runtime, or control-plane change.
The route controller's per-bind exposure gate (ADR-0061) keeps reading
each route's own URI; this change makes the component refuse the attach
that broke that invariant. No canonical spec edits.

## Alternatives considered

- **Re-key registry by `(host, port)`.** Rejected by the ruling: Linux
  cannot bind both `0.0.0.0:p` and `127.0.0.1:p`; it would create two
  entries that fail to bind. Fail-closed reuse keeps one server per port.
- **Check message size only in application code.** Rejected: the check
  runs after full assembly, so fragmented messages still exhaust memory.
- **Rely on tungstenite's default close behavior.** Rejected: a capacity
  error drops the connection without a 1009 close frame, breaking the
  existing close-code tests and contract.
