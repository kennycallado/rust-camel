# Tasks: delivery-acceptance-matrix

## camel-component-mqtt

### Task 1.1: Add scripted session acceptance tests for MQTT consumer recovery and replay

**Files:**
- `crates/components/camel-mqtt/src/test_broker.rs` (modified)
- `crates/components/camel-mqtt/src/consumer.rs` (modified)

**Steps:**
1. In `test_broker.rs`, add a cfg(test) multi-session loopback broker helper using the existing `FakeMqttBroker` conventions. It records each connection's client ID, SUBSCRIBE packet IDs, and PUBACK packet IDs. Support rejecting/closing a session before CONNACK, gating a session response with a `tokio::sync::Notify`, sending PUBLISH with explicit packet ID/dup/qos flags, sending session-present CONNACK, half-closing writes, fully closing a session and ceasing to read it, and bounded health/join/EOF reporting. Keep every socket operation bounded; add no wall-clock synchronization sleeps.
2. In the `consumer.rs` test module, add a helper that constructs a zero-delay `NetworkRetryPolicy` with `enabled: true`, zero initial and maximum delay, and zero jitter. Extend the cfg(test) loop launcher to accept that policy and a caller-owned held pipeline mode that forwards each `ExchangeEnvelope` and its reply sender to the test rather than auto-replying, while preserving current tests' default behavior.
3. Add the recovery test: session zero reads CONNECT then closes without CONNACK and signals offline observation; session one accepts CONNECT but waits on a recovery gate before sending CONNACK and SUBACK. Start the loop with zero-delay retry, manual QoS 1, and `clean_session=false`. Await offline observation, assert zero pipeline deliveries, open the gate, and assert delivery, PUBACK `[1]`, bounded cancel/join `Ok(())`, clean broker EOF, and broker health `Ok(())`.
4. Add the held-route disconnect test: session zero sends CONNACK, SUBACK, and packet 1, then half-closes its write side after dispatch while continuing to read and record PUBACKs through EOF. The pipeline replies `Err(CamelError::ProcessorError("held-route-failure"))` only after the half-close is observed. Assert the loop returns that error, no PUBACK was recorded through broker script completion, and the broker ends cleanly. The test doc comment must state that the client is blocked in route processing and does not detect the disconnect; this covers route-error cleanup without an ACK.
5. Add the persistent-session replay test: use a fixed client ID and `clean_session=false`. Session zero sends CONNACK without session present, SUBACK, and PUBLISH packet 1 with `dup=false`; it records no PUBACK and closes after dispatch. Complete held route one with `Ok` only after session zero is closed. Session one asserts the same client ID, sends session-present CONNACK and PUBLISH packet 1 with `dup=true`, and complete route two with `Ok`. Assert no SUBSCRIBE on session one, session-zero PUBACK records empty, session-one PUBACK `[1]` exactly once after route two succeeds, and both exchanges carry `CamelMqttPacketId` `"1"` with `CamelMqttDuplicate` `"false"` then `"true"`. Include a test comment that the client library drops queued PUBACK requests across reconnect, so the late first-route ACK cannot replay on session one.

**Tests:**
- `consumer_recovers_after_startup_broker_unavailable`: session zero rejected before CONNACK, session-one response gated -> observe zero deliveries, release gate -> one delivery, PUBACK `[1]`, clean cancel/join and health. Command: `cargo test -p camel-component-mqtt consumer_recovers_after_startup_broker_unavailable`. Expected before implementation: compilation fails because the session helper/zero-delay helper do not exist; after implementation: one test passes.
- `held_pipeline_disconnect_returns_route_error_without_puback`: dispatch packet 1, half-close session writes, release held route with `"held-route-failure"` -> loop returns matching `ProcessorError`, PUBACK records empty, broker completes cleanly. Command: `cargo test -p camel-component-mqtt held_pipeline_disconnect_returns_route_error_without_puback`. Expected before implementation: compilation fails because the session helper does not exist; after implementation: one test passes.
- `persistent_session_redelivers_after_connection_loss`: same client ID, session-present DUP replay after closed session zero -> no resubscribe, duplicate/packet-ID headers, empty session-zero PUBACK record, session-one `[1]` once after second successful route. Command: `cargo test -p camel-component-mqtt persistent_session_redelivers_after_connection_loss`. Expected before implementation: compilation fails because the session helper/zero-delay helper do not exist; after implementation: one test passes.

**Acceptance:**
- `cargo test -p camel-component-mqtt` exits 0 and retains all existing tests.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-mqtt --all-features --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-test-sleep`, `cargo xtask lint-unbounded-wait`, and `cargo xtask lint-unwrap` exit 0.
- No production code changes in `test_broker.rs` (it is cfg(test)) or outside cfg(test) modules in `consumer.rs`; no sleeps introduced as synchronization.

- [x] 1.1

### Task 1.2: Add gated MQTT producer shutdown and repeated-burst acceptance tests

**Files:**
- `crates/components/camel-mqtt/src/test_broker.rs` (modified)
- `crates/components/camel-mqtt/src/producer.rs` (modified)

**Steps:**
1. In `test_broker.rs`, add cloneable `AckGate` backed by a bounded-permit async semaphore, with `new()` and `allow(count: usize)`. Add `ProducerScript::AckQos1Gated { gate: AckGate }`. For `AckQos1Gated` only, split the accepted stream into read and write halves: the reader decodes and records every PUBLISH and forwards each QoS 1 packet ID over a channel to a writer task; the writer awaits one gate permit, bounded by the existing inner timeout, then writes the PUBACK. The reader forwards PINGREQ as a separate non-gated command so the writer answers PINGRESP without a gate permit. This keeps the reader draining publishes while acknowledgements are gated. Keep existing producer scripts and broker methods unchanged.
2. Add `last_owner_drop_fails_pending_confirmed_publishes`: use `ProducerScript::WithholdPubAck`, confirmed producer with a long acknowledgement deadline, build four `Service::call` futures while retaining no producer clones, await broker observation of four publishes, then drop the only producer. Assert each future resolves within the test timeout with exactly `CamelError::ProcessorError("mqtt producer: publish not confirmed: event loop dropped notice sender")`, and broker publish count stays four.
3. Add `repeated_bursts_restore_admission`: use `AckQos1Gated` and confirmed publishes with `publish_ack_timeout_ms` set to `30_000`. For each of three waves spawn 20 calls with unique topics. With the gate closed, wait for exactly 16 additional broker-observed publishes, assert zero available permits and that no wave task has finished. Call `allow(16)`, wait until all 20 of the wave's publishes are observed, call `allow(4)`, await all tasks successful, assert 16 available permits, and assert cumulative distinct topic sets are 20, 40, and 60. Finally call a confirmed witness with gate permit allowed and assert success and 61 publishes. Use bounded waits, never sleeps.

**Tests:**
- `last_owner_drop_fails_pending_confirmed_publishes`: four broker-observed pending confirmed calls, last driver owner dropped -> all four exact driver-drop errors, none successful, four publishes observed. Command: `cargo test -p camel-component-mqtt last_owner_drop_fails_pending_confirmed_publishes`. Expected before implementation: compilation fails because `AckGate` and shutdown test are absent; after implementation: one test passes.
- `repeated_bursts_restore_admission`: three waves of 20 confirmed calls under gated acknowledgements -> each wave reaches 16 admitted/four blocked, then all success and permits restored to 16; witness is publish 61. Command: `cargo test -p camel-component-mqtt repeated_bursts_restore_admission`. Expected before implementation: compilation fails because `AckGate`/gated script and wave test are absent; after implementation: one test passes.

**Acceptance:**
- `cargo test -p camel-component-mqtt` exits 0 with the two new tests present.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-mqtt --all-features --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-test-sleep`, `cargo xtask lint-unbounded-wait`, and `cargo xtask lint-unwrap` exit 0.
- No production behavior changes; broker additions are cfg(test), producer additions are cfg(test); no wall-clock sleep synchronization.

- [x] 1.2

## camel-component-rabbitmq

### Task 2.1: Add local RabbitMQ outcome-signal acceptance tests

**Files:**
- `crates/components/camel-rabbitmq/src/producer/tests.rs` (modified)
- `crates/components/camel-rabbitmq/src/consumer/tests.rs` (modified)

**Steps:**
1. In producer tests add `disconnected_publish_records_single_failure_outcome` using `start_paused=true`, the existing pending connection manager helper, a recording observability, parsed endpoint config, and one `Service::call` on a fresh producer. Assert `Err`, exactly one operation tuple `("rabbitmq", "publish", "failure")`, and exactly one error tuple `("rabbitmq", "e:rabbitmq:publish")`. Do not modify production publish code.
2. In consumer tests add a local failing `DeliveryAcker` fake whose ack and nack return a `CamelError::ProcessorError` while counting attempted calls. Add `consume_outcome_tracks_applied_dispositions_only` using one shared `RecordingRuntimeObservability::new(true)`, the existing test manager (generation 0), and `run_loop` over finite streams. Drive four single-delivery runs with route replies: matching-generation success -> ACK applied; matching-generation failure -> NACK applied; stale generation `u64::MAX` success -> no disposition; matching generation with failing acker -> no outcome. Reply through the dispatched exchange's reply channel and await each bounded loop join.
3. Assert the recording observability operations are exactly `("rabbitmq", "consume", "success")` then `("rabbitmq", "consume", "failure")`, errors are exactly `("rabbitmq", "e:rabbitmq:consume")`, matching `RecordingAcker` counters show one ACK and one NACK, stale `RecordingAcker` counters stay zero, and the failing acker recorded one attempted disposition without emitting another outcome.

**Tests:**
- `disconnected_publish_records_single_failure_outcome`: paused-time disconnected publisher call -> error, one failure operation, one publish error. Command: `cargo test -p camel-component-rabbitmq --lib disconnected_publish_records_single_failure_outcome`. Expected before implementation: compilation fails because the new test is absent; after implementation: one test passes.
- `consume_outcome_tracks_applied_dispositions_only`: matching success/failure plus stale plus acker-error finite runs -> exactly one consume success, one consume failure, one consume error, and only applied ACK/NACK counts. Command: `cargo test -p camel-component-rabbitmq --lib consume_outcome_tracks_applied_dispositions_only`. Expected before implementation: compilation fails because the failing acker and new test are absent; after implementation: one test passes.

**Acceptance:**
- `cargo test -p camel-component-rabbitmq --lib` exits 0.
- `cargo test -p camel-component-rabbitmq --no-run` exits 0 so all existing integration targets still compile.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-rabbitmq --all-features --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-test-sleep`, `cargo xtask lint-unbounded-wait`, and `cargo xtask lint-unwrap` exit 0, or a finding is proven pre-existing on baseline and left unchanged.
- `bash scripts/gates-local.sh` exits 0 with RabbitMQ Docker-gated rows explicitly declared CI-deferred/not run in CI.
- `openspec validate delivery-acceptance-matrix --type change --json` passes.
- Only test modules change; no production metrics or behavior are added; live broker tests remain deferred and are not claimed as executed.

- [x] 2.1
