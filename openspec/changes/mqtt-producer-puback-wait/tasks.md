# Tasks: mqtt-producer-puback-wait

Single-phase change (per blessed design.md — no `## Phase N` groupings).
All work is inside `crates/components/camel-mqtt`. Blessed contract: option
`confirmPublish` (default false), `publishAckTimeoutMs` (default 30000,
> 0 validated), one shared deadline anchored at `Service::call` entry covering
permit acquisition + channel admission + confirmation, `notice.wait_async()`
with variant match against the resolved QoS, error type
`CamelError::ProcessorError`, delivery after failure is unknown, no
route-level retry, no connection close on failure. Every test await is
bounded by `tokio::time::timeout` (ruling task note; also satisfies
`lint-unbounded-wait`/`lint-test-sleep`).

## camel-component-mqtt

### Task 1.1: Config fields, strict URI params, validation, metadata catalog registration

**Files:**
- `crates/components/camel-mqtt/src/config.rs` (modified)
- `crates/components/camel-mqtt/src/uri.rs` (modified)
- `crates/components/camel-mqtt/src/metadata.rs` (modified)

**Steps:**
1. In `config.rs`, add to `MqttEndpointConfig`: `pub confirm_publish: bool` and
   `pub publish_ack_timeout_ms: u64` (field order: after `retain`). Extend
   `impl Default` with `confirm_publish: false, publish_ack_timeout_ms: 30_000`.
2. Extend `MqttEndpointConfig::validate()` with: if `self.publish_ack_timeout_ms == 0`
   return `Err(CamelError::Config("mqtt: publishAckTimeoutMs must be greater than 0".into()))`.
3. In `uri.rs`, parse `confirmPublish` STRICTLY after the existing `retain` parse:
   `Some("true")` → `true`, `Some("false")` → `false`, `Some(v)` →
   `Err(CamelError::Config(format!("mqtt: invalid confirmPublish={v}")))`, `None` → `false`.
   Parse `publishAckTimeoutMs` STRICTLY:
   `Some(v)` → `v.parse::<u64>().map_err(|_| CamelError::Config(format!("mqtt: invalid publishAckTimeoutMs={v}")))?`,
   `None` → `30_000`. Thread both into the `MqttEndpointConfig` construction.
4. In `metadata.rs`, add two `#[uri_param]` fields to `MqttMetadataDescriptor`:
   `#[uri_param(name = "confirmPublish", default = "false")] pub _confirm_publish: bool`
   and `#[uri_param(name = "publishAckTimeoutMs", default = "30000")] pub _publish_ack_timeout_ms: u64`.
5. In `metadata.rs` tests, extend `mqtt_metadata_uri_options_parity`: add
   `"confirmPublish"` and `"publishAckTimeoutMs"` to `expected`; add assertions that
   `confirmPublish.default_value == Some("false")` and
   `publishAckTimeoutMs.default_value == Some("30000")` (same lookup pattern as the
   existing `qos` assertion).

**Tests:**
- `endpoint_config_rejects_zero_publish_ack_timeout`: default `MqttEndpointConfig` with
  `broker_name="primary"`, `publish_ack_timeout_ms=0` → `validate()` →
  `Err` whose message contains `publishAckTimeoutMs must be greater than 0`.
  Command: `cargo test -p camel-component-mqtt endpoint_config_rejects_zero_publish_ack_timeout`. Expected: pass (fails before step 2 — field does not exist).
- `endpoint_config_defaults_fire_and_forget`: `MqttEndpointConfig::default()` with
  `broker_name` set to `"primary"` (validation requires a nonempty broker name) →
  `confirm_publish == false`, `publish_ack_timeout_ms == 30_000`, `validate()` is `Ok`.
  Command: `cargo test -p camel-component-mqtt endpoint_config_defaults_fire_and_forget`. Expected: pass.
- `parse_confirm_publish_true_false_and_rejects_other`: `parse_mqtt_uri("mqtt://local/out?confirmPublish=true")`
  → `confirm_publish == true`; `...?confirmPublish=false` → `false`;
  `...?confirmPublish=maybe` → `Err` containing `invalid confirmPublish`.
  Command: `cargo test -p camel-component-mqtt parse_confirm_publish`. Expected: pass.
- `parse_publish_ack_timeout_ms_strict`: `...?publishAckTimeoutMs=250` → `publish_ack_timeout_ms == 250`;
  no param → `30_000`; `...?publishAckTimeoutMs=abc` → `Err` containing `invalid publishAckTimeoutMs`.
  Command: `cargo test -p camel-component-mqtt parse_publish_ack_timeout_ms_strict`. Expected: pass.
- `parse_combined_confirm_uri_matches_spec_given`: `parse_mqtt_uri("mqtt://broker/out?confirmPublish=true&publishAckTimeoutMs=250")` (the frozen spec scenario URI)
  → `confirm_publish == true` AND `publish_ack_timeout_ms == 250` in ONE parse
  (the delta-spec scenario's exact combined URI).
  Command: `cargo test -p camel-component-mqtt parse_combined_confirm_uri_matches_spec_given`. Expected: pass.
- `mqtt_metadata_uri_options_parity` (extended): descriptor uri_options names match the
  extended expected list; both new defaults assert as above.
  Command: `cargo test -p camel-component-mqtt mqtt_metadata_uri_options_parity`. Expected: pass (fails before step 4/5).

**Acceptance:**
- `cargo test -p camel-component-mqtt` passes (62 pre-existing + new tests).
- `cargo clippy -p camel-component-mqtt --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo xtask lint-unwrap` exits 0 (no new `unwrap()` outside tests).

- [x] 1.1

### Task 1.2: Fake-broker producer harness (`test_broker.rs` producer script mode)

**Files:**
- `crates/components/camel-mqtt/src/test_broker.rs` (modified)

**Steps:**
1. Add `pub(crate) struct ReceivedPublish { pub topic: String, pub pkid: Option<u16>, pub qos: QoS }`
   (derive `Debug, Clone, PartialEq, Eq`).
2. Add `pub(crate) enum ProducerScript` with variants:
   - `AckQos1` — CONNACK; PUBACK echoing each QoS 1 PUBLISH's pkid; ignore PUBREL/others.
   - `CompleteQos2` — PUBREC(pkid) on each QoS 2 PUBLISH; PUBCOMP(pkid) on each PUBREL.
   - `WithholdPubAck` — CONNACK; never ack any publish.
   - `PubRecNoPubComp` — PUBREC(pkid) on QoS 2 PUBLISH; never send PUBCOMP (even after PUBREL); RECORD each received PUBREL pkid.
   - `PubAckForQos2` — respond PUBACK(pkid) to a QoS 2 PUBLISH (the mismatch fixture:
     "PUBACK for a QoS 2 publish").
   - `WithholdConnack` — read CONNECT; never respond.
   - `DropThenAck { drop_after: u16 }` — first accepted connection: CONNACK, record
     publishes, close the socket (no acks) once `drop_after` publishes have been
     received; every subsequent connection behaves like `AckQos1` (fresh-session
     reconnect path for the SessionReset fixture).
3. Add `pub(crate) struct ProducerBroker` wrapping an `Arc<TcpListener>` bound
   listener + shared `Arc<Mutex<Vec<ReceivedPublish>>>` + shared
   `Arc<Mutex<Vec<u16>>>` received-PUBREL record + `Arc<AtomicU16>` connection
   counter, with:
   `pub(crate) async fn bind() -> Self` (reuse the existing bind pattern),
   `pub(crate) fn addr(&self) -> SocketAddr`,
   `pub(crate) fn received_publishes(&self) -> Vec<ReceivedPublish>`,
   `pub(crate) fn received_pubrels(&self) -> Vec<u16>`,
   `pub(crate) fn serve(&self, script: ProducerScript) -> JoinHandle<Result<(), String>>`
   running an ACCEPT LOOP on the `Arc` listener: each accepted connection is
   handled by a per-connection task OWNED BY A `JoinSet` local to the serve task
   (when the serve `JoinHandle` is aborted, the serve task is dropped and its
   `JoinSet` aborts all child connection tasks); the connection counter
   distinguishes first vs subsequent connections for `DropThenAck`; every decoded
   `Packet::Publish` is recorded into the shared vec BEFORE any scripted response
   is written, and every `Packet::PubRel` is recorded by the `PubRecNoPubComp`
   script. The loop keeps accepting until the serve handle is aborted. All reads
   and writes bounded (reuse `write_bounded` / the `INNER_TIMEOUT` pattern; reads
   use an inner timeout so no task outlives the test). Do NOT modify the
   existing consumer-facing `FakeMqttBroker` API or its two smoke tests.
4. Add ONE bounded handshake helper used by ALL raw harness tests EXCEPT
   `producer_harness_withhold_connack_silent` (`connect_client` only opens TCP):
   `async fn connect_and_connack(stream: &mut TcpStream, client_id: &str)` —
   writes CONNECT, then bounded-reads, decodes, and VALIDATES
   `Packet::ConnAck(_)` (panic on any other first packet or on timeout).
5. Packet construction: reuse `rumqttc::mqttbytes::v4` types
   (`PubAck::new(pkid)`, `PubRec::new(pkid)`, `PubComp::new(pkid)`,
   `PubRel::new(pkid)`); encode via `.write(&mut buf)` like the existing helpers.

**Tests:**
- `producer_harness_ackqos1_echoes_pkid`: `ProducerBroker::bind()` + `serve(AckQos1)` →
  raw client opens TCP (`connect_client`), then `connect_and_connack` (CONNECT +
  validated CONNACK), then QoS 1 PUBLISH
  (topic `p/t`, pkid 7) → `tokio::time::timeout(TEST_TIMEOUT, read PUBACK)` reads
  PUBACK pkid 7 → `received_publishes()` == one entry
  (`topic == "p/t"`, `pkid == Some(7)`, `qos == QoS::AtLeastOnce`).
  Command: `cargo test -p camel-component-mqtt producer_harness_ackqos1_echoes_pkid`. Expected: pass.
- `producer_harness_puback_for_qos2_fixture`: `serve(PubAckForQos2)` →
  `connect_and_connack` → client sends QoS 2 PUBLISH pkid 3 → bounded read reads
  PUBACK pkid 3 → recorded publish has `qos == QoS::ExactlyOnce`.
  Command: `cargo test -p camel-component-mqtt producer_harness_puback_for_qos2_fixture`. Expected: pass.
- `producer_harness_completeqos2_pubrec_then_pubcomp`: `serve(CompleteQos2)` →
  `connect_and_connack` → QoS 2 PUBLISH pkid 5 → read PUBREC 5 → send PUBREL 5 →
  read PUBCOMP 5.
  Command: `cargo test -p camel-component-mqtt producer_harness_completeqos2_pubrec_then_pubcomp`. Expected: pass.
- `producer_harness_withhold_connack_silent`: `serve(WithholdConnack)` → client sends
  CONNECT → `tokio::time::timeout(300ms, read)` elapses with no bytes read
  (assert the timeout error path, not a panic).
  Command: `cargo test -p camel-component-mqtt producer_harness_withhold_connack_silent`. Expected: pass.
- `producer_harness_withhold_puback_silent`: `serve(WithholdPubAck)` → client sends
  CONNECT → bounded read DECODES AND VALIDATES `Packet::ConnAck(_)` FIRST → sends
  QoS 1 PUBLISH pkid 9 → `tokio::time::timeout(300ms, read)` elapses with NO
  further bytes (no PUBACK) → `received_publishes()` has the pkid-9 entry.
  Command: `cargo test -p camel-component-mqtt producer_harness_withhold_puback_silent`. Expected: pass.
- `producer_harness_pubrecnopubcomp_records_pubrel`: `serve(PubRecNoPubComp)` →
  `connect_and_connack` → QoS 2 PUBLISH pkid 4 → read PUBREC 4 → send PUBREL 4 →
  `received_pubrels() == vec![4]` (bounded poll) and no PUBCOMP arrives within a
  300ms bounded read.
  Command: `cargo test -p camel-component-mqtt producer_harness_pubrecnopubcomp_records_pubrel`. Expected: pass.
- `producer_harness_drop_then_ack_serves_reconnect`: `serve(DropThenAck { drop_after: 1 })` →
  connection 1: CONNECT → bounded read decodes AND validates `Packet::ConnAck(_)` →
  QoS 1 PUBLISH pkid 1 → bounded read hits EOF (0 bytes) → reconnect → CONNECT →
  bounded read validates CONNACK → QoS 1 PUBLISH pkid 1 → read PUBACK pkid 1 →
  `received_publishes()` has exactly 2 entries.
  Command: `cargo test -p camel-component-mqtt producer_harness_drop_then_ack_serves_reconnect`. Expected: pass.

**Acceptance:**
- `cargo test -p camel-component-mqtt` passes.
- `cargo xtask lint-unbounded-wait` exits 0 (all test awaits wrapped in
  `tokio::time::timeout`; poll loops use `yield_now` only).
- `cargo xtask lint-test-sleep` exits 0 (no `sleep` calls introduced).
- `cargo clippy -p camel-component-mqtt --all-targets -- -D warnings` exits 0; `cargo fmt --check --all` exits 0.

- [x] 1.2

### Task 1.3: Producer confirmed-publish path (deadline + wait_async + variant match)

**Files:**
- `crates/components/camel-mqtt/src/producer.rs` (modified)

**Steps:**
1. Add imports: `std::time::Duration`, `tokio::time::{Instant, timeout_at}`,
   `rumqttc::{PublishNoticeError, PublishResult}`.
2. Add private pure helper (unit-testable, no async):
   `fn assess_confirmation(now: Instant, deadline: Instant, result: Result<PublishResult, PublishNoticeError>, qos: QoS, topic: &str, publish_ack_timeout_ms: u64) -> Result<(), CamelError>`:
   - FIRST: `if now >= deadline` → `Err` timeout error (below), whatever the
     inner result is (ready success AND ready error both land here).
   - `Ok(PublishResult::Qos1(_))` with `qos == QoS::AtLeastOnce` → `Ok(())`.
   - `Ok(PublishResult::Qos2Completed(_))` with `qos == QoS::ExactlyOnce` → `Ok(())`.
   - any other `Ok(got)` pairing → `Err(CamelError::ProcessorError(format!(
     "mqtt producer: publish not confirmed: broker returned {got:?} for QoS {n} publish (topic '{topic}')")))`
     where `n` is 1 for `AtLeastOnce`, 2 for `ExactlyOnce`.
   - `Err(e)` → `Err(CamelError::ProcessorError(format!("mqtt producer: publish not confirmed: {e}")))`.
   Timeout error string (exact): `format!("mqtt producer: publish not confirmed within {publish_ack_timeout_ms}ms: no PUBACK/PUBCOMP from broker (topic '{topic}')")`.
3. Restructure `Service<Exchange>::call` — DISPATCH IN ORDER (no circularity):
   first branch on `config.confirm_publish` only. The LEGACY branch
   (`confirm_publish == false`) keeps the existing body unchanged in order
   (permit acquire → topic/qos/retain/payload resolution → `client.publish`) —
   fallible legacy validation stays BEHIND permit acquisition.
   The OPT-IN branch (`confirm_publish == true`) — capture the clock FIRST, then
   classify QoS:
   - FIRST statement of the branch: `let started = Instant::now();` and
     `let deadline = started + Duration::from_millis(config.publish_ack_timeout_ms);`
     (synchronously inside `call()`, BEFORE the boxed future is created — no await
     between call entry and the deadline computation; task-scheduling delay cannot
     extend the bound);
   - then resolve topic (validate wildcards), QoS (header or default), retain,
     payload, size — pure checks with NO await;
   - CLASSIFY QoS: `AtMostOnce` → plain fire-and-forget publish for this exchange
     (acquire the permit plainly — no deadline phases — then `client.publish`;
     QoS 0 never waits); `AtLeastOnce`/`ExactlyOnce` → the deadline-bounded
     confirmation path below.
   - the boxed future then performs ONLY the awaited phases, each with an
     explicit expiry check BEFORE interpreting the phase result or entering the
     next phase:
     permit: `timeout_at(deadline, semaphore.acquire()).await` → on `Elapsed` →
     timeout error string (no permit was acquired); on OUTER `Ok(inner)` → check
     expiry FIRST — `if Instant::now() >= deadline { return timeout error; }` —
     BEFORE matching the inner result (a late permit, a late acquire error, any
     late result is the bounded-wait failure), then interpret `inner`
     (`Ok(permit)` → proceed holding it; `Err(AcquireError)` → map to
     `ProcessorError`);
   - admission: `timeout_at(deadline, client.publish_tracked(topic.as_str(), payload, PublishOptions::new(qos).retain(retain))).await`
     (`topic.as_str()` — the tracked publish consumes a `&str`; `topic` stays
     owned for the error strings) → on `Elapsed` → timeout error (the send may
     still have completed concurrently — delivery unknown, documented); on
     OUTER `Ok(inner)` → the same expiry-FIRST check (drop the notice on expiry —
     the publish may still be admitted), THEN interpret `inner`:
     `Err(ClientError)` → map via the existing `ProcessorError(e.to_string())`
     shape; `Ok(notice)` → proceed;
   - confirmation: `timeout_at(deadline, notice.wait_async()).await` → on `Elapsed`
     → timeout error; on `Ok(inner)` →
     `assess_confirmation(Instant::now(), deadline, inner, qos, &topic, config.publish_ack_timeout_ms)?`
     (the helper is deadline-FIRST: expiry returns the bounded-wait error whatever
     the inner result was — ready success and ready error both; only before the
     deadline does it interpret the variant or the notice error);
   - return `Ok(exchange)`.
4. Keep the permit held across the whole confirmed wait (`let _permit` in scope
   until the future completes); release is implicit on drop for the error paths.
 5. Add `#[cfg(test)]` accessors on `MqttProducer` (test-only staging evidence
    for Task 1.5; not part of the public API):
    `fn available_permits(&self) -> usize { self.semaphore.available_permits() }`
    and
    `fn probe_channel_full(&self, topic: &str) -> Result<(), rumqttc::ClientError> { self.client.try_publish(topic, "", PublishOptions::new(QoS::AtMostOnce)) }`
    (`AsyncClient::try_publish` — client.rs:995 — returns
    `Err(ClientError::RequestChannelFull(_))` when the bounded request channel is
    full; on the saturated-offline path the probe never enqueues because the test
    asserts the Err; `rumqttc::ClientError` is exported from the crate root).

**Tests:**
- `assess_confirmation_rejects_everything_after_deadline`: `now == deadline` (and one
  case `now > deadline`) with `Ok(PublishResult::Qos1(PubAck::new(1)))` AND with
  `Err(PublishNoticeError::SessionReset)` → both return `Err` containing
  `publish not confirmed within` (deadline-first: inner result never inspected).
  Command: `cargo test -p camel-component-mqtt assess_confirmation_rejects_everything_after_deadline`. Expected: pass (fails before step 2 — helper missing).
- `assess_confirmation_accepts_matching_variant_before_deadline`: `now < deadline`:
  (`AtLeastOnce`, `Ok(Qos1(PubAck::new(1)))`) → `Ok(())`; (`ExactlyOnce`,
  `Ok(Qos2Completed(PubComp::new(1)))`) → `Ok(())` (verify `PubComp::new` constructor
  name in the registry source; adapt if it is `from(pkid)`).
  Command: `cargo test -p camel-component-mqtt assess_confirmation_accepts_matching_variant_before_deadline`. Expected: pass.
- `assess_confirmation_rejects_mismatched_variant`: (`ExactlyOnce`,
  `Ok(Qos1(PubAck::new(1)))`) → `Err` containing `broker returned` and
  `for QoS 2 publish`; (`AtLeastOnce`, `Ok(Qos2Completed(PubComp::new(1)))`) →
  `Err` containing `for QoS 1 publish`; (`AtLeastOnce`, `Ok(Qos0Flushed)`) →
  `Err` containing `broker returned`.
  Command: `cargo test -p camel-component-mqtt assess_confirmation_rejects_mismatched_variant`. Expected: pass.
- `assess_confirmation_maps_notice_error_before_deadline`: `now < deadline` with
  `Err(PublishNoticeError::SessionReset)` → `Err` containing
  `publish not confirmed: `; with `Err(PublishNoticeError::Recv)` → same prefix.
  Command: `cargo test -p camel-component-mqtt assess_confirmation_maps_notice_error_before_deadline`. Expected: pass.
- `confirmed_branch_uses_tracked_publish_only_for_qos1_2` (compile-level check folded
  into the behavior tests of Task 1.4; no separate unit test needed here).

**Acceptance:**
- `cargo test -p camel-component-mqtt` passes.
- `cargo clippy -p camel-component-mqtt --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0; `cargo xtask lint-unwrap` exits 0.
- No `wait_completion_async` anywhere in `crates/components/camel-mqtt/src/` (grep).

- [x] 1.3

### Task 1.4: Producer confirmation behavior tests (blessed scenarios, harness-driven)

**Files:**
- `crates/components/camel-mqtt/src/producer.rs` (modified — `#[cfg(test)] mod tests` only)

**Steps:**
1. Add test fixtures in the tests module:
   - `async fn make_producer(broker_addr: SocketAddr, confirm_publish: bool, publish_ack_timeout_ms: u64) -> MqttProducer`:
     builds `MqttEndpointConfig { broker_name: "b".into(), publish_topic: None,
     confirm_publish, publish_ack_timeout_ms, ..Default::default() }` (qos default
     `AtLeastOnce`), builds `MqttBrokerConfig { url: format!("mqtt://{broker_addr}"),
     username: None, password: None, tls_ca_cert: None }` (NO struct-update base —
     `MqttBrokerConfig` has no `Default`), and calls
     `MqttProducer::new(cfg, broker, "mqtt://b", "camel", None, NetworkRetryPolicy::default())`
     — config and broker are taken BY VALUE (mirrors lib.rs's `.clone()` call site)
     — and `.expect("producer construction")` UNWRAPS the returned `Result`
     (`MqttProducer::new` returns `Result<Self, CamelError>`, producer.rs:88-95).
     The broker MUST be bound and served before this call (producer's driver starts
     connecting immediately).
   - `fn exchange_for(topic: &str, qos: Option<&str>) -> Exchange`:
     `Exchange::new(Message::new("payload"))` +
     `ex.input.set_header(CAMEL_MQTT_TOPIC.to_string(), Value::String(topic.into()))`
     + optional `CAMEL_MQTT_QOS` header (mirror the bench usage of `set_header`).
2. Add behavior tests (EVERY await wrapped in `tokio::time::timeout(TEST_TIMEOUT, the_awaited_future)`
   where `TEST_TIMEOUT = 10s`; pinned error assertions PATTERN-MATCH
   `CamelError::ProcessorError(message)` and compare the FULL inner `message`
   string (`err.to_string()` is NOT used — its Display prefixes `Processor error: `;
   camel-api/src/error.rs:314-315):
   - `confirmed_qos1_publish_succeeds_after_puback`: `serve(AckQos1)`, producer
     (confirm=true, 2000ms) → `call(exchange_for("p/t", Some("1")))` → `Ok`;
     broker `received_publishes()` has exactly 1 entry with `pkid == Some(_)`.
   - `confirmed_qos1_withheld_puback_times_out`: `serve(WithholdPubAck)`,
     producer (confirm=true, 300ms) →
     `tokio::time::timeout(800ms, call(exchange_for("p/t", Some("1"))))` (outer
     bound = configured 300ms PLUS a stated 500ms scheduling margin) → `Err`
     pattern-matching `CamelError::ProcessorError(message)` with
     `message == "mqtt producer: publish not confirmed within 300ms: no PUBACK/PUBCOMP from broker (topic 'p/t')"`
     → AFTER the failure, assert the broker OBSERVED the QoS 1 PUBLISH
     (`received_publishes()` has exactly one entry, topic `p/t`,
     `qos == QoS::AtLeastOnce`) — the publish was admitted and sent; only the
     confirmation was missing.
   - `confirmed_qos2_succeeds_only_after_pubcomp`: `serve(CompleteQos2)`, producer
     (confirm=true, 2000ms), qos header "2" → `Ok`; recorded publish
     `qos == QoS::ExactlyOnce`.
   - `confirmed_qos2_withheld_pubcomp_times_out`: `serve(PubRecNoPubComp)`, producer
     (confirm=true, 300ms), qos "2", topic `p/t` →
     `tokio::time::timeout(800ms, call(exchange_for("p/t", Some("2"))))` (300ms + stated 500ms margin) →
     bounded poll asserts `received_pubrels()` contains the publish's pkid
     (proving the client completed the PUBREC→PUBREL stage and waits only on
     PUBCOMP) and `received_publishes()` has the broker-observed QoS 2 publish →
     `Err` pattern-matching `CamelError::ProcessorError(message)` with
     `message == "mqtt producer: publish not confirmed within 300ms: no PUBACK/PUBCOMP from broker (topic 'p/t')"`.
   - `qos2_publish_answered_with_puback_is_not_success`: `serve(PubAckForQos2)`,
     producer (confirm=true, 2000ms), qos "2", topic `p/t` → `Err`
     pattern-matching `CamelError::ProcessorError(message)` where `message`
     STARTS WITH `mqtt producer: publish not confirmed: broker returned Qos1(`
     and ENDS WITH ` for QoS 2 publish (topic 'p/t')` — never `Ok` (ruling F1
     fixture: harness script mode "PUBACK for a QoS 2 publish"). The middle
     segment is the third-party `PublishResult::Qos1(PubAck)` Debug rendering
     (pkid is deterministic — first publish of the session — but the Debug field
     layout belongs to rumqttc), so the pinned contract is the prefix, the QoS
     clause, and the topic; this two-segment equality IS the full pinned
     message contract for this test.
   - `qos0_publish_does_not_wait_even_with_confirm_on`: `serve(WithholdConnack)`,
     producer (confirm=true, 300ms), qos "0" → `Ok` (legacy path, enqueue only;
     no ack wait; bounded by outer `TEST_TIMEOUT`).
   - `legacy_fire_and_forget_returns_without_confirmation`: `serve(WithholdPubAck)`,
     producer (confirm=false, 300ms), qos "1" → `Ok` (enqueue only).
   - `confirmed_future_first_polled_after_deadline_returns_ready_err`: producer
     (confirm=true, 100ms) against `serve(WithholdPubAck)`; obtain the call future
     WITHOUT polling it (`let mut fut = Box::pin(producer.call(exchange_for("late/t", Some("1"))))`),
     then `tokio::time::sleep_until(tokio::time::Instant::now() + 150ms).await`
     (`sleep_until` is NOT a `lint-test-sleep` target), then ONE manual poll —
     `fut.as_mut().poll(&mut Context::from_waker(Waker::noop()))` — MUST return
     `Poll::Ready(Err(_))` IMMEDIATELY (the clock started at `call` entry, so the
     deadline is already expired on first poll; a poll-started clock would return
     `Pending` here and only time out ~100ms later); the error pattern-matches
     `CamelError::ProcessorError(message)` with the FULL inner message
     `message == "mqtt producer: publish not confirmed within 100ms: no PUBACK/PUBCOMP from broker (topic 'late/t')"`.
3. Each test owns its broker + producer; on drop, `MqttProducer`'s `DriverHandle`
   cancels the driver; abort the broker's serve handle via a bounded join
   (reuse the `join_bounded` pattern) so no task outlives the test.

**Tests:** (as listed in step 2 — these ARE the executable specs)
- Command: `cargo test -p camel-component-mqtt` (full crate run — libtest accepts
  only one filter argument, so no multi-filter command). Expected: all pass after
  Tasks 1.1-1.3; the new tests fail to compile before Task 1.3 (fields/helpers
  missing).

**Acceptance:**
- `cargo test -p camel-component-mqtt` passes; the 8 new behavior tests are present
  and green.
- `cargo clippy -p camel-component-mqtt --all-targets -- -D warnings` exits 0;
  `cargo fmt --check --all` exits 0.
- `cargo xtask lint-unbounded-wait` and `cargo xtask lint-test-sleep` exit 0.

- [x] 1.4

### Task 1.5: Concurrency, recovery, cancellation tests + crate gate sweep

**Files:**
- `crates/components/camel-mqtt/src/producer.rs` (modified — tests module only)
- `crates/components/camel-mqtt/src/test_broker.rs` (modified — tests + ONE new
  script variant `WithholdPubAckExcept` required by the cancellation fixture; keep
  all other variants from Task 1.2 untouched)

**Steps:**
1. Add ONE script variant to `ProducerScript` (MANDATORY for the cancellation
   fixture): `WithholdPubAckExcept { ack_topics: Vec<String> }` — PUBACK only
   publishes whose topic is in the list, withhold everything else.
2. Add the concurrency/recovery tests (every await bounded; poll-for-state loops
   use `tokio::task::yield_now` inside `tokio::time::timeout`; NEVER `sleep`;
   pinned error assertions PATTERN-MATCH `CamelError::ProcessorError(message)`
   and compare the full inner message (never `err.to_string()` — its Display
   prefixes `Processor error: `):
   - `burst_20_confirmed_publishes_all_succeed`: `serve(AckQos1)`, producer
     (confirm=true, 2000ms) → spawn 20 tasks each `call(exchange_for(format!("b/{i}"), Some("1")))`
     → await each handle inside `tokio::time::timeout(TEST_TIMEOUT, handle)` →
     all 20 `Ok`; `received_publishes().len() == 20`; pkids distinct.
     (20 > 16-permit cap: 4 callers queue on the semaphore and proceed as earlier
     publishes complete — no deadlock.)
   - `saturated_offline_two_waves_bound_admission`: `serve(WithholdConnack)`,
     producer (confirm=true, 400ms) → wave 1: spawn 16 confirmed qos-"1" calls →
     await each handle under `tokio::time::timeout(TEST_TIMEOUT, handle)` → each
     `Err` whose inner `ProcessorError` message is EXACTLY
     `mqtt producer: publish not confirmed within 400ms: no PUBACK/PUBCOMP from broker (topic 'w/{i}')`;
     BETWEEN WAVES (proof wave 1 filled the channel and released every permit):
     assert `producer.available_permits() == 16` AND
     `producer.probe_channel_full("probe/w")` is
     `Err(ClientError::RequestChannelFull(_))` (the channel still holds wave 1's
     16 requests — CONNACK withheld, nothing drained) → wave 2: spawn 16 confirmed
     qos-"1" calls → STAGE them until they hold all permits: bounded poll
     (`timeout` + `yield_now`) until `producer.available_permits() == 0` →
     await each handle with an outer bound of the configured 400ms PLUS a stated
     1600ms margin (`tokio::time::timeout(2000ms, handle)`) → each `Err` with the
     same exact per-topic string (topics `w2/{i}`) — wave 2 timed out blocked on
     channel admission (the deadline covers admission); `received_publishes()`
     is empty (nothing reached the wire with CONNACK withheld).
   - `qos0_staged_saturation_bounds_confirmed_call`: `serve(WithholdConnack)`,
     producer (confirm=true, 500ms) → stage 1: 16 legacy qos-"0" calls awaited
     SEQUENTIALLY, each under `tokio::time::timeout(TEST_TIMEOUT, call)`, each
     `Ok` — the ruling-mandated PROOF the first 16 legacy calls returned (they
     filled the channel and released their permits) BEFORE staging the blockers;
     stage 2: spawn 16 further legacy qos-"0" calls (they block on channel
     admission holding every permit); wait for EXPLICIT proof they hold ALL
     permits: bounded poll (`timeout` + `yield_now` loop) until
     `producer.available_permits() == 0` (Task 1.3's test accessor);
     stage 3: one confirmed qos-"1" call under `tokio::time::timeout(TEST_TIMEOUT, call)`
     → `Err` pattern-matching `CamelError::ProcessorError(message)` with
     `message == "mqtt producer: publish not confirmed within 500ms: no PUBACK/PUBCOMP from broker (topic 's/confirmed')"`
     while the stage-2 callers are still pending; then abort stage-2 handles and
     drop the producer. (The confirmed stage-3 exchange uses topic `s/confirmed`.)
   - `broker_drop_fails_pending_publishes_releases_permits`:
     `serve(DropThenAck { drop_after: 16 })`, producer (confirm=true, 3000ms) →
     STAGE all 16 confirmed qos-"1" calls in KNOWN order BEFORE the broker can
     drop: for i in 0..16, spawn the `d/{i}` call task, then bounded-poll
     (`timeout` + `yield_now` loop) until `received_publishes().len() == i + 1`
     (each publish is broker-observed before the next is submitted) → the broker
     drops the connection on the 16TH PUBLISH (all 16 observed in submission
     order) → await each of the 16 handles → each `Err` pattern-matching
     `CamelError::ProcessorError(message)` with the FULL inner message
     `message == "mqtt producer: publish not confirmed: message dropped due to session reset"`
     (distinct from any timeout string) → then one further call with topic
     `d/after` → `Ok`
     (permit was released) → reconnect-surface assert: the publishes observed AFTER
     the drop are EXACTLY one entry with topic `d/after` (nothing else re-sent);
     no-replay assert: across `received_publishes()`, NO topic appears more than
     once; FIFO assert: the observed topic order of the first 16 equals the
     submission order `d/0..d/15`.
   - `cancelled_publish_releases_permit_to_progressing_caller`:
     `serve(WithholdPubAckExcept { ack_topics: vec!["witness/unique".into()] })`,
     producer (confirm=true, 30_000ms — no holder deadline can expire during the
     test) → spawn 16 confirmed holders `h/{i}` → bounded poll until all 16 are
     admitted AND flushed (`received_publishes().len() == 16` — retained as the
     EMPTY-CHANNEL witness: the 16 requests were dequeued and written to the wire
     and now live in the pkid window, capacity 100, so the witness needs NO freed
     channel slot, only a freed permit) → create the witness WITHOUT spawning:
     `let mut witness = Box::pin(producer.call(exchange_for("witness/unique", Some("1"))))`
     → EXPLICITLY poll it to Pending: one
     `witness.as_mut().poll(&mut Context::from_waker(Waker::noop()))` (stable since
     Rust 1.85) asserting `Poll::Pending` (proof it is blocked on permit
     acquisition, not merely unpolled; all 16 permits held by the holders) →
     abort ONE holder handle (its confirmed future is dropped mid-wait; permit
     released — the SOLE permit-freeing event, since the broker acks nothing but
     the witness, which only arrives after the witness is admitted) →
     `tokio::time::timeout(TEST_TIMEOUT, witness.as_mut())` → `Ok` AND
     `received_publishes()` contains `witness/unique` (the broker observed and
     PUBACKed the uniquely identified publish) → every NON-ABORTED holder handle
     asserts `is_finished() == false` (iterate the held handles; 15 remain) →
     witness completed well before any 30s holder deadline → abort remaining
     holders, drop producer cleanly.
3. Record test counts: run `cargo test -p camel-component-mqtt` and note the total
   (baseline before this change: 62 lib + 4 integration = 66) in the task report.

**Tests:** (as listed in step 2)
- Command: `cargo test -p camel-component-mqtt` (full crate run), repeated 3 times
  consecutively. Expected: all pass, including the 5 new tests; zero flakiness
  across the 3 runs.

**Acceptance:**
- `cargo test -p camel-component-mqtt` passes 3 consecutive runs.
- `cargo build --workspace` exits 0.
- `cargo test --workspace --lib` exits 0.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` exits 0.
- `cargo clippy -p camel-component-mqtt --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo xtask lint-unbounded-wait` and `cargo xtask lint-test-sleep` exit 0.
- `openspec validate mqtt-producer-puback-wait --type change --json` exits 0 with
  `valid: true` (proposal acceptance criterion).
- Test-count delta recorded (before 66 → after N).

- [x] 1.5
