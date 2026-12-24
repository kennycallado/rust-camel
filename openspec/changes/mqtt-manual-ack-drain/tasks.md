# Tasks: mqtt-manual-ack-drain

Single phase (probe proved one defect; `design.md` records no `## Phases`
section). All tasks live in `camel-component-mqtt`. The one-line production
fix is Task 1.3; Tasks 1.1–1.2 build the regression harness and suite, so
the fix lands with its proof (TDD: red baseline captured in Task 1.2 BEFORE
Task 1.3 applies the fix). Spec reference: `specs/mqtt/spec.md` (frozen):
Requirement "MQTT manual-ack drain progress", scenarios S1 (drain >10),
S2 (manual ack only after pipeline success), S3 (auto ack unaffected).

Global test-harness rules (apply to Tasks 1.1–1.3):

- Every `await` in test/harness code is bounded: poll-until loops are
  `loop { if cond { break } yield_now().await }` wrapped in an outer
  `tokio::time::timeout`; NO inner timed sleeps, no `tokio::time::sleep`.
  No `unwrap()`: `expect("reason")` everywhere.
- Every spawned task (broker script, pipeline, consumer loop) has its
  `JoinHandle` retained by the test. Deadlines live INSIDE the spawned
  futures too (timing out a join does not bound the spawned task): the
  broker script and pipeline tasks wrap every `recv`/read `await` in an
  inner `tokio::time::timeout(Duration::from_secs(60), ..)` and end
  themselves when it fires — 60 s strictly exceeds every test-phase outer
  timeout (10 s / 5 s), so outer timeouts stay the operative bound while
  no spawned future can run away. On any timeout or failed expectation
  the test routes through ONE cleanup helper: it aborts and then
  borrowed-bounded-joins (`&mut handle` under `timeout`, so a timed-out
  join is still abortable) ALL outstanding handles — loop, pipeline, AND
  broker script — retiring any handle whose join already completed so it
  is never polled twice. Note: in the pre-fix stall, token cancellation
  cannot interrupt the loop while it is parked inside the inline
  `client.ack()` enqueue (`consumer.rs:250-283`) — only `abort()` stops
  it; this is exactly the RED evidence being captured.
- The fixture tracks its own health: the broker script task records
  `Result<(), String>` into a shared slot; a clean client close is EOF
  (`Ok(0)`) with a FULLY consumed read buffer — EOF with a partial MQTT
  packet buffered is `Err` (never a clean close); a genuine decode error
  or socket error mid-test is `Err(msg)` and the test FAILS the fixture.
  Tests bounded-join the broker script handle BEFORE asserting health or
  the final wire trace — the join makes the health observation conclusive.

## camel-component-mqtt

### Task 1.1: Fake MQTT 3.1.1 broker test harness (cfg(test) module)

**Files:**
- `crates/components/camel-mqtt/src/test_broker.rs` (new)
- `crates/components/camel-mqtt/src/lib.rs` (modified — add one line)

**Steps:**
1. In `lib.rs`, inside the module tree next to the existing private modules,
   add `#[cfg(test)] mod test_broker;` (compiles only under `cargo test`).
2. Create `src/test_broker.rs` with `pub(crate) fn encode_connack() ->
   bytes::BytesMut` that builds `rumqttc::mqttbytes::v4::ConnAck::new(
   ConnectReturnCode::Success, false)` and calls `.write(&mut buf)`,
   `expect("connack encode")`ing the returned
   `Result<usize, mqttbytes::Error>` (every `.write` in the fork returns
   a `Result` — always expect it, never ignore: `unused_must_use` fails
   clippy `-D warnings`).
3. Add `pub(crate) fn encode_suback(pkid: u16) -> bytes::BytesMut` building
   `SubAck::new(pkid, vec![SubscribeReasonCode::Success(QoS::AtLeastOnce)])`.
4. Add `pub(crate) fn encode_publish_burst(topic: &str, pkids:
   std::ops::RangeInclusive<u16>) -> bytes::BytesMut`: for pkid in the
   range build `Publish::new(topic, QoS::AtLeastOnce,
   format!("m{pkid}"))`, set `publish.pkid = pkid` (required: `.write`
   rejects QoS 1 with pkid 0), call `.write(&mut buf)` with `expect`;
   return ONE contiguous buffer containing the packets in pkid order.
5. Add `pub(crate) struct FakeMqttBroker` holding: `SocketAddr`,
   `Arc<Mutex<Vec<u16>>>` for observed PUBACK pkids (wire order),
   `Arc<AtomicBool>` for `closed`, `Arc<Mutex<Option<tokio::net::
   TcpListener>>>` listener slot, and `Arc<Mutex<Option<Result<(), String>>>`
   fixture-health slot. Provide:
   - `pub(crate) async fn bind() -> Self` — `TcpListener::bind(
     "127.0.0.1:0").await` (listener held until serve; no free-port probe
     vocabulary).
   - `pub(crate) fn addr(&self) -> SocketAddr`.
   - `pub(crate) fn serve_handshake_then(&self, after_suback: AfterSubAck)
     -> tokio::task::JoinHandle<Result<(), String>>` — moves the listener
     OUT of the slot (the spawned task owns it) and spawns the script task;
     returns its handle so the test can abort + bounded-join it.
   - `pub(crate) enum AfterSubAck` (new symbol): `Burst(u16)` |
     `OneByOneAfterAcks { first_two: [u16; 2], then: u16 }`.
   - Script task (single connection): loop reading MQTT packets with
     `rumqttc::mqttbytes::v4::Packet::read(&mut buf, 262_144)` over a read
     buffer fed by `AsyncReadExt::read_buf`; every read/recv `await` is
     wrapped in the task's inner `timeout(Duration::from_secs(60), ..)`
     (see the global rules — the task ends itself if it fires, keeping
     the outer test timeouts operative);
     `Err(Error::InsufficientBytes(_))`
     means keep accumulating (rumqttc's own `tests/broker.rs:325-339`
     pattern); only genuine decode errors or socket errors end the task
     with `Err(msg)`; client EOF (`Ok(0)`) ends with `Ok(())` after
     setting `closed` — but if the read buffer holds a PARTIAL MQTT
     packet at EOF, that is NOT a clean close: end with
     `Err("eof with partial packet buffered")` instead (conclusive EOF
     requires a fully consumed stream). On `Packet::Connect` write `encode_connack()`.
     On `Packet::Subscribe`: write `encode_suback(sub.pkid)` followed by
     the initial publishes IN ONE FLUSH (one contiguous buffer, one
     `write_all`, before reading any PUBACK) — under `Burst(n)` the
     initial publishes are pkids `1..=n`; under `OneByOneAfterAcks` they
     are exactly the two `first_two` publishes. Under `OneByOneAfterAcks`,
     once BOTH `first_two` pkids are observed in the PUBACK stream, write
     the single `then` publish. `Packet::PubAck(a)` pushes `a.pkid` into
     the observed vec. Ignore `Packet::PingReq` (tests finish well inside
     the 60 s keep-alive).
   - `pub(crate) fn pubacks(&self) -> Vec<u16>` — snapshot of observed
     wire PUBACK pkids in order.
   - `pub(crate) fn closed(&self) -> bool`.
   - `pub(crate) fn health(&self) -> Option<Result<(), String>>` —
     fixture-health snapshot.

**Tests:**
- name: `broker_packet_helpers_roundtrip`
  - setup: none (pure functions).
  - action: build `encode_connack() + encode_suback(1) +
    encode_publish_burst("drain/test", 1..=25)` into one `BytesMut`;
    decode packets one by one with `Packet::read(&mut buf, 262_144)`.
  - assert: decoded sequence is `ConnAck`, `SubAck`, then exactly 25
    `Publish` with pkids `1..=25` in order, each
    `qos == QoS::AtLeastOnce`; final `buf` is empty.
  - command: `cargo test -p camel-component-mqtt --lib broker_packet_helpers_roundtrip`
  - expected: PASS immediately (helpers are this task's deliverable).
- name: `broker_smoke_burst_mode`
  - setup: `FakeMqttBroker::bind()`, `serve_handshake_then(Burst(25))`
    (handle retained).
  - action: raw `tokio::net::TcpStream` client (encode CONNECT + SUBSCRIBE
    for "drain/test" with the fork's `Connect`/`Subscribe` types, pkid 1)
    writes both packets; bounded poll-until it has read CONNACK, SUBACK,
    and 25 publishes; then closes the write side and drops the stream.
  - assert: `broker.pubacks()` is empty (no client PUBACKs sent);
    after dropping the stream, borrowed bounded join of the script
    handle returns `Ok(())`, THEN `broker.closed()` is true and
    `broker.health()` is `Some(Ok(()))`.
  - command: `cargo test -p camel-component-mqtt --lib broker_smoke_burst_mode`
  - expected: PASS immediately (harness smoke, no consumer involved).
- name: `broker_smoke_one_by_one_mode`
  - setup: `FakeMqttBroker::bind()`,
    `serve_handshake_then(OneByOneAfterAcks { first_two: [1, 2], then: 3 })`
    (handle retained).
  - action: raw client performs CONNECT/SUBSCRIBE; bounded poll-until it
    has read CONNACK, SUBACK, publishes 1 and 2; send wire
    `PubAck::new(1)` and `PubAck::new(2)` from the raw client; bounded
    poll-until it has read publish 3; drop the stream.
  - assert: `broker.pubacks() == vec![1, 2]` (observed before publish 3
    was written — this ordering is the whole point of the mode);
    after dropping the stream, borrowed bounded join of the script
    handle returns `Ok(())`, THEN `broker.closed()` is true and
    `broker.health()` is `Some(Ok(()))`.
  - command: `cargo test -p camel-component-mqtt --lib broker_smoke_one_by_one_mode`
  - expected: PASS immediately.

**Acceptance:**
- `cargo test -p camel-component-mqtt --lib` exits 0 (all helpers + 3
  harness tests green; no unused-fixture warnings).
- `cargo clippy -p camel-component-mqtt --all-targets -- -D warnings`
  exits 0.
- `cargo fmt --check --all` exits 0.
- `grep -c "unwrap()" crates/components/camel-mqtt/src/test_broker.rs`
  is 0 (repo-relative path).

- [x] 1.1

### Task 1.2: Consumer-loop regression suite (three tests, RED baseline)

**Files:**
- `crates/components/camel-mqtt/src/consumer.rs` (modified — tests module
  only; NO production-line changes in this task)
- `target/mqtt-manual-ack-drain/baseline.md` (new, UNTRACKED — the RED
  baseline ledger lives under the worktree `target/` dir, OUTSIDE the
  change directory, so creating it does not invalidate the plan digest or
  block a resumed `/opsx:apply`; written in step 8)

**Steps:**
1. In the existing `#[cfg(test)] mod tests` of `consumer.rs`, add helper
   `fn manual_qos1_config(ack_mode: AckMode) -> MqttEndpointConfig`
   returning a config with `subscriptions: vec!["drain/test".into()]`,
   `qos: QosLevel::AtLeastOnce`, `ack_mode`, `clean_session: false`,
   `keep_alive_secs: 60`, `max_payload_bytes: 256 * 1024` (manual mode
   requires `clean_session == false` and QoS ≥ 1 per `config.rs`
   validation). Only `broker_config` takes the broker address.
2. Add helper `fn broker_config(addr: SocketAddr) -> MqttBrokerConfig`
   with `url: format!("mqtt://{addr}")`, no credentials, no TLS.
3. Add `enum Pipeline { SucceedAll, FailAt(u16, &'static str) }` (new
   symbol) and helper `fn spawn_pipeline(rx: mpsc::Receiver<
   ExchangeEnvelope>, counter: Arc<AtomicUsize>, mode: Pipeline) ->
   tokio::task::JoinHandle<()>`: loops `rx.recv().await`; for each
   `ExchangeEnvelope`: if `env.reply_tx` is `Some(rt)` (manual mode,
   `send_and_wait` path), take it and complete it —
   `Err(CamelError::ProcessorError(marker))` when `mode` says fail for
   this delivery ordinal, else `Ok(env.exchange)` — and increment
   `counter` ONLY after the reply was sent successfully; if `reply_tx` is
   `None` (auto mode, `send` path) increment `counter` with no reply.
   Breaks when the channel closes; every `rx.recv().await` is wrapped in
   the task's inner `timeout(Duration::from_secs(60), ..)` (global rules
   — the task ends itself when it fires).
4. Add helper `async fn drive_loop(config: MqttEndpointConfig, broker:
   MqttBrokerConfig, cancel: CancellationToken, mode: Pipeline) ->
   (JoinHandle<Result<(), CamelError>>, JoinHandle<()>, Arc<AtomicUsize>)`:
   creates the `mpsc::channel(64)` pair, the delivery counter, the
   `ConsumerContext::new(tx, cancel.clone(), "route".into())`, spawns
   `spawn_pipeline(rx, counter.clone(), mode)`, spawns
   `run_consumer_loop(config, broker, "test-client".into(),
   NetworkRetryPolicy::default(), ctx, cancel, Arc::new(
   NoopRuntimeObservability), "route".into())` and returns
   `(loop_handle, pipeline_handle, counter)`. The test keeps a clone of
   the cancel token for step (c) (the loop consumes its own clone).
5. Test `manual_ack_drains_more_than_ten_inflight` (spec scenario S1):
   `#[tokio::test]`; bind `FakeMqttBroker`, retain the script handle from
   `serve_handshake_then(AfterSubAck::Burst(25))`; `drive_loop(
   manual_qos1_config(AckMode::Manual), broker_config(addr), cancel,
   Pipeline::SucceedAll)`; then in THIS exact order: (a) bounded
   poll-until `counter.load() == 25` under a 10 s outer `timeout`
   (poll-until loop with `yield_now().await` inside the timeout — NO
   sleeps); (b) bounded poll-until `broker.pubacks() ==
   (1..=25).collect()` under a 5 s outer timeout (PUBACKs reach the wire
   only when the event buffer empties, so this lags deliveries);
   (c) `cancel()` the token; (d) bounded wait (5 s) for the loop handle
   to return `Ok(())`; (e) drop the consumer side so the broker sees EOF
   and bounded poll-until (5 s) `broker.closed()`; (f) bounded join the
   broker script handle (borrowed `&mut handle` under `timeout`, so a
   timeout still leaves the handle abortable); (g) bounded join (5 s,
   same borrowed pattern) the pipeline handle; (h) NOW assert
   `broker.health() == Some(Ok(()))`, the FINAL `broker.pubacks()`
   sequence is exactly `1..=25` (catches duplicates appearing after
   cancellation), and the loop returned `Ok(())`. The test itself never
   writes any ledger file: on ANY timeout in (a)-(d) it eprintln!s the
   diagnostics — wait stage reached, dispatched count (`counter.load()`),
   wire trace (`broker.pubacks()`), fixture health — then `abort()`s the
   loop + pipeline handles (borrowed-join each after abort), and lets the
   assertion fail; that failure IS the RED evidence the step-8
   classification consumes. All failure paths use the single cleanup
   helper from the global rules (abort + borrowed bounded join of ALL
   outstanding handles — loop, pipeline, broker script — retiring
   completed handles).
6. Test `pipeline_failure_closes_without_wire_ack` (spec scenario S2,
   narrowed coverage per design.md): broker scripted
   `OneByOneAfterAcks { first_two: [1, 2], then: 3 }` (SUBACK + publishes
   1 and 2 in one flush; publish 3 only after wire PUBACKs 1 and 2 are
   OBSERVED); `drive_loop(manual_qos1_config(AckMode::Manual),
   broker_config(addr), cancel, Pipeline::FailAt(3, "inject-fail-3"))`;
   inside a 10 s timeout assert the handle returns
   `Err(CamelError::ProcessorError(s))` with `s == "inject-fail-3"`
   (exact injected error, not just any error); then drop the consumer
   side and bounded poll-until (5 s) `broker.closed()` (clean EOF);
   bounded join the broker script handle (borrowed under `timeout`) and
   the pipeline handle (5 s, borrowed) ON THE SUCCESS PATH TOO; then
   assert `broker.health() == Some(Ok(()))` and the final
   `broker.pubacks() == vec![1, 2]` (no wire PUBACK for pkid 3, and no
   late duplicates after EOF). On any timeout: eprintln! the same
   diagnostics and route through the same cleanup helper (abort +
   borrowed bounded join of ALL outstanding handles including the broker
   script; retire completed handles), then fail the assertion.
7. Test `auto_ack_mode_drains_and_state_machine_acks` (spec scenario S3):
   same shape as the first test but `AckMode::Auto` and burst 25; same
   (a)-(h) ordering: poll-until 25 deliveries, poll-until
   `broker.pubacks() == (1..=25).collect()`, cancel, bounded wait for
   `Ok(())`, clean EOF, borrowed bounded joins of broker + pipeline
   handles, THEN health + final wire trace (one PUBACK per fixture packet
   id 1..25, state-machine acks, no consumer involvement).
8. Run the three tests against the UNFIXED code (`.capacity(10)` still
   present) and capture the RED baseline per design.md F1 protocol: for
   the S1 test the EXPECTED stall shape is 11 dispatches, 0 wire PUBACKs,
   the loop parked in the ack enqueue — note that "acks 1–10 queued in
   `control_requests`" and "the 11th enqueue parked" are SOURCE-BASED
   INFERENCE from design.md (the mechanism), NOT direct test
   observations; the direct observations are dispatched count and wire
   PUBACK count. Write `target/mqtt-manual-ack-drain/baseline.md` HERE
   (UNTRACKED, outside the change directory; the implementer writes it
   from the test run's captured output — the tests themselves never
   write files), one row per attempt: attempt number, test, wait stage
   reached, dispatched count, wire PUBACK count, stall yes/no. At most 3
   attempts
   in total; if the S1 test never stalls, report that in the ledger —
   it does not block (the shipped acceptance is the post-fix suite
   green). Distinguish the expected stall shape from UNRELATED failures
   (compile errors, unexpected assertions) — an unrelated failure must be
   investigated, not recorded as baseline. Tests S2 and S3 are expected
   to PASS pre-fix (they pin preserved behavior) and their passes are
   MANDATORY before proceeding. The ledger's final content is copied
   verbatim into the Task 1.4 implementation report (target/ is pruned
   at park, so the report is the durable record).

**Tests:** (the three tests above ARE the deliverable)
- name: `manual_ack_drains_more_than_ten_inflight`
  - setup: FakeMqttBroker on 127.0.0.1:0, burst 25, manual mode config.
  - action: drive the real `run_consumer_loop` (real `AsyncClient` +
    `EventLoop`) through a succeeding pipeline.
  - assert: 25 deliveries; final wire trace PUBACK pkids exactly `1..=25`
    in order after clean EOF; loop returns `Ok(())` after cancel — all
    inside bounded timeouts.
  - command: `cargo test -p camel-component-mqtt --lib manual_ack_drains_more_than_ten_inflight`
  - expected: FAIL pre-fix (bounded timeout at ack #11: 11 dispatched, 0
    wire PUBACKs, acks 1–10 queued in `control_requests`); PASS post-fix.
- name: `pipeline_failure_closes_without_wire_ack`
  - setup: broker sends SUBACK + publishes 1,2 in one flush; publish 3
    only after wire PUBACKs 1 and 2 are observed.
  - action: fail pipeline delivery 3 with
    `ProcessorError("inject-fail-3")`.
  - assert: loop returns exactly that error; final wire PUBACKs exactly
    `[1, 2]`; connection closed with clean EOF within the bounded window.
  - command: `cargo test -p camel-component-mqtt --lib pipeline_failure_closes_without_wire_ack`
  - expected: PASS pre-fix and post-fix (covers today's contract).
- name: `auto_ack_mode_drains_and_state_machine_acks`
  - setup: Auto mode, burst 25 QoS 1.
  - action: drive the loop through a succeeding pipeline (fire-and-forget
    dispatch path, no replies).
  - assert: 25 deliveries; final wire trace PUBACK pkids exactly `1..=25`.
  - command: `cargo test -p camel-component-mqtt --lib auto_ack_mode_drains_and_state_machine_acks`
  - expected: PASS pre-fix and post-fix.

**Acceptance:**
- `target/mqtt-manual-ack-drain/baseline.md` exists with one row per
  attempt (attempt #, test, wait stage, dispatched count, wire PUBACK
  count, stall yes/no) and ≤ 3 attempts total for the S1 test; S2 and S3
  PASS pre-fix (mandatory).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-mqtt --all-targets -- -D warnings`
  exits 0.

- [x] 1.2

### Task 1.3: The fix — unbounded request channel

**Files:**
- `crates/components/camel-mqtt/src/consumer.rs` (modified — one line +
  comment)
- `target/mqtt-manual-ack-drain/baseline.md` (modified — append the
  post-fix row; UNTRACKED, under `target/`)

**Steps:**
1. Replace `AsyncClient::builder(mqtt_opts).capacity(10).build()` with
   `AsyncClient::builder(mqtt_opts).unbounded().build()` in
   `run_consumer_loop` (consumer.rs:241).
2. Replace/extend the immediate comment with the rationale from
   design.md: manual acks enqueue into the bounded `control_requests`
   channel; `EventLoop::select()` returns buffered publish events before
   the request-drain phase, so an inline `client.ack().await` can park the
   only polling task once ≥10 acks are queued (deadlock at 11 processed
   messages, bd rc-fas4x). Unbounded breaks the circular wait; memory is
   governed by read batching, control-drain cadence, and the subscription
   count (both client queues are unbounded; see design.md).
3. Run the full library suite (`cargo test -p camel-component-mqtt
   --lib`): IF Task 1.2 observed the expected pre-fix stall, the S1 test
   flips to PASS; if the ledger recorded a never-stalled pre-fix run,
   the S1 test was already green pre-fix — record that in the post-fix
   row. Either way the S2 and S3 tests stay PASS and all pre-existing
   unit tests stay green. Append the "post-fix" row to
   `target/mqtt-manual-ack-drain/baseline.md`
   with the S1 test's dispatched and wire PUBACK counts.

**Tests:**
- name: (re-run of the Task 1.2 suite plus the whole `--lib` suite)
  - setup: as in Task 1.2.
  - action: `cargo test -p camel-component-mqtt --lib`.
  - assert: the full `--lib` suite passes (harness smoke tests + 3
    regression tests + all pre-existing unit tests); S1 green.
  - command: `cargo test -p camel-component-mqtt --lib`
  - expected: PASS post-fix (0 failed).

**Acceptance:**
- `git diff` on `consumer.rs` shows exactly one production line changed
  (`.capacity(10)` → `.unbounded()`) plus comment lines, verified against
  the Task 1.2 completed state.
- `cargo test -p camel-component-mqtt --lib` exits 0.
- `cargo clippy -p camel-component-mqtt --all-targets -- -D warnings`
  exits 0; `cargo fmt --check --all` exits 0.

- [x] 1.3

### Task 1.4: Component-lane gates + spec validation (verification only)

**Files:** none (verification-only task; no file is created or modified —
`target/mqtt-manual-ack-drain/baseline.md` reached its final state in Task 1.3)

**Steps:**
1. Run the component lane with the workspace-unification caveat checked:
   `cargo test -p camel-component-mqtt` (default features, includes
   `tests/mqtt_component.rs`), then `cargo test -p camel-component-mqtt
   --lib` — both exit 0.
2. Run `cargo build -p camel-component-mqtt` (exit 0).
3. Run `cargo xtask lint-unwrap && cargo xtask lint-secrets && cargo xtask
   lint-test-sleep && cargo xtask lint-unbounded-wait && cargo xtask
   lint-no-free-port` (from the repo root of the worktree) — all exit 0
   (unbounded-wait / no-free-port ratchets must not increase).
4. Run `openspec validate mqtt-manual-ack-drain --type change --json` —
   passed == 1, failed == 0.
5. Report the gate table (command → exit code) in the task result.

**Tests:**
- name: (gate run, no new test code)
  - setup: Task 1.3 merged in the worktree.
  - action: run the commands above.
  - assert: every command exits 0; ratchet files unchanged.
  - command: `cargo test -p camel-component-mqtt && cargo build -p camel-component-mqtt`
  - expected: PASS (exit 0).

**Acceptance:**
- All listed commands exit 0; `openspec validate` passes with 0 failures.
- No file outside `crates/components/camel-mqtt/` and
  `openspec/changes/mqtt-manual-ack-drain/` is modified by this change.
- Scope note (proposal.md alignment): the FULL gate registry sweep
  (`cargo build --workspace`, `cargo test --workspace --lib`,
  `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`,
  `bash scripts/gates-local.sh` as merge-gate precondition) is executed by
  the conductor at STAGE 4 close — not in this task. Network/docs gates
  (`lint-commits`, `doc-guide-test`, `cargo-audit`) are CI-owned per the
  AGENTS.md gate contract; the `camel-component-mqtt | local` lane row
  already exists (AGENTS.md:317).

- [x] 1.4
