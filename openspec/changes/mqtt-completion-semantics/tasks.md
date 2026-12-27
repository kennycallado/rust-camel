# Tasks: mqtt-completion-semantics

Execution order is sequential: `1.1 → 1.2 → 1.3 → 1.4 → 1.5 → 1.6`.
Dependencies: 1.4 and 1.5 depend on 1.2's `drive_loop` runtime parameter and
on 1.3's readiness/`ctx.mark_failed`; 1.5 edits the dispatch lines introduced
in 1.2.

Test-double note (all tasks): `RecordingRuntimeObservability::new(enabled)`
returns `Arc<Self>`; clone it into the producer/consumer and keep the handle
for assertions. Its `ops()`/`errors()` return `String` tuples, so compare via
small helpers that build `(String, String, String)` / `(String, String)` values
(`== vec![("mqtt".to_string(), ...)]`) rather than `&str` tuples.

Single-phase change. Scope: `crates/components/camel-mqtt/**` only. All tests
use the in-crate fake broker harness (`src/test_broker.rs`); no Docker, no real
network. Observed canonical requirements: `component-metrics-emission` —
`Uniform component operations family`; `delivery-completion-semantics` —
`MQTT producer completion semantics`, `MQTT consumer settlement semantics`,
`Observable signals contract`, `Timeouts cancellation and shutdown contract`,
`Compatibility notes and no silent default changes`; `mqtt` — producer
confirmation and manual-ack requirements.

## crate: camel-component-mqtt

### Task 1.1: Producer component-operations metric emission

**Files:**
- `crates/components/camel-mqtt/src/lib.rs` (modified)
- `crates/components/camel-mqtt/src/producer.rs` (modified)

**Steps:**
1. In `lib.rs`, change `MqttEndpoint::create_producer` to use its `rt`
   parameter (rename `_rt` → `rt`) and pass `rt` into `MqttProducer::new`.
   `RuntimeObservability` is already imported in `lib.rs`.
2. In `producer.rs`, add
   `pub(crate) fn record_publish(rt: &dyn RuntimeObservability, failed: bool)`
   that calls `rt.component_metrics("mqtt").observe("publish", failed)`.
   Import `RuntimeObservability` from `camel_component_api`.
3. Add `rt: Arc<dyn RuntimeObservability>` to `MqttProducer` and a matching
   `rt: Arc<dyn RuntimeObservability>` parameter to `MqttProducer::new` as the
   last parameter, after `fallback_reconnect`; store it. This changes the
   public `MqttProducer::new` signature (in-crate callers only: `lib.rs:129` and
   the `producer.rs` tests). Clone the `Arc` into the `call()` future.
4. In `Service::call`, wrap every return path so exactly one
   `record_publish(&*rt, failed)` observation is emitted per call:
   - the `!confirm_publish` fire-and-forget path observes `failed = false` on
     `Ok(exchange)` and `true` on every `Err` (missing topic, wildcard, bad QoS,
     body conversion, payload limit, permit error, `client.publish` error);
   - the confirmed path's synchronous validation failure (`resolved` `Err`)
     calls `record_publish(&*rt, true)` before returning the ready error future;
   - the confirmed QoS 0 path observes around its result;
   - the confirmed QoS 1/2 path observes `failed = result.is_err()` after the
     shared-deadline wait / `assess_confirmation`.
   A dropped future records no observation (observe only when the future
   resolves); the one narrow exception is the confirmed-path synchronous
   validation failure, observed eagerly in `call()` before the ready error
   future is returned.
5. In `producer.rs` tests, add
   `async fn make_producer_with_rt(broker_addr: SocketAddr, confirm_publish: bool, publish_ack_timeout_ms: u64, rt: Arc<dyn RuntimeObservability>) -> MqttProducer`
   and make the existing `make_producer` delegate to it with
   `Arc::new(NoopRuntimeObservability)`. Import
   `NoopRuntimeObservability` and
   `camel_component_api::test_support::RecordingRuntimeObservability`.

**Tests:**
- `producer_records_publish_success_fire_and_forget` — setup: `ProducerBroker::bind().await`, `serve(ProducerScript::WithholdPubAck)`, `rt = RecordingRuntimeObservability::new(true)`, `make_producer_with_rt(addr, false, 300, rt)`. Action: `call(exchange_for("p/t", Some("1")))` within `TEST_TIMEOUT`. Assert: result `Ok`; `rt.ops() == vec![("mqtt","publish","success")]`; `rt.errors().is_empty()`. Command: `cargo test -p camel-component-mqtt producer_records_publish_success_fire_and_forget`. Expected before implementation: fails to compile (no `make_producer_with_rt`/no observation).
- `producer_records_publish_success_confirmed` — setup: `ProducerBroker::bind().await`, `serve(ProducerScript::AckQos1)`, `rt(true)`, `make_producer_with_rt(addr, true, 2000, rt)`. Action: `call(exchange_for("p/t", Some("1")))` within `TEST_TIMEOUT`. Assert: `Ok`; `rt.ops() == vec![("mqtt","publish","success")]`; `rt.errors().is_empty()`.
- `producer_records_publish_failure_on_validation_error` — setup: `ProducerBroker::bind().await` (no serve), `rt(true)`, `make_producer_with_rt(addr, true, 1000, rt)`. Action: `call(exchange_for("p/t", Some("9")))` (invalid `CamelMqttQos`). Assert: `Err(CamelError::Config(_))`; `rt.ops() == vec![("mqtt","publish","failure")]`; `rt.errors() == vec![("mqtt","e:mqtt:publish")]`.
- `producer_records_publish_failure_on_confirmation_timeout` — setup: `ProducerBroker::bind().await`, `serve(ProducerScript::WithholdPubAck)`, `rt(true)`, `make_producer_with_rt(addr, true, 300, rt)`, outer timeout 800 ms. Action: `call(exchange_for("p/t", Some("1")))`. Assert: `Err(CamelError::ProcessorError(_))`; `rt.ops() == vec![("mqtt","publish","failure")]`; `rt.errors() == vec![("mqtt","e:mqtt:publish")]`; drop producer + abort broker.
- `producer_switch_off_suppresses_ops_but_keeps_error` — setup: `ProducerBroker::bind().await` (no serve), `rt = RecordingRuntimeObservability::new(false)`, `make_producer_with_rt(addr, true, 1000, rt)`. Action: `call(exchange_for("p/t", Some("9")))`. Assert: `Err(Config)`; `rt.ops().is_empty()`; `rt.errors() == vec![("mqtt","e:mqtt:publish")]`.

**Acceptance:**
- `cargo test -p camel-component-mqtt producer_records_` exits 0 (4 tests).
- `cargo test -p camel-component-mqtt producer_switch_off_` exits 0.
- `cargo test -p camel-component-mqtt --lib` exits 0 (existing producer tests updated and green).
- `cargo clippy -p camel-component-mqtt --all-targets -- -D warnings` exits 0.
- `record_publish` is the only producer-side `component_metrics("mqtt")` call site; no default in `config.rs` changes.

- [x] 1.1

### Task 1.2: Consumer consume-operation metric emission at dispatch boundary

**Files:**
- `crates/components/camel-mqtt/src/consumer.rs` (modified)

**Steps:**
1. In `consumer.rs`, add
   `pub(crate) fn record_consume(runtime: &dyn RuntimeObservability, failed: bool)`
   that calls `runtime.component_metrics("mqtt").observe("consume", failed)`.
2. In `run_consumer_loop`, record exactly one `consume` observation per
   dispatch result at the dispatch boundary:
   - `AckDecision::NoAck`: after `ctx.send(exchange).await` resolves, call
     `record_consume(&*runtime, result.is_err())` then propagate the `?` error;
   - `AckDecision::AckAfterSuccess`: after `ctx.send_and_wait(exchange).await`
     resolves, call `record_consume(&*runtime, result.is_err())` then keep the
     existing ack-on-Ok / `b-prime:mqtt:pipeline-failed`-on-Err handling.
   Do not observe on `check_payload_len` failure (before dispatch) and do not
   observe when a dispatch is abandoned by cancellation (tested in Task 1.5).
3. In the consumer test module, add a `runtime: Arc<dyn RuntimeObservability>`
   parameter to the `drive_loop` helper (after `reconnect`) and pass it into
   `run_consumer_loop`; update all existing `drive_loop` call sites
   (6 call sites in `consumer.rs`) to pass
   `Arc::new(NoopRuntimeObservability)`. Import
   `camel_component_api::test_support::RecordingRuntimeObservability`.

**Tests:**
- `consumer_records_consume_success_and_failure` — setup: `MultiSessionBroker::bind().await`, scripts `[Accept { session_present: false, connack_gate: None, publishes: [PublishSpec::new("drain/test", 1, QoS::AtLeastOnce, false, "m1"), PublishSpec::new("drain/test", 2, QoS::AtLeastOnce, false, "m2")], termination: UntilEof }]`, `rt = RecordingRuntimeObservability::new(true)`, `drive_loop(manual_qos1_config(AckMode::Manual), broker_config(addr), cancel, Pipeline::FailAt(2, "pipeline-failed"), zero_delay_retry(), rt)`. Action: poll until `rt.ops().len() == 2` within `DELIVERY_TIMEOUT`; join loop bounded. Assert: `rt.ops()` equals `[("mqtt","consume","success"), ("mqtt","consume","failure")]` (String-tuple comparison); `rt.errors()` contains `("mqtt","e:mqtt:consume")` (the `ComponentMetrics` facade forwards errors under the component identity) and `("route","b-prime:mqtt:pipeline-failed")`; loop result `Err(ProcessorError("pipeline-failed"))`; join broker bounded with health `Some(Ok(()))`. Do not assert wire `puback_pkids` here: rumqttc can return the buffered m1/m2 publishes before draining the queued PUBACK, and wire ack ordering is covered by the existing `pipeline_failure_closes_without_wire_ack` test.
- `consumer_records_consume_success_on_noack_dispatch` — setup: `MultiSessionBroker` single `Accept` with one `PublishSpec` m1 and `UntilEof`; `rt(true)`; `drive_loop(manual_qos1_config(AckMode::Auto), broker_config(addr), cancel, Pipeline::SucceedAll, zero_delay_retry(), rt)`. Action: poll until `rt.ops().len() == 1` within `DELIVERY_TIMEOUT`; cancel and join loop bounded. Assert: `rt.ops() == vec![("mqtt","consume","success")]`; loop `Ok(())`; `rt.errors().is_empty()`.
- `consumer_switch_off_suppresses_ops_but_keeps_error` — setup: `MultiSessionBroker` single `Accept` with one `PublishSpec` m1 and `UntilEof`; `rt = RecordingRuntimeObservability::new(false)`; `drive_loop(manual_qos1_config(AckMode::Manual), broker_config(addr), cancel, Pipeline::FailAt(1, "pipeline-failed"), zero_delay_retry(), rt)`. Action: join loop bounded. Assert: loop `Err(ProcessorError("pipeline-failed"))`; `rt.ops().is_empty()`; `rt.errors()` contains `("mqtt","e:mqtt:consume")` and `("route","b-prime:mqtt:pipeline-failed")`; join broker bounded with health `Some(Ok(()))`.

**Acceptance:**
- `cargo test -p camel-component-mqtt consumer_records_` exits 0.
- `cargo test -p camel-component-mqtt consumer_switch_off_` exits 0.
- `cargo test -p camel-component-mqtt --lib` exits 0 (all pre-existing consumer tests pass unchanged with the new `drive_loop` argument).
- `cargo clippy -p camel-component-mqtt --all-targets -- -D warnings` exits 0.

- [x] 1.2

### Task 1.3: CONNACK-gated readiness and pre-ready startup failure propagation

**Files:**
- `crates/components/camel-mqtt/src/consumer.rs` (modified)

**Steps:**
1. In `MqttConsumer::start`, remove the pre-spawn `ctx.mark_ready()` call and
   update the comment above it to state that readiness is signalled by
   `run_consumer_loop` on the first successful CONNACK + SUBSCRIBE enqueue
   (not SUBACK). Update the `startup_mode()` comment to stop pointing at the
   removed pre-spawn call.
2. In `run_consumer_loop`, add a local `let mut ready = false;`. In the
   `Ok(Event::Incoming(Packet::ConnAck(ack)))` arm, AFTER the entire
   `if should_resubscribe(...) { ... }` block completes without error (not
   inside it), call `ctx.mark_ready()` if `!ready` and set `ready = true`. This
   covers both `session_present=false` (subscribes then ready) and
   `session_present=true` (no subscribe, still ready). `should_resubscribe`
   behaviour and subscription loop logic stay unchanged.
3. Call `ctx.mark_failed(e.to_string())` before every pre-ready `Err` return
   path in `run_consumer_loop`:
   - `broker.host_port()` error (wrap with `map_err` that calls `mark_failed`
     and returns the same error);
   - TLS config build error under `#[cfg(feature = "tls")]`;
   - the `#[cfg(not(feature = "tls"))]` `mqtts://` config error;
   - `client.subscribe(...)` failure on CONNACK (`b-prime:mqtt:subscribe-failed`
     record stays).
   Keep the returned error value unchanged.
4. Do not call `mark_failed` for post-ready runtime errors beyond the existing
   returns; `StartupSignal::mark_failed` is idempotent once `Ready`.

**Tests:**
- `readiness_not_signalled_before_connack` — setup: `MultiSessionBroker::bind().await`, script `[Accept { session_present: false, connack_gate: Some(Arc::clone(&gate)), publishes: vec![], termination: UntilEof }]`, `let (signal, startup_rx) = StartupSignal::pair();`, `let ctx = ConsumerContext::new(tx, cancel.clone(), "route".to_string()).with_startup(signal);` spawn `run_consumer_loop` directly (keeping `rx` alive/spawned via `spawn_pipeline`). Action: poll `broker.records()` until `records[0].client_id.is_some()` within `DELIVERY_TIMEOUT` (CONNECT read, broker parked at the gate); then `timeout(Duration::from_millis(100), startup_rx.await_ready()).await` (assert `Err(_elapsed)`). Cleanup order: `gate.notify_one()` (release so the broker is not parked for `INNER_TIMEOUT`), poll `records[0].subscribe_pkids == vec![1]` within `JOIN_TIMEOUT`, `cancel.cancel()`, join loop (`Ok(())`), join broker (`Some(Ok(()))`), join pipeline bounded. Assert after cleanup: `records[0].puback_pkids.is_empty()` and `records[0].closed == true`. Command: `cargo test -p camel-component-mqtt readiness_not_signalled_before_connack`.
- `readiness_signalled_after_connack_and_subscribe` — setup: same gate-held broker and startup pair. Action: wait for `records[0].client_id.is_some()`; then `gate.notify_one()`; then `timeout(DELIVERY_TIMEOUT, startup_rx.await_ready()).await`; then poll `records[0].subscribe_pkids == vec![1]` within `JOIN_TIMEOUT`; cancel and join loop. Assert: `await_ready` is `Ok(Ok(()))`; broker observed exactly one SUBSCRIBE (`subscribe_pkids == vec![1]`); loop `Ok(())`; broker health `Some(Ok(()))`.
- `pre_ready_error_marks_startup_failed` — setup: `let (signal, startup_rx) = StartupSignal::pair();`, broker config with `url: "mqtt://:1883"` (host_port returns the missing-host config error). Action: spawn `run_consumer_loop` with the startup-paired ctx; await `timeout(DELIVERY_TIMEOUT, startup_rx.await_ready()).await`. Assert: `Ok(Err(CamelError::RouteError(message)))` where `message.contains("missing host")` and `!message.contains("dropped without resolving")`; joined loop is `Err(CamelError::Config(_))` containing `"missing host"`.

**Acceptance:**
- `cargo test -p camel-component-mqtt readiness_` exits 0 (2 tests).
- `cargo test -p camel-component-mqtt pre_ready_error_marks_startup_failed` exits 0.
- No `mark_ready()` call remains in `MqttConsumer::start`.
- Teardown claim verified by read (no camel-core change, out of scope): on an Explicit consumer startup failure the route controller aborts the spawned consumer task and cancels the consumer/pipeline tokens (`crates/camel-core/src/lifecycle/adapters/route_controller.rs:1559-1568`; trait path mirrors it), so the 90 s `CONSUMER_STARTUP_BUDGET` timeout does not leak the MQTT task.
- `cargo clippy -p camel-component-mqtt --all-targets -- -D warnings` exits 0.
- No config default changes (`confirm_publish == false`, `publish_ack_timeout_ms == 30_000`, `ack_mode == Auto`).

- [x] 1.3

### Task 1.4: Bounded consumer reconnect via NetworkRetryPolicy exhaustion

**Files:**
- `crates/components/camel-mqtt/src/consumer.rs` (modified)

**Steps:**
1. In `run_consumer_loop`'s `Err(e)` arm of `eventloop.poll()`, implement
   `NetworkRetryPolicy` semantics (`attempt` is zero-based; CONNACK resets it to
   `0`):
   - if `!reconnect.should_retry(attempt + 1)`: record
     `runtime.metrics().increment_errors(&route_id, "e:mqtt:reconnect-exhaustion")`;
     log with `error!(route_id = %route_id, attempt, error = %e, "MQTT consumer reconnect attempts exhausted")` and a
     `// log-policy: system-broken` comment; build
     `let message = format!("mqtt consumer: reconnect attempts exhausted after {attempt} retries: {e}");`;
     call `ctx.mark_failed(message.clone())`; `return Err(CamelError::ProcessorError(message))`.
   - otherwise: warn, compute `let delay = reconnect.delay_for(attempt)`, set
     `attempt = attempt.saturating_add(1)`, and sleep in a
     `tokio::select! { biased; _ = cancel_token.cancelled() => break, _ = tokio::time::sleep(delay) => {} }`.
2. Keep `max_attempts = 0` unlimited and `enabled = false` exhausting on the
   first connection error (both fall out of `should_retry`).
3. Ensure the exhaustion path does not double-log an error from any other
   handler; no other code path handles reconnect errors.

**Tests:**
- `reconnect_exhaustion_fails_loop_and_marks_startup_failed` — setup: `MultiSessionBroker::bind().await`, scripts `[RejectBeforeConnAck { rejected: Arc::new(Notify::new()) }, RejectBeforeConnAck { rejected: Arc::new(Notify::new()) }]`; policy `NetworkRetryPolicy { enabled: true, max_attempts: 2, initial_delay: Duration::ZERO, max_delay: Duration::ZERO, jitter_factor: 0.0, ..NetworkRetryPolicy::default() }`; startup pair + `RecordingRuntimeObservability::new(true)`; spawn loop directly with `ctx.with_startup(signal)`. Action: `join_loop_bounded(JOIN_TIMEOUT)`; then `timeout(DELIVERY_TIMEOUT, startup_rx.await_ready()).await`; join broker bounded. Assert: loop result `Ok(Err(CamelError::ProcessorError(msg)))` with `msg.contains("reconnect attempts exhausted")`; startup result `Ok(Err(CamelError::RouteError(msg2)))` with `msg2.contains("reconnect attempts exhausted")`; `broker.records().len() == 2` and both `closed == true`; `rt.errors()` contains `("route","e:mqtt:reconnect-exhaustion")`; broker health `Some(Ok(()))`. Command: `cargo test -p camel-component-mqtt reconnect_exhaustion_fails_loop_and_marks_startup_failed`.
- `reconnect_retry_then_recovers_and_resets_attempts` — setup: broker scripts `[RejectBeforeConnAck { rejected: Arc::new(Notify::new()) }, Accept { session_present: false, connack_gate: None, publishes: [PublishSpec::new("drain/test", 1, QoS::AtLeastOnce, false, "m1")], termination: UntilEof }]`; same zero-delay policy with `max_attempts: 2`; `drive_loop(manual_qos1_config(AckMode::Manual), broker_config(addr), cancel, Pipeline::SucceedAll, policy, Arc::new(NoopRuntimeObservability))`. Action: poll `counter == 1` within `DELIVERY_TIMEOUT`; cancel; join loop bounded; join broker. Assert: loop `Ok(())`; `broker.records().len() == 2`; `records[1].subscribe_pkids == vec![1]`; `records[0].subscribe_pkids.is_empty()`; broker health `Some(Ok(()))`.
- `reconnect_exhaustion_after_ready_returns_err` — setup: broker scripts `[Accept { session_present: false, connack_gate: None, publishes: [PublishSpec::new("drain/test", 1, QoS::AtLeastOnce, false, "m1")], termination: CloseAfterDispatch { dispatch_seen, closed } }, RejectBeforeConnAck { rejected: Arc::new(Notify::new()) }]`; `max_attempts: 2` zero-delay policy; `StartupSignal::pair()`; build `mpsc::channel(64)`, `spawn_pipeline(rx, counter, Pipeline::SucceedAll)`, `ctx = ConsumerContext::new(tx, cancel.clone(), "route".to_string()).with_startup(signal)`, and spawn `run_consumer_loop` directly with `RecordingRuntimeObservability::new(true)`. Action: await `timeout(DELIVERY_TIMEOUT, startup_rx.await_ready()).await` (resolves on session-0 CONNACK) and assert it is `Ok(Ok(()))`; poll `counter == 1` within `DELIVERY_TIMEOUT`; call `dispatch_seen.notify_one()`; `wait_notified_bounded(&closed, "session-zero close")`; join loop bounded; join broker bounded. Assert: startup result `Ok(Ok(()))`; loop result `Ok(Err(CamelError::ProcessorError(msg)))` with `msg.contains("reconnect attempts exhausted")`; `broker.records().len() == 2` (session-0 close is poll error #1 → retry allowed because `should_retry(1)` is true with `max_attempts=2`, then session-1 rejection is error #2 → `should_retry(2)` false → exhausted); `rt.errors()` contains `("route","e:mqtt:reconnect-exhaustion")`; broker health `Some(Ok(()))`. Note: `mark_failed` is a no-op once ready; the `Err` is the required crash signal.

**Acceptance:**
- `cargo test -p camel-component-mqtt reconnect_` exits 0 (3 tests).
- Existing recovery tests (`consumer_recovers_after_startup_broker_unavailable`, `persistent_session_redelivers_after_connection_loss`) still pass unchanged with `max_attempts: 0` zero-delay policy.
- `cargo clippy -p camel-component-mqtt --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-test-sleep` reports no new finding in `consumer.rs` (test bodies contain no sleep; backoff sleep stays in production code).

- [x] 1.4

### Task 1.5: Cancellation-aware held-route dispatch

**Files:**
- `crates/components/camel-mqtt/src/consumer.rs` (modified)

**Steps:**
1. Make both dispatch awaits in the `Packet::Publish` arm cancellation-aware
   with `tokio::select! { biased; _ = cancel_token.cancelled() => { info!(route_id = %route_id, "MQTT consumer shutting down during dispatch"); break; }, result = <dispatch future> => result }`:
   - `AckDecision::NoAck`: select over `ctx.send(exchange)`;
   - `AckDecision::AckAfterSuccess`: select over `ctx.send_and_wait(exchange)`.
2. On the cancellation arm: emit no PUBACK, call no `record_consume`, record no
   error label, and `break` the loop (returns `Ok(())`). On the resolved arm:
   keep the Task 1.2 `record_consume` call and the existing ack/pipeline error
   handling exactly as they are.
3. Keep the pre-existing outer `select!` cancel arm unchanged.

**Tests:**
- `cancel_while_route_held_returns_ok_without_puback_or_consume_op` — setup: `MultiSessionBroker::bind().await`, script `[Accept { session_present: false, connack_gate: None, publishes: [PublishSpec::new("drain/test", 1, QoS::AtLeastOnce, false, "m1")], termination: UntilEof }]`, `rt = RecordingRuntimeObservability::new(true)`, `let (held_tx, mut held_rx) = mpsc::channel(4);`, `drive_loop(manual_qos1_config(AckMode::Manual), broker_config(addr), cancel.clone(), Pipeline::Held { tx: held_tx }, zero_delay_retry(), rt)`. Action: `recv_held_bounded(&mut held_rx, "held route packet 1")` (claim the envelope and hold the reply sender, never replying); call `cancel.cancel()`; `join_loop_bounded(JOIN_TIMEOUT)`. Assert: loop result `Ok(Ok(()))`; poll `broker.records()[0].closed` within `JOIN_TIMEOUT`; `broker.records()[0].puback_pkids.is_empty()`; `rt.ops().is_empty()`; `rt.errors().is_empty()`; join pipeline + broker bounded with health `Some(Ok(()))`. Command: `cargo test -p camel-component-mqtt cancel_while_route_held_returns_ok_without_puback_or_consume_op`.

**Acceptance:**
- `cargo test -p camel-component-mqtt cancel_while_route_held_returns_ok_without_puback_or_consume_op` exits 0.
- Existing held-route tests (`held_pipeline_disconnect_returns_route_error_without_puback`, `persistent_session_redelivers_after_connection_loss`) still pass.
- `cargo clippy -p camel-component-mqtt --all-targets -- -D warnings` exits 0.
- No sleep-based synchronization in tests; all waits bounded by existing `DELIVERY_TIMEOUT`/`JOIN_TIMEOUT`.

- [x] 1.5

### Task 1.6: Closing gate verification

**Files:**
- none (verification only; no file edits)

**Steps:**
1. From the worktree, run each mission gate from the mission order in
   sequence and record its exit code:
   `cargo test -p camel-component-mqtt`,
   `cargo clippy -p camel-component-mqtt --all-targets -- -D warnings`,
   `cargo fmt --check --all`,
   `cargo build --workspace`,
   `cargo test --workspace --lib`,
   `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`,
   `openspec validate mqtt-completion-semantics --type change --json`,
   and `bash scripts/gates-local.sh`.
2. Run `bash scripts/gates-local.sh` in the foreground (or as a transient
   `systemd-run --user --unit=gates-mqtt-completion-slice --collect ...`
   unit polled to completion in the same turn; never `nohup`/detached).
3. For every gate whose diff has no `*.rs`/`Cargo.toml` change, mark it
   `N/A — no Rust changed`; otherwise record its exit code.
4. If any file outside `crates/components/camel-mqtt/**` and the change dir
   is modified, revert the out-of-scope change (or return to the owning task)
   and re-run the affected gates.

**Tests:** none authored (verification task).

**Acceptance:**
- Every gate command above exits 0.
- `gates-local.sh` exits 0 with the `camel-component-mqtt` lane passing; N/A
  gates are explicitly enumerated.
- No file changes are made by this task.

- [x] 1.6
