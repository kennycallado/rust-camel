# Design: mqtt-completion-semantics

## Probe (gap evidence, main at `7d6841cde`)

- **Metric convention.** `crates/camel-api/src/component_metrics.rs` defines
  `ComponentMetrics::observe(operation, failed)`: it always forwards a failure
  to the error family as `e:{component}:{operation}`, and emits
  `camel_component_operations_total{component,operation,outcome}` only when the
  effective switch (`enabled && component_overrides.get(component).unwrap_or(components)`)
  is on. `RuntimeObservability::component_metrics(component)` returns the handle.
  RabbitMQ is the reference call site (`camel-rabbitmq/src/producer.rs:82`,
  `consumer.rs:190`): `rt.component_metrics("rabbitmq").observe("publish"|"consume", failed)`.
  `camel-component-mqtt` currently never calls `component_metrics`; it only
  records error-family labels `b-prime:mqtt:*` (`consumer.rs:163,269,289,296`).
- **Producer wiring gap.** `MqttEndpoint::create_producer` ignores `_rt`
  (`lib.rs:124-128`) and `MqttProducer::new` stores no runtime
  (`producer.rs:132-141`); `Service::call` (`producer.rs:239-426`) never
  observes an outcome. Both the fire-and-forget path and the confirmed path
  (including synchronous validation failures at `producer.rs:303-345`) must
  produce exactly one observation per call.
- **Consumer wiring.** `run_consumer_loop` already receives
  `runtime: Arc<dyn RuntimeObservability>` (`consumer.rs:211`). Dispatch occurs
  at `consumer.rs:283` (`ctx.send`) and `consumer.rs:286` (`ctx.send_and_wait`).
- **Reconnect gap.** `consumer.rs:305-313`: on `eventloop.poll()` error the
  loop warns, sleeps `delay_for(attempt)`, increments `attempt`, and never
  calls `reconnect.should_retry(...)`. `attempt` resets on CONNACK
  (`consumer.rs:265`). Producer has a similar loop (`producer.rs:182-207`) but
  is out of scope per ticket item 2 (consumer loop only).
- **Cancellation gap.** `consumer.rs:283,286` await dispatch inside the
  `eventloop.poll()` branch, so the outer `select!` is not polled while a
  route holds `send_and_wait`; `stop()` cancels the token then joins for 10 s
  before aborting (`consumer.rs:151-184`).
- **Readiness seam.** `MqttConsumer::start` calls `ctx.mark_ready()` before
  spawning the loop (`consumer.rs:127-135`) and declares
  `ConsumerStartupMode::Explicit` (`consumer.rs:190-196`). `ConsumerContext`
  exposes `mark_ready()`/`mark_failed()` and `StartupSignal::pair()` pairs; the
  runtime `spawn_consumer_task` awaits the startup receiver with a 90 s
  `CONSUMER_STARTUP_BUDGET` and monitors `background_task_handle()` for crash
  propagation (`camel-core/.../consumer_management.rs:593-709`).
- **Fake broker capabilities.** `src/test_broker.rs` already provides
  `MultiSessionBroker` with `SessionScript::RejectBeforeConnAck { rejected }`
  (closes after CONNECT), `SessionScript::Accept { connack_gate, .. }`
  (withholds CONNACK until notified; records `client_id` after CONNECT), and
  per-session `SessionRecord`s. `camel-component-api` `test_support` provides
  `RecordingRuntimeObservability::new(components_enabled)` with `ops()` and
  `errors()`.

## Approach

### 1. Component operation metrics

Add `record_publish(rt: &dyn RuntimeObservability, failed: bool)` in
`producer.rs` and `record_consume(rt: &dyn RuntimeObservability, failed: bool)`
in `consumer.rs`, each calling
`rt.component_metrics("mqtt").observe("publish" | "consume", failed)` — the
same facade convention as RabbitMQ (no new label).

- `MqttProducer::new` takes `rt: Arc<dyn RuntimeObservability>`; `lib.rs`
  passes the `create_producer` runtime; `MqttProducer` stores the `Arc`.
- Each `call()` path wraps its result and observes exactly once: success →
  `failed=false`, every error (config/validation, permit, admission, timeout,
  confirmation mismatch, channel error) → `failed=true`. Synchronous validation
  errors (`producer.rs:342-345`) observe failure before returning the ready
  error future.
- Consumer dispatch observations wrap the result of `ctx.send` /
  `ctx.send_and_wait`: `Ok` → success, `Err` → failure, then existing
  ack/pipeline error handling (`b-prime:mqtt:*` labels remain). A dispatch
  abandoned by cancellation records no outcome.
- Observation boundary edge cases: an oversized payload (`check_payload_len`
  `?` before dispatch) returns `Err` and records **no** consume observation; a
  dropped/cancelled producer future records **no** publish observation (the
  same rule as the consumer cancel case); a consume `success` on the `NoAck`
  path (`ctx.send`) means the exchange was enqueued, matching Kafka manual
  mode observing on the `ctx.send` result.

### 2. Bounded reconnect and held-route cancellation

- Replace the error branch at `consumer.rs:305-313` with
  `NetworkRetryPolicy` semantics matching Kafka/CXF:
  `if !reconnect.should_retry(attempt + 1)` → exhausted: record
  `e:mqtt:reconnect-exhaustion` on the runtime metrics collector, log
  `error!("...reconnect attempts exhausted...")` (`// log-policy: system-broken`),
  `ctx.mark_failed(message)`, `return Err(CamelError::ProcessorError(message))`.
  Precedent for the label: Kafka records `e:kafka:recv-exhaustion` and then
  breaks with `Ok` (`camel-kafka/src/consumer.rs:589-593`); MQTT returns `Err`
  instead so route supervision sees the crash (the background-handle watcher
  emits a crash notification + `publish_runtime_failure`).
  Otherwise warn and sleep `delay_for(attempt)` in a cancel-aware `select!`,
  then `attempt += 1`. CONNACK still resets `attempt = 0`.
  `max_attempts = 0` stays unlimited (existing tests use it); a disabled or
  finite policy exhausts.
- Make dispatch cancel-aware:
  `tokio::select! { biased; _ = cancel_token.cancelled() => { info!(...); break; }, result = dispatch => result }`
  for both `NoAck` (`ctx.send`) and `AckAfterSuccess` (`ctx.send_and_wait`).
  Cancellation drops the dispatch future (no PUBACK, no consume observation)
  and exits the loop with `Ok(())`, so the task joins promptly.
- Exhaustion returns `Err` from the background task, which the runtime's
  background-handle supervision observes (crash notification +
  `publish_runtime_failure`); `mark_failed` resolves a not-yet-ready startup
  with the precise error.

### 3. Readiness decision: CONNACK-gated (no divergence)

Chosen: signal `ctx.mark_ready()` on the first `Packet::ConnAck` inside
`run_consumer_loop` **after** the first-CONNACK SUBSCRIBE requests are
enqueued without error (`ready` means CONNACK received and SUBSCRIBE enqueued,
not SUBACK); call `ctx.mark_failed(err)` on **every** `Err` return before
readiness — `host_port`, TLS config, missing `tls` feature, first-CONNACK
subscribe failure, and reconnect exhaustion — so startup resolves with the
real error instead of "startup signal dropped without resolving". Remove the
pre-spawn `ctx.mark_ready()` in `start()` and update both the `start()` comment
and the `startup_mode()` comment that reference it. `startup_mode()` stays
`Explicit`. Deterministic readiness tests use `StartupSignal::pair()` +
`ConsumerContext::with_startup` and the fake broker's `connack_gate` /
`RejectBeforeConnAck`.

Compatibility notes:
- Previously readiness was signalled when the task spawned, so a route reported
  started with an unreachable broker and retried in the background forever.
  Now route startup awaits CONNACK and fails on reconnect exhaustion.
- Steady-state behavior also changes under the **default** policy
  (`NetworkRetryPolicy`: `enabled=true`, `max_attempts=10`, 100 ms x2 capped at
  30 s → ~10 consecutive failed reconnects, roughly 50 s of backoff before
  jitter): a running consumer now returns `Err` after exhaustion instead of
  retrying forever, and route supervision observes the crash via the
  background-handle watcher (crash notification + `publish_runtime_failure`,
  `consumer_management.rs:668-689`). `enabled=false` exhausts on the first
  connection error; `max_attempts=0` keeps the old unlimited behavior. With
  `max_attempts=0` and an unreachable broker, startup is bounded only by the
  90 s `CONSUMER_STARTUP_BUDGET`, after which the controller cancels the
  background task. Tests cover exhaustion after a ready connection too
  (`mark_failed` is a no-op once ready; the loop still returns `Err`).
- No configuration default changes: `confirmPublish=false`, `ackMode=auto`,
  `publishAckTimeoutMs=30000`, reconnect policy defaults are untouched.

`skip_specs: true`: canonical `delivery-completion-semantics` and `mqtt` specs
contain no readiness requirement, and the change implements the
already-canonical uniform `component-metrics-emission` requirement plus the
contract's reconnect/cancellation intent without contradicting normative
intent. This change **does** close the recorded absence evidence: the
canonical `delivery-completion-semantics` Observable-signals requirement says
the contract names only signals emitted today and its scenario "MQTT and JMS
current absence is evidence not exemption" (plus the archived matrix/notes) say
MQTT emits no `camel_component_operations_total` — stale after this change;
the new `e:mqtt:reconnect-exhaustion` label is also unnamed there. The
normative intent is met, not contradicted, so no delta spec is authored here.
**Reconcile follow-up for the park report:** a later change must update the
canonical MQTT-absence scenario and matrix wording, and `rc-3noc9` (blocked by
`rc-zklnu`) must not author an acceptance test asserting MQTT absence. If the
orchestrator decides the wording must change now, park `blocked: spec-reopen`
instead of editing canonical specs.

## Affected crates

- `camel-component-mqtt`: `src/producer.rs`, `src/consumer.rs`, `src/lib.rs`,
  tests in those modules (and `src/test_broker.rs` only if a test needs an
  observation hook; existing scripts suffice).

## Architecture boundaries

Component-local only: no camel-core, camel-api, or camel-component-api change.
Metrics flow through the `RuntimeObservability` facade (ADR-0012 signal
replacement). Reconnect uses the shared `NetworkRetryPolicy` from
`camel-component-api`. Readiness uses the existing Explicit startup protocol in
`ConsumerContext`. No data-plane/control-plane boundary changes.

## Alternatives considered

- **Keep readiness on task start and record divergence** — rejected: the order
  prefers truthful readiness; the CONNACK seam already exists via
  `ConsumerContext`, and `mark_failed` makes exhaustion observable at startup.
- **Use `retry_async` for reconnect** — rejected: `eventloop.poll()` borrows
  `&mut eventloop` across iterations, `attempt` must reset on CONNACK, and
  cancellation must interleave with the poll loop; Kafka/CXF use the same
  manual loop shape.
- **Call `record_component_operation` directly / add new metrics labels** —
  rejected: the uniform `ComponentMetrics` facade owns switch gating and error
  forwarding; direct calls would bypass the lever convention.
