# Tasks: camel-ws-paused-step-io

All tasks edit one file: `crates/components/camel-ws/src/client_consumer_tests.rs`
(test-file-only change; bd rc-4uxhl; design.md is the authority for the
per-row gates and the `deliver` contract). Environment: run cargo with
`CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target` and
`TMPDIR=/home/shared/tmp` (worktree target dir, never main). `$IN_NIX_SHELL`
is set in this session — run cargo directly, no `nix develop` wrap.

Ordering note (plan-review finding): Task 1.1 includes row 5's gated call
sites so `deliver` is never dead code at a task boundary; Task 1.4 removes
the now-unused `outbox` facility after the last ungated send converts in
1.2/1.3 — both keep `cargo clippy -p camel-component-ws --all-targets --
-D warnings` green at every task boundary.

## camel-component-ws

### Task 1.1: Gated-delivery facility (RecordingServer::deliver + acked SilentServer close) + gate row 5

**Files:**
- `crates/components/camel-ws/src/client_consumer_tests.rs` (modified)

**Steps:**
1. In `struct RecordingServer` (~:1370) add field
   `delivery_tx: mpsc::UnboundedSender<(Message, tokio::sync::oneshot::Sender<()>)>,`
   with a doc comment: gated deliveries — the ack resolves after the server
   task fully wrote the frame.
2. Add `impl RecordingServer { async fn deliver(&self, frame: Message) }`:
   create `tokio::sync::oneshot::channel()`, `self.delivery_tx.send((frame, ack_tx)).expect("recording server task must stay alive")`,
   then `ack_rx.await.expect("delivery ack: recording server task must stay alive")`.
   Doc comment states the CONTRACT (design.md §deliver contract): never
   awaited while the tokio clock is paused; callers bracket with
   `tokio::time::resume()` and a bounded real-time `tokio::time::timeout`.
3. In `spawn_recording_server_with` (~:1391): create the counterpart channel
   `let (delivery_tx, mut delivery_rx) = mpsc::unbounded_channel::<(Message, tokio::sync::oneshot::Sender<()>)>();`,
   add a select arm `gated = delivery_rx.recv() => match gated { Some((frame, ack)) => { if let Some(ws) = current.as_mut() { match ws.send(frame).await { Ok(()) => { let _ = ack.send(()); } Err(_) => { current = None; } } } } None => return, },`
   — on write error, drop the ack so the awaiting `deliver` fails loudly.
   When `current` is `None` the ack is dropped on scope exit (same loud
   failure). Add `delivery_tx` to the returned struct literal. Keep the
   existing `outbox` arm untouched for now (removal is Task 1.4).
4. In `struct SilentServer` (~:1270) add field
   `close_acks: mpsc::UnboundedSender<tokio::sync::oneshot::Sender<()>>,`
   and in `spawn_silent_server_with` (~:1305) create
   `let (close_acks_tx, mut close_acks_rx) = mpsc::unbounded_channel::<tokio::sync::oneshot::Sender<()>>();`
   and add `close_acks: close_acks_tx` to the struct literal.
5. Change `SilentServer::send_close_on_command` (~:1289) to return
   `tokio::sync::oneshot::Receiver<()>`: create the oneshot pair, send `()`
   on `self.close`, send `ack_tx` on `self.close_acks` (both `.expect("silent server task must stay alive")`),
   return `ack_rx`. Update the doc comment: the server arm resolves the ack
   after the client reacts to the Close (echo or EOF) under a bounded
   real-time wait; write-ack fallback per design.md row 4; caller brackets
   the await with `resume()`.
6. Upgrade the `close_rx` arm of the silent-server select (~:1339): on
   `Some(())` FIRST `let ack = close_acks_rx.recv().await;` (1:1 pairing),
   THEN `if let Some(mut ws) = current.take()`: `let _ = ws.send(Message::Close(None)).await;`,
   bounded reaction wait `let _ = tokio::time::timeout(std::time::Duration::from_millis(200), async { loop { match ws.next().await { Some(Ok(Message::Close(_))) | None => break, Some(Ok(_)) => {} Some(Err(_)) => break, } } }).await;`
   (result intentionally ignored via `let _ =` — no `unused_must_use`), then `if let Some(ack) = ack { let _ = ack.send(()); }`.
   AMENDMENT (task 1.1 implementation finding, disclosed in .bless.json): the
   bound is 200ms, NOT 500ms — it must sit strictly below the test client's
   500ms `connect_timeout` with handshake slack, or the server's reaction
   wait blocks `accept()` past the client's reconnect deadline and burns the
   single handshake permit (verified: 500ms deterministically fails
   `idle_expiry_logs_warn_with_interval_and_redacted_url`; 200ms passes
   201/201).
   When `current` is `None`: the ack sender pulled above is dropped on scope
   exit so the waiter fails loudly instead of hanging, and no pairing
   desync is possible. Keep the `None => return` arm of `close_rx.recv()`.
7. Gate row 5 (`pending_delivery_skips_heartbeat_tick`, ~:2041): between the
   first-tick `step(Duration::from_millis(500)).await;` and the
   `server.outbox.send(Message::text("t1")).unwrap();` line (~:2065–2068),
   replace BOTH `outbox.send` lines with the bracket (clock re-pauses —
   design.md row 5):
   ```rust
   tokio::time::resume();
   tokio::time::timeout(
       Duration::from_secs(5),
       async {
           server.deliver(Message::text("t1")).await;
           server.deliver(Message::text("t2")).await;
       },
   )
   .await
   .expect("gated delivery of t1 and t2 must complete on the real clock");
   tokio::time::pause();
   ```
   Update the `// No yield between the two: the server writes them back to
   back.` comment (~:2066) to `// Both writes are gated: the server task
   writes them back to back and each ack proves its write.` Keep the
   `// t1 fills the cap-1 channel and t2 becomes the parked pending delivery.`
   and `// 0.9s total: still before the first interval mark.` comments and
   the following `step(Duration::from_millis(400)).await;` unchanged
   (virtual timeline 0.9s total preserved). Server is already
   `spawn_recording_server_nodelay` here. Do not touch any assertion.

**Tests:**
- `pending_delivery_skips_heartbeat_tick`: setup — nodelay recording server,
  paused clock after start; action — gated deliver t1/t2 under resume,
  re-pause, step 400ms, then two 1s steps; assert — `rx.len()==1`,
  `gauge.total()==2`, `ping_count` static across both steps, drain yields
  t1 then t2 (all pre-existing assertions, unchanged).
- command: `CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target cargo test -p camel-component-ws --lib client_consumer::tests::pending_delivery_skips_heartbeat_tick -- --exact`
  reports **1 passed; 0 failed** (a `0 passed` result is a FAILURE — it
  means the filter matched nothing), and the full
  `cargo test -p camel-component-ws --lib` passes with 201 passed / 0 failed.

**Acceptance:**
- The touched test passes; full lib suite exits 0 with 201 passed / 0 failed.
- `CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0 (no dead code: `deliver` is called by row 5).
- `cargo fmt -p camel-component-ws` then `cargo fmt --check --all` both exit 0.
- No production (non-test) code changed: `git diff --stat` touches only `crates/components/camel-ws/src/client_consumer_tests.rs` and `openspec/`.

- [x] 1.1

### Task 1.2: Gate row 6 (heartbeat neighbour `after-ping`)

**Files:**
- `crates/components/camel-ws/src/client_consumer_tests.rs` (modified)

**Steps:**
1. Row 6 (`heartbeat_sends_ping_at_interval_and_keeps_reading`, ~:1993):
   swap the server spawn (~:1994) from `spawn_recording_server(` to
   `spawn_recording_server_nodelay(`.
2. Row 6 (~:2025–2027): replace
   `server.outbox.send(Message::text("after-ping")).unwrap();` with the
   795-shaped bracket (clock STAYS resumed after — design.md row 6):
   ```rust
   tokio::time::resume();
   tokio::time::timeout(
       Duration::from_secs(5),
       server.deliver(Message::text("after-ping")),
   )
   .await
   .expect("gated delivery of after-ping must complete on the real clock");
   ```
   Keep the "The loop keeps reading while it sends Pings." comment, the
   existing `timeout(Duration::from_secs(5), rx.recv())` and every
   following line unchanged. Do not touch any assertion.
3. Run the touched test filtered:
   `CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target cargo test -p camel-component-ws --lib client_consumer::tests::heartbeat_sends_ping_at_interval_and_keeps_reading -- --exact` — reports **1 passed; 0 failed** (`0 passed` = filter matched nothing = FAILURE).

**Tests:**
- `heartbeat_sends_ping_at_interval_and_keeps_reading`: setup — nodelay
  recording server, paused clock; action — assert ping counts at 0.9s/1.1s
  (unchanged), gated deliver `after-ping` under resume (stays resumed);
  assert — rx receives `after-ping` within the real-clock 5s timeout.
- command: `CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target cargo test -p camel-component-ws --lib` — expected: 201 passed / 0 failed, zero renames.

**Acceptance:**
- The touched test passes; full lib suite exits 0 with 201 passed.
- `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0; `cargo fmt -p camel-component-ws` then `cargo fmt --check --all` both exit 0.
- No `outbox.send` remains in this test.

- [x] 1.2

### Task 1.3: Gate rows 2 and 3 (control_frames + idle_window_pauses)

**Files:**
- `crates/components/camel-ws/src/client_consumer_tests.rs` (modified)

**Steps:**
1. Row 2 (`control_frames_reset_idle_no_reconnect_no_exchanges`, ~:1690):
   swap the server spawn (~:1702) to `spawn_recording_server_nodelay(`.
2. Row 2 (~:1735): replace
   `server.outbox.send(frame).expect("recording server alive");` with
   (clock re-pauses each iteration — design.md row 2):
   ```rust
   tokio::time::resume();
   tokio::time::timeout(Duration::from_secs(5), server.deliver(frame))
       .await
       .expect("gated control-frame delivery must complete on the real clock");
   tokio::time::pause();
   ```
   Everything else in the loop body and all asserts unchanged.
3. Row 3 (`idle_window_pauses_during_pending_delivery`, ~:1745): swap the
   server spawn (~:1746) to `spawn_recording_server_nodelay(`.
4. Row 3 f1/f2 (~:1759–1763): replace both `outbox.send` lines with
   (clock re-pauses — design.md row 3):
   ```rust
   tokio::time::resume();
   tokio::time::timeout(
       Duration::from_secs(5),
       async {
           server.deliver(Message::text("f1")).await;
           server.deliver(Message::text("f2")).await;
       },
   )
   .await
   .expect("gated delivery of f1 and f2 must complete on the real clock");
   tokio::time::pause();
   ```
   Keep the `// f1 fills the cap-1 channel; f2 is read and parked as the pending` comment and the following
   `step(Duration::from_millis(500)).await;` unchanged.
5. Row 3 f3 (~:1808): replace
   `server.outbox.send(Message::text("f3")).unwrap();` with (clock STAYS
   resumed — design.md row 3):
   ```rust
   tokio::time::resume();
   tokio::time::timeout(
       Duration::from_secs(5),
       server.deliver(Message::text("f3")),
   )
   .await
   .expect("gated delivery of f3 must complete on the real clock");
   ```
   The existing `timeout(Duration::from_secs(5), rx.recv())` and tail stay
   unchanged.
6. Run the touched tests filtered:
   `CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target cargo test -p camel-component-ws --lib client_consumer::tests::control_frames_reset_idle_no_reconnect_no_exchanges client_consumer::tests::idle_window_pauses_during_pending_delivery -- --exact` — reports **2 passed; 0 failed** (`0 passed` or `1 passed` = FAILURE).

**Tests:**
- `control_frames_reset_idle_no_reconnect_no_exchanges`: setup — nodelay
  recording server, paused clock, heartbeat 0 / idle 3s; action — for each
  kind (`["ping", "pong"]`): 10 iterations of step(2s) + unchanged asserts
  + a gated deliver of that kind under the resume bracket (10 gated
  delivers per kind); assert — every iteration:
  state stays Connected, no watch change, no exchanges (all pre-existing
  asserts, unchanged).
- `idle_window_pauses_during_pending_delivery`: setup — nodelay recording
  server, cap-1 channel; action — gated deliver f1/f2, step(500), 4×
  step(1s) with Connected+len asserts (unchanged), drain f1/f2, step(100)
  Connected assert, gated deliver f3 (stays resumed); assert — f1/f2/f3
  bodies in order (all pre-existing asserts, unchanged).
- command: `CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target cargo test -p camel-component-ws --lib` — expected: 201 passed / 0 failed.

**Acceptance:**
- The two touched tests pass; full lib suite exits 0 with 201 passed.
- `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0; `cargo fmt -p camel-component-ws` then `cargo fmt --check --all` both exit 0.
- No `outbox.send` remains in these two tests.

- [x] 1.3

### Task 1.4: Gate rows 1 and 4 + remove the dead `outbox` facility

**Files:**
- `crates/components/camel-ws/src/client_consumer_tests.rs` (modified)

**Steps:**
1. Row 1 (`idle_fires_at_mark_despite_own_pings`, ~:1612): change
   `let (ctx, _rx) = make_ctx_with_rx(token.clone(), "r1", 16);` (~:1631)
   to `let (ctx, mut rx) = make_ctx_with_rx(token.clone(), "r1", 16);`.
2. Row 1: between `consumer.start(ctx).await.expect("start must succeed");`
   and `tokio::time::pause();` (~:1632–1633) insert (real-clock drain BEFORE
   pause — design.md row 1; real clock is active pre-pause, no resume
   needed; binding is unused, hence the underscore):
   ```rust
   // Gated consumption (design.md row 1): drain the inbound "hello" on
   // the real clock BEFORE pausing, so its idle-anchor reset lands at
   // virtual ~0 and the 3.0–3.2s expiry window is exact.
   let _hello = tokio::time::timeout(Duration::from_secs(5), rx.recv())
       .await
       .expect("the server hello frame must be consumed before pause")
       .expect("route channel open");
   ```
   The existing `let t0 = tokio::time::Instant::now();` and every assert
   unchanged.
3. Row 4 (`idle_expiry_logs_warn_with_interval_and_redacted_url`, ~:1823):
   the clock has been RESUMED since the phase-1 reconnect wait (~:1854) —
   DELETE the existing `tokio::time::pause();` line (~:1865, right below the
   `// Ordinary-disconnect contrast: a POLITE server-initiated Close.` comment) so no redundant
   pause-then-resume pair remains, and replace `server.send_close_on_command();`
   (~:1866) with the bracket tail (design.md row 4; NOTE the double
   `.expect` — the outer unwraps the timeout, the inner consumes the
   `Result<(), RecvError>` so `unused_must_use` cannot break clippy):
   ```rust
   let close_acked = server.send_close_on_command();
   tokio::time::timeout(Duration::from_secs(5), close_acked)
       .await
       .expect("the polite Close must be written on the real clock")
       .expect("close ack: the silent server must react on a live connection");
   tokio::time::pause();
   ```
   Keep the `// Ordinary-disconnect contrast: a POLITE server-initiated Close.` comment above and every
   following step loop, capture and assertion unchanged.
4. Remove the dead `outbox` facility (plan-review CRITICAL finding: after
   Tasks 1.1–1.3 zero ungated sends remain, so the field is never read and
   `dead_code` breaks clippy `-D warnings`). Delete ALL of:
   the `outbox: mpsc::UnboundedSender<Message>,` field + its doc lines in
   `struct RecordingServer` (~:1369, :1376), the
   `let (outbox_tx, mut outbox_rx) = mpsc::unbounded_channel::<Message>();`
   creation (~:1396), the `outgoing = outbox_rx.recv() =>` select arm
   (~:1442–1452), and the `outbox: outbox_tx,` struct-literal entry
   (~:1460), AND the temporary `#[allow(dead_code)]` attribute on the
   field (added at the Task 1.3 stage boundary; Task 1.3 amendment note).
   This is test-file plumbing only; the `delivery_tx` facility
   replaces it. Update the `RecordingServer` struct doc comment
   (~:1367–1369) to describe records + gated delivery only.
5. Run the touched tests filtered (this cargo accepts only ONE positional
   filter, so run them separately):
   `CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target cargo test -p camel-component-ws --lib client_consumer::tests::idle_fires_at_mark_despite_own_pings -- --exact` → **1 passed; 0 failed**, and
   `CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target cargo test -p camel-component-ws --lib client_consumer::tests::idle_expiry_logs_warn_with_interval_and_redacted_url -- --exact` → **1 passed; 0 failed**
   (`0 passed` = filter matched nothing = FAILURE);
   `grep -n "outbox" crates/components/camel-ws/src/client_consumer_tests.rs` — zero hits.

**Tests:**
- `idle_fires_at_mark_despite_own_pings`: setup — silent-after-frame server,
  paused clock AFTER the hello drain; action — 29×step(100ms) then the
  4-step expiry window loop; assert — Connected at 2.9s, Reconnecting at
  elapsed 3.0s–3.2s (all pre-existing asserts, unchanged), reconnect count
  2.
- `idle_expiry_logs_warn_with_interval_and_redacted_url`: setup — capture
  guard + silent server; action — phase 1 idle expiry (unchanged 795
  shape), phase 2 acked polite Close under the resume bracket; assert —
  exactly one idle WARN with `idle=3s` + redacted URL, exactly one
  ordinary-disconnect INFO with url field, no WARN for ordinary
  disconnects (all pre-existing asserts, unchanged).
- command: `CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target cargo test -p camel-component-ws --lib` — expected: 201 passed / 0 failed.

**Acceptance:**
- The two touched tests pass; full lib suite exits 0 with 201 passed.
- `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0; `cargo fmt -p camel-component-ws` then `cargo fmt --check --all` both exit 0.
- `grep -c "outbox"` over the test file returns 0 (facility fully removed).
- No production code changed; no `#[ignore]` added; no test renamed
  (`git diff` shows no changed `async fn` names).

- [x] 1.4

### Task 1.5: Verification — crate suites, stress loop, race sign-off, workspace gates

**Files:**
- none (verification only; results recorded in the mission park report)

**Steps:**
1. Full lib suite: `CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target TMPDIR=/home/shared/tmp cargo test -p camel-component-ws --lib` — record passed/failed counts (baseline: 201 passed / 0 failed from main).
2. Lane row: `CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target TMPDIR=/home/shared/tmp cargo test -p camel-component-ws` — must exit 0.
3. Stress loop, 20 iterations each, of the six touched tests, e.g.:
   `for i in $(seq 1 20); do CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target cargo test -p camel-component-ws --lib client_consumer::tests::idle_fires_at_mark_despite_own_pings -- --exact || exit 1; done`
   (each run must report **1 passed**, never `0 passed`), and likewise with
   the full `client_consumer::tests::<name>` path for
   `control_frames_reset_idle_no_reconnect_no_exchanges`,
   `idle_window_pauses_during_pending_delivery`,
   `idle_expiry_logs_warn_with_interval_and_redacted_url`,
   `heartbeat_sends_ping_at_interval_and_keeps_reading`,
   `pending_delivery_skips_heartbeat_tick`. Record per-test `20/20` results
   (Linux evidence only per design.md — the macOS CI Weekly run is the
   cross-platform confirmation).
4. Race sign-off: `grep -n "outbox.send" crates/components/camel-ws/src/client_consumer_tests.rs`
   — expected: ZERO hits (all seven former sites converted; the facility
   was removed in Task 1.4). Confirm every audited C3 site now uses a
   gated handshake; record the before/after site map in the park report.
5. `cargo fmt -p camel-component-ws && cargo fmt --check --all` and
   `CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target cargo clippy -p camel-component-ws --all-targets -- -D warnings` — both exit 0.
6. Workspace gates (mission gate list; same commands re-run at STAGE 4):
   - `CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target cargo build --workspace` — exit 0.
   - `CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target TMPDIR=/home/shared/tmp cargo test --workspace --lib` — exit 0 (record counts).
   - `CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target cargo test -p camel-core --test hexagonal_architecture_boundaries_test` — exit 0.
   - `bash scripts/gates-local.sh` — exit 0, run as a transient
     `systemd-run --user --unit=gates-camel-ws-paused-step-io --collect bash -lc 'cd /home/shared/rust-camel-worktrees/camel-ws-paused-step-io && CARGO_TARGET_DIR=/home/shared/tmp/camel-ws-paused-step-io/target TMPDIR=/home/shared/tmp bash scripts/gates-local.sh'`
     and POLLED IN-TURN until exit (NEVER detached/nohup; abort/park if
     `/home/shared` free < 15 G). Record exit code and the N/A-gate
     enumeration for the park report.

**Tests:**
- Full suite: command as in step 1; expected 201 passed / 0 failed (same
  count as baseline; zero renames, zero skips added).
- Stress: each touched test passes 20/20 consecutive runs.
- Workspace: build exit 0; workspace --lib exit 0; hexagonal exit 0;
  gates-local.sh exit 0.

**Acceptance:**
- Full lib suite 201/0; lane row exit 0; 6×20 stress runs all green.
- fmt and clippy exit 0; workspace build/lib/hexagonal exit 0;
  gates-local.sh exit 0 with the N/A enumeration recorded.
- Zero `outbox.send` hits; no production diff.

- [x] 1.5
