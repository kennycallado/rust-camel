# Tasks: ws-shared-port-limits

## camel-component-ws

### Task 1.1: Reject shared-port host mismatch fail closed (bd rc-075s8)

**Files:**
- `crates/components/camel-ws/src/lib.rs` (modified)

**Steps:**
1. Add `bound_host: String` to `ServerHandle`. Add a `bound_host: String` parameter to `spawn_server` and set `bound_host` on the constructed `ServerHandle`.
2. In `ServerRegistry::get_or_spawn`, pass `host_owned.clone()` as `bound_host` to `spawn_server`.
3. In `ServerRegistry::get_or_spawn_with_listener`, keep the existing error mapping: `let local_addr = listener.local_addr().map_err(|e| CamelError::EndpointCreationFailed(format!("Failed to read listener address: {e}")))?;`. Derive `let port = local_addr.port();` and `let requested_host = local_addr.ip().to_string();` from that captured address, pass `requested_host.clone()` as `bound_host` to `spawn_server`, and keep `requested_host` as the reuse requested host.
4. Add free helper `fn hosts_equivalent(a: &str, b: &str) -> bool`: strip surrounding `[` and `]` from both values; return true when the stripped strings match case-insensitively, or when both parse as `std::net::IpAddr` and are equal. Do not alias `localhost` to `127.0.0.1` or `0.0.0.0` to loopback.
5. Add free helper `fn check_reuse_compatibility(port: u16, handle: &ServerHandle, wants_tls: bool, requested_host: &str) -> Result<(), CamelError>`: keep the existing TLS-mode error text `Server on port {port} already running with different TLS mode`; then if `!hosts_equivalent(&handle.bound_host, requested_host)` return `CamelError::EndpointCreationFailed(format!("ws server on port {port} bound to {}, requested {requested_host}", handle.bound_host))`.
6. Replace `ServerRegistry::decrement_ref_count` with `release_entry_ref(&self, port: u16, cell: &Arc<OnceCell<ServerHandle>>) -> Result<(), CamelError>`: lock `self.inner`; if `guard.get(&port)` has `Arc::ptr_eq(&entry.cell, cell)`, decrement `ref_count` and remove the entry at 0; if the entry is absent or holds a different cell, do nothing (no-op after replacement).
7. Update all four rollback sites in `get_or_spawn` and `get_or_spawn_with_listener` (init failure and compatibility rejection) to call `self.release_entry_ref(port, &cell)?`; use `check_reuse_compatibility` for the reuse rejections. Keep `Ok(...)` return shapes unchanged.
8. Run `cargo fmt --check --all` and `cargo clippy -p camel-component-ws --all-targets -- -D warnings`.

**Tests:** (executable spec — name, arrange, act, assert)
- `shared_port_wide_then_loopback_rejected`: bind `std::net::TcpListener` to `0.0.0.0:0`, stage via `reg.stage_listener(tokio_listener_from_std(listener))` on a fresh `ServerRegistry::new()`; call `get_or_spawn("0.0.0.0", port, None, test_rt(), "wide".to_string())` → Ok; then call `get_or_spawn("127.0.0.1", port, None, test_rt(), "loop".to_string())` → `Err(CamelError::EndpointCreationFailed(msg))` whose `msg` contains `ws server on port {port} bound to 0.0.0.0, requested 127.0.0.1`; assert `ref_count_for_test(port) == 1` and `assert_tcp_connectable(127.0.0.1:port).await`. Red before fix (second call returns Ok).
- `shared_port_same_host_still_shares`: bind `0.0.0.0:0` listener, convert, `get_or_spawn_with_listener(listener, None, test_rt(), "wide".to_string())` → Ok; call `get_or_spawn("0.0.0.0", port, None, test_rt(), "same".to_string())` → Ok; assert `Arc::ptr_eq(&state1.dispatch, &state2.dispatch)` and `ref_count_for_test(port) == 2`.
- `shared_port_injected_host_identity_on_reuse`: injected listener bound to `0.0.0.0:0` via `get_or_spawn_with_listener` → Ok; `get_or_spawn("127.0.0.1", port, None, test_rt(), "loop".to_string())` → Err containing `bound to 0.0.0.0, requested 127.0.0.1`; assert refcount rollback (`ref_count_for_test(port) == 1`) and existing server connectable via `assert_tcp_connectable`.
- `shared_port_injected_reuse_host_mismatch_rolls_back`: create a server via `get_or_spawn_with_listener` on a `0.0.0.0:0` listener (port p1); under `reg.inner` lock clone that entry's `cell` into a new entry under a fresh `127.0.0.1:0` listener's port p2 with `ref_count: 0`, leaving the original p1 entry intact; call `get_or_spawn_with_listener(listener2, None, test_rt(), "injected-loop".to_string())` → `Err(CamelError::EndpointCreationFailed(msg))` containing `ws server on port {p2} bound to 0.0.0.0, requested 127.0.0.1`; assert `reg.inner.lock().unwrap().get(&p2).is_none()` (entry removed by rollback), `reg.ref_count_for_test(p1) == 1` and `reg.bound_addr_for_test(p1).is_some()` (original entry untouched), and the original server still connectable. Red before fix (returns Ok and increments p2 ref).
- `shared_port_ipv6_bracket_equivalence`: bind `[::1]:0` std listener (return early if bind fails: host lacks IPv6 loopback); convert it with `tokio_listener_from_std` while keeping it bound, insert the tokio listener into `reg.staged` under key `("[::1]".to_string(), port)` (no drop/rebind race); `get_or_spawn("[::1]", port, None, test_rt(), "v6-bracket".to_string())` → Ok; then `get_or_spawn("::1", port, None, test_rt(), "v6-bare".to_string())` → Ok; assert `Arc::ptr_eq(&state1.dispatch, &state2.dispatch)` and ref count 2.
- `shared_port_alias_host_rejected_fail_closed`: injected listener bound to `127.0.0.1:0` via `get_or_spawn_with_listener` → Ok; `get_or_spawn("localhost", port, None, test_rt(), "alias".to_string())` → Err containing `bound to 127.0.0.1, requested localhost`; assert ref count stays 1.
- `release_entry_ref_does_not_touch_replacement_entry`: in the registry's inner map insert an entry with a stale `cell` (`Arc::new(OnceCell::new())`, `ref_count: 1`) at a chosen port; replace it with a fresh cell and `ref_count: 1`; call `reg.release_entry_ref(port, &stale)` → Ok; assert `ref_count_for_test(port) == 1` and the replacement cell is still the map entry's cell.
- Existing tests must stay green unchanged: `with_listener_tls_mismatch_errors`, `legacy_get_or_spawn_unchanged_after_refactor`, `with_listener_same_port_reuses_entry`, `legacy_get_or_spawn_after_injected_reuses_entry`, `server_registry_returns_same_state_for_same_port`, `ws_wrong_host_staged_port_fails`, `with_listener_port_zero_returns_real_bound_addr`, `injected_entry_survives_consumer_stop`, `reset_clears_injected_entry_allowing_rebind`, `start_with_listener_round_trips_without_port_guess`.
- Command: `cargo test -p camel-component-ws --lib` and `cargo test -p camel-component-ws` (plus `--no-run` required by mission gates).

**Acceptance:**
- All named tests pass; the new host-mismatch tests fail before the fix and pass after.
- `cargo test -p camel-component-ws` exits 0 (integration targets included).
- `cargo test -p camel-core --lib bind_key_tests` and `cargo test -p camel-core --lib bind_exposure_gate` exit 0.
- `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 1.1

### Task 1.2: Enforce upgrade message and frame limits at protocol layer (bd rc-0zbmv)

**Files:**
- `crates/components/camel-ws/src/lib.rs` (modified)

**Steps:**
1. In `dispatch_handler`, after `WebSocketUpgrade::from_request` succeeds and before `ws.on_upgrade`, compute `let message_limit = path_config.max_message_size as usize;` from the snapshotted `path_config` and reassign `let ws = ws.max_message_size(message_limit).max_frame_size(message_limit);`.
2. Add module const `WS_PROTOCOL_CLOSE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(1);`.
3. Add helper `fn is_protocol_message_too_long(err: &axum::Error) -> bool` that walks `std::error::Error::source` starting at `err` and returns true when any error's `to_string()` contains `Message too long`. Do not downcast to any `tungstenite` type (axum wraps tungstenite 0.29; this crate imports 0.30).
4. Add async helper `async fn send_close_with_backpressure(tx: &mpsc::Sender<WsMessage>, msg: WsMessage, context: &str, deadline: tokio::time::Instant) -> bool`: `match tokio::time::timeout_at(deadline, tx.send(msg)).await { Ok(Ok(())) => true, Ok(Err(e)) => { tracing::warn!(%context, %e, "websocket close send failed: receiver gone"); false }, Err(_) => { tracing::warn!(%context, "websocket close send timed out at deadline"); false } }`.
5. Add async helper `async fn shutdown_writer_within(writer: &mut JoinHandle<()>, deadline: tokio::time::Instant) -> bool`: `match tokio::time::timeout_at(deadline, &mut *writer).await { Ok(_) => true, Err(_) => { writer.abort(); let _ = writer.await; false } }`.
6. Add orchestrating helper `async fn finish_protocol_close(out_tx: mpsc::Sender<WsMessage>, writer: &mut JoinHandle<()>, deadline: tokio::time::Instant) -> bool`: call `send_close_with_backpressure(&out_tx, WsMessage::Close(Some(CloseFrame { code: CloseCode::from(1009u16), reason: "message too large".into() })), "max-message-size-close-protocol", deadline).await`, then `drop(out_tx)`, then `shutdown_writer_within(writer, deadline).await` with the same deadline; return `queued && writer_ok`.
7. In `ws_handler`, make `writer` mutable (`let mut writer = tokio::spawn(...)`), keep `let mut protocol_close_deadline: Option<tokio::time::Instant> = None;`, and take `out_tx` by value in teardown. In the `Err(e)` arm, before the warn/break: if `is_protocol_message_too_long(&e)`, set `protocol_close_deadline = Some(tokio::time::Instant::now() + WS_PROTOCOL_CLOSE_DEADLINE)`. In teardown after `drop(out_tx)` is handled: if `let Some(deadline) = protocol_close_deadline`, call `let _ = finish_protocol_close(out_tx, &mut writer, deadline).await;` (the helper owns `out_tx` and drops it); otherwise keep `drop(out_tx); let _ = writer.await;`. Keep the application-level 1009 checks in the Text and Binary arms unchanged.
8. Run `cargo fmt --check --all` and `cargo clippy -p camel-component-ws --all-targets -- -D warnings`.

**Tests:** (executable spec — name, arrange, act, assert)
- Existing `max_message_size_rejects_with_close_1009`, `max_message_size_rejects_binary_with_close_1009`, `max_connections_rejects_with_close_1013`, and echo round-trip tests stay green unchanged (capability errors now map to the same 1009 close).
- `fragmented_message_over_limit_rejected_before_assembly`: consumer with `maxMessageSize=10` via `start_with_listener`; connect client; send `ClientMessage::Frame(Frame::message(vec![b'a'; 6], OpCode::Data(Data::Text), false))` then `ClientMessage::Frame(Frame::message(vec![b'b'; 6], OpCode::Data(Data::Continue), false))` with FIN=false on both; assert client receives Close with code 1009 within 2 s and `route_rx.try_recv()` is empty. Red baseline before fix: no Close arrives within the 2 s timeout (frame pair stays buffered); after fix: Close(1009) arrives and no exchange is delivered.
- `message_at_limit_is_delivered`: consumer with `maxMessageSize=10`; connect client; send a 10-byte text message; assert `tokio::time::timeout(Duration::from_secs(2), route_rx.recv())` yields an exchange whose body text equals that message; send a second 10-byte message and assert it is delivered too within the same timeout (connection stays open).
- `frame_limit_rejects_oversized_ping_with_close_1009`: consumer with `maxMessageSize=10`; connect client; send `ClientMessage::Ping(vec![0u8; 20].into())`; assert client receives Close with code 1009 within 2 s.
- `frame_ceiling_above_16mib_follows_config`: consumer with `maxMessageSize=20971520` (20 MiB); connect client; send a single binary message of `17 * 1024 * 1024` bytes; assert `tokio::time::timeout(Duration::from_secs(10), route_rx.recv())` yields an exchange whose body bytes length is `17 * 1024 * 1024`. Red before fix (server 16 MiB default frame cap rejects it).
- Controller gate suites (executable cross-reference evidence): `cargo test -p camel-core --lib bind_key_tests` and `cargo test -p camel-core --lib bind_exposure_gate` both exit 0 (proves the per-route URI host/loopback classification and exposure gate behavior is unchanged).
- `bounded_close_send_waits_for_full_queue_and_delivers_1009`: `mpsc::channel::<WsMessage>(1)`; fill with one Text; spawn task that sleeps 20 ms then receives twice and sends both to a oneshot; wrap the whole test body in `tokio::time::timeout(Duration::from_secs(2), async { … }).await.expect("test must not hang")` and wrap the oneshot receive in `tokio::time::timeout(Duration::from_secs(1), oneshot_rx).await.expect("close delivery must not hang")`; call `send_close_with_backpressure(&tx, Close(Some(CloseFrame{code: 1009, reason: "message too large"})), "test", tokio::time::Instant::now() + Duration::from_secs(1)).await`; assert returns true; assert the second received frame is `Close(Some(frame))` with `code == 1009`.
- `stalled_writer_aborted_at_close_deadline`: spawn `tokio::spawn(async { std::future::pending::<()>().await })`; wrap the helper call in `tokio::time::timeout(Duration::from_secs(1), shutdown_writer_within(&mut handle, tokio::time::Instant::now() + Duration::from_millis(50))).await.expect("writer shutdown must not hang")`; assert returns false and `handle.is_finished()` is true (aborted and joined).
- `shared_deadline_bounds_queue_wait_and_stalled_writer` (`#[tokio::test(start_paused = true)]`): wrap the whole body in `tokio::time::timeout(Duration::from_millis(1100), async { … }).await.expect("shared deadline must fire within 1100ms")` and wrap the oneshot receive in `tokio::time::timeout(Duration::from_millis(100), oneshot_rx).await.expect("close must be delivered before the deadline")`; channel(1) full with one Text; spawn a drain task that sleeps 400 ms, then receives BOTH items (filler then close) and sends them through the oneshot while staying alive for the second receive; spawn a stalled writer task (`std::future::pending`); record `let start = tokio::time::Instant::now(); let deadline = start + Duration::from_secs(1);`; call `finish_protocol_close(tx, &mut writer, deadline).await` (the same orchestrator `ws_handler` uses) → false; assert the oneshot's second item is Close(1009); assert elapsed is at least ~900 ms and at most ~1100 ms (tolerance for Tokio millisecond timer rounding; a fresh 1 s deadline for the writer would make it ~1400 ms) and the stalled writer task is finished.
- Command: `cargo test -p camel-component-ws --lib` and `cargo test -p camel-component-ws`.

**Acceptance:**
- All named tests pass; the fragmented, control-frame, and 17 MiB ceiling tests fail before the fix and pass after.
- `cargo test -p camel-component-ws` exits 0 (integration targets included).
- `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 1.2

### Task 1.3: Update ws docs, README, and CONTEXT wording

**Files:**
- `crates/components/camel-ws/CONTEXT.md` (modified)
- `crates/components/camel-ws/README.md` (modified)
- `docs/src/components/ws-soap.md` (modified)

**Steps:**
1. In `CONTEXT.md`, update the `ServerRegistry` invariant: the first registration fixes host and TLS mode; a later registration with the other host fails with `ws server on port {p} bound to {a}, requested {b}` and with the other TLS mode fails with the existing TLS error; reuse requires matching host (IP-literal bracket normalization; host aliases fail closed). Keep the staged-listener exact-key note consistent.
2. In `README.md`, preserve the existing client-consumer drop-and-keep-open wording (lines describing frames dropped with a warn log and error metric) unchanged. Add separate server-mode wording: the limit applies at the protocol layer as both message and frame limit on upgrade (rejects fragmented oversize before assembly; close 1009), and note the frame cap also covers control frames (a limit below 125 bytes rejects larger control frames) and that a limit above 16 MiB raises the frame ceiling.
3. In `docs/src/components/ws-soap.md`, update the `maxMessageSize` option row and the `ServerRegistry` paragraph to state the host-mismatch rejection and the protocol-level upgrade limit/close 1009 behavior.
4. Ensure wording matches `openspec/changes/ws-shared-port-limits/specs/` exactly; no other doc files.
5. Before editing, record a baseline of: `git status --porcelain --untracked-files=all > /tmp/ws-shared-port-docs-baseline.txt`; `git diff --name-only > /tmp/ws-shared-port-docs-baseline-worktree.txt`; `git diff --cached --name-only > /tmp/ws-shared-port-docs-baseline-index.txt`; SHA-256 of `git diff -- <path>` and `git diff --cached -- <path>` for every tracked path dirty in index or worktree; and a recursive SHA-256 manifest of every pre-existing untracked path EXCEPT the fleet-plugin runtime files `.fleet/events.log`, `.fleet/buzzer`, and `.fleet/buzzer.tmp` (`find <path> -type f -exec sha256sum {} +`). After editing, keep the same snapshots and require: the status snapshots (kept raw/unfiltered as evidence) differ only by adding the three doc paths in **Files** after excluding the same three exact fleet-plugin paths `.fleet/events.log`, `.fleet/buzzer`, `.fleet/buzzer.tmp` from both sides of the comparison; worktree AND index diff hashes for every pre-existing dirty tracked path match the baseline; every pre-existing untracked path manifest matches the baseline (excluding only those same three fleet-plugin paths, which the fleet plugin writes on permission/session events).

**Tests:** (executable spec — name, arrange, act, assert)
- Run each grep separately and require exit 0:
  - `rg -n "bound to .*requested" crates/components/camel-ws/CONTEXT.md`
  - `rg -n "bound to .*requested" docs/src/components/ws-soap.md`
  - `rg -n "1009" crates/components/camel-ws/README.md`
  - `rg -n "1009" docs/src/components/ws-soap.md`

**Acceptance:**
- Each of the four `rg` commands above exits 0.
- `README.md` still contains the existing client-consumer drop wording (e.g. `rg -n "dropped" crates/components/camel-ws/README.md` exits 0).
- `comm -13` (or an equivalent Python set difference) between the baseline and after status snapshots, with the same three exact fleet-plugin paths `.fleet/events.log`, `.fleet/buzzer`, `.fleet/buzzer.tmp` excluded from BOTH sides, yields exactly `crates/components/camel-ws/CONTEXT.md`, `crates/components/camel-ws/README.md`, and `docs/src/components/ws-soap.md` (raw unfiltered snapshots kept as evidence, so extra new edits cannot hide); every tracked path already dirty in index or worktree has unchanged `git diff` and `git diff --cached` content hashes vs baseline; every pre-existing untracked path has an unchanged recursive SHA-256 manifest, excluding only those same three fleet-plugin paths.

- [x] 1.3
