# Design: mqtt-completion-reconciliation

## Probe (verified at main `25f215210`)

### Verified code facts

- **Uniform operations facade.** `crates/camel-api/src/component_metrics.rs`
  (`ComponentMetrics::observe`) forwards a failure to the error family as
  `e:{component}:{operation}`. It records
  `camel_component_operations_total{component,operation,outcome}` only when
  `enabled && overrides.get(component).unwrap_or(components)` is true. The
  outcome label is `success` or `failure`.
- **MQTT producer emission.** `crates/components/camel-mqtt/src/producer.rs`
  (`record_publish`) calls
  `rt.component_metrics("mqtt").observe("publish", failed)`. It observes once
  per returned `Service::call` outcome: fire-and-forget, validation/config
  failure, and confirmed publish. One exception: on the confirmed path
  (`confirmPublish=true`), synchronous validation failure records
  `publish/failure` and `e:mqtt:publish` before the future is returned, so a
  caller that drops that returned ready-error future does not undo the
  observation. A pending future dropped before completion records no outcome.
  Tests: `producer_records_publish_success_fire_and_forget`,
  `producer_records_publish_success_confirmed`,
  `producer_records_publish_failure_on_validation_error`,
  `producer_records_publish_failure_on_confirmation_timeout`.
- **MQTT consumer emission.** `crates/components/camel-mqtt/src/consumer.rs`
  (`record_consume`) calls
  `runtime.component_metrics("mqtt").observe("consume", failed)` on the
  `ctx.send` / `ctx.send_and_wait` dispatch result. A dispatch where
  cancellation wins the biased select records no outcome. Tests:
  `consumer_records_consume_success_and_failure`,
  `consumer_records_consume_success_on_noack_dispatch`,
  `consumer_switch_off_suppresses_ops_but_keeps_error`.
- **Reconnect exhaustion.** `run_consumer_loop` checks
  `reconnect.should_retry(attempt + 1)`. When false it records
  `e:mqtt:reconnect-exhaustion`, calls `ctx.mark_failed`, and returns
  `CamelError::ProcessorError` with text
  `"mqtt consumer: reconnect attempts exhausted after {attempt} retries: {e}"`.
  Tests: `reconnect_exhaustion_fails_loop_and_marks_startup_failed`,
  `reconnect_exhaustion_after_ready_returns_err`. `attempt` resets on CONNACK.
- **Existing error labels.** `b-prime:mqtt:pipeline-failed`,
  `b-prime:mqtt:subscribe-failed`, `b-prime:mqtt:ack-failed`, and
  `b-prime:mqtt:stop-task-error` remain.
- **Readiness.** `MqttConsumer::startup_mode` returns
  `ConsumerStartupMode::Explicit`. `start()` spawns the loop without marking
  ready. `run_consumer_loop` calls `ctx.mark_ready()` on the first
  `Packet::ConnAck`. For a fresh session (`session_present=false`) it enqueues
  the SUBSCRIBE requests first and does not wait for SUBACK. For a retained
  session (`session_present=true`) it skips SUBSCRIBE and marks ready on
  CONNACK. A retryable pre-ready connection error leaves startup pending. A
  broker URL error, a TLS configuration setup failure (for example an
  unreadable CA file or a missing `tls` feature), or a subscribe failure calls
  `mark_failed` immediately. A TLS handshake error is a connection error and
  goes through the reconnect policy. Reconnect exhaustion calls `mark_failed`
  and fails pending startup, but it does not revoke readiness already
  signalled. Tests:
  `readiness_not_signalled_before_connack`,
  `readiness_signalled_after_connack_and_subscribe`,
  `reconnect_exhaustion_fails_loop_and_marks_startup_failed`,
  `reconnect_exhaustion_after_ready_returns_err`.
- **10 s attempt timeout.** Both producer and consumer call
  `NetworkOptions::set_connection_timeout(10)`. rumqttc 0.34 bounds each
  `establish_connection` (transport connect plus MQTT CONNECT/CONNACK handshake)
  and network flush by that 10 s value. This per-attempt timeout is separate
  from startup readiness and from the reconnect budget.
- **Reconnect policy.** The effective policy is the endpoint override or the
  `[components.mqtt.reconnect]` fallback. Defaults: `enabled=true`,
  `max_attempts=10`, `initial_delay_ms=100`, `multiplier=2.0`,
  `max_delay_ms=30000`, `jitter_factor=0.2`. `max_attempts=0` is unlimited
  only while retries are enabled and `max_attempts_absolute` is unset.
  `enabled=false` exhausts on the first connection error. The consumer loop
  exhausts through `should_retry`. The producer driver loop uses `delay_for`
  and does not exhaust.
- **Public signature.** `MqttProducer::new` takes
  `rt: Arc<dyn RuntimeObservability>` as its last parameter;
  `MqttEndpoint::create_producer` passes the runtime.

### Stale statements found

1. `openspec/specs/delivery-completion-semantics/spec.md` Observable signals
   contract says: "The uniform family canon (`component-metrics-emission`)
   still requires MQTT and JMS to emit the family; their current absence SHALL
   be recorded as implementation evidence, not as an exemption."
2. Its scenario `MQTT and JMS current absence is evidence not exemption` asserts
   that MQTT names only `b-prime:mqtt:*` error labels and that the requirement
   states no `camel_component_operations_total` emission today.
3. The requirement does not name `e:mqtt:publish`, `e:mqtt:consume`, or
   `e:mqtt:reconnect-exhaustion`.
4. The Compatibility notes and no silent default changes requirement
   (`delivery-completion-semantics/spec.md:747-753`) still lists the MQTT
   component operation metrics, readiness, and reconnect gaps as follow-up
   work. It also says the requirement records the absent MQTT operation
   metrics.
5. Archived `openspec/changes/archive/2026-12-27-delivery-acceptance-matrix/design.md`
   (read-only) says "MQTT readiness precedes CONNACK; held routes lack
   cancellation selection; reconnect loops lack exhaustion", marks the
   Pending/confirmed metrics row as a gap because "Current MQTT error signals do
   not expose operations", and marks readiness, held-route cancellation, and
   retry exhaustion as `rc-h06p3` gaps. The proposal records this stale wording;
   no archive edit is allowed.
6. `docs/src/components/mqtt.md` says only "The connection carries a 10-second
   timeout. Unreachable brokers fail fast instead of hanging." It does not
   separate the per-attempt timeout from CONNACK readiness or reconnect
   exhaustion, and it documents no MQTT metrics or public parameter.
7. `crates/components/camel-mqtt/CONTEXT.md` documents `connect_timeout = 10s`
   only as an indefinite-hang guard. It does not document readiness, bounded
   reconnect, metrics, or the public parameter.

### `S4` wording

Bare `S4` occurs only in untouched requirements: the JMS producer statements in
`delivery-completion-semantics` and the pointer paragraphs in `mqtt`, `jms`, and
`rabbitmq-component` specs. The touched Observable signals requirement has no
bare `S4`, so this change makes no `S4` edit.

### Minimal delta set

Only `delivery-completion-semantics` needs a delta. `openspec/specs/mqtt/spec.md`
has no stale observable-signal or readiness wording, so no `mqtt` delta is
authored.

## Approach

Author two MODIFIED requirements in this change dir. Preserve all other
requirement text and all other scenarios exactly.

- `Observable signals contract`: change the family statement to include MQTT.
  Add the MQTT emission labels and `e:mqtt:reconnect-exhaustion`. Scope MQTT
  operation outcomes to returned producer publish results and completed
  consumer dispatches (a dropped pending future or a cancelled dispatch
  records no outcome; a confirmed publish whose synchronous validation fails
  records before the future is returned, so dropping that future does not undo
  it). Keep JMS absence as evidence, not an exemption. Rename and rewrite the
  MQTT/JMS scenario to tie outcome counts, gating, and error labels to the
  named MQTT tests and keep the source scan for the JMS absence check.
- `Compatibility notes and no silent default changes`: mark the MQTT component
  operation metrics, readiness, and reconnect gaps resolved. Keep the JMS
  component operation metrics gap and the other follow-ups unchanged. The two
  inherited allowlist scenarios check the current change paths and keep the
  Kafka-doc and ADR exclusions.

Update the two documentation files with STE-flavored prose and facts from the
probe. Do not change code, tests, canonical specs, or archived files.

## Affected crates

- `camel-component-mqtt`: `CONTEXT.md` only (documentation). No `src/` or
  `tests/` change.
- `docs/src/components/mqtt.md`: component guide (documentation).

## Architecture boundaries

Documentation and capability wording only. The runtime/component boundary
(`RuntimeObservability` and the `ComponentMetrics` facade) is unchanged.
Operation outcomes are not broker confirmations (ADR-0066). ADR-0012
(error-family labels), ADR-0027 (MQTT 3.1.1 and per-endpoint connections), and
ADR-0066 (component operation outcomes versus delivery-state metrics) remain
authoritative. JMS remains subject to the `component-metrics-emission` uniform
metrics contract.

## Compatibility follow-ups recorded (outside this change)

- Kafka documentation mismatch: `docs/src/components/kafka.md` still describes
  auto-commit with an interval. This change does not modify that page. The
  follow-up to correct the wording and the `commit_async` contract stays with
  the Kafka completion slice (`rc-wuxz9`).
- Proposed ADR topic: `delivery/publication completion semantics (stage model,
  confirmation, uncertainty, and capability matrix)`, from the archived
  `2026-12-27-delivery-completion-contract/design.md`. This change authors no
  ADR; the topic stays for owner approval.

## Alternatives considered

- **Add an `mqtt` delta for its `S4` pointer** — rejected: the mission allows an
  `mqtt` delta only for stale observable-signal or readiness wording, and the
  pointer paragraph is untouched by this change.
- **Edit the archived acceptance matrix** — rejected: the archive is read-only;
  the proposal records the stale wording instead.
- **Update `crates/components/camel-mqtt/README.md`** — rejected: it carries no
  stale timeout, readiness, or metrics wording.
- **Add production code or tests** — rejected: the completion slice is already
  implemented and tested; this change reconciles canonical and documentation
  wording only.
