# Proposal: feedback-docs-truth

## Why

User feedback items 2-6 (bd rc-1cxuw, rc-6et85, rc-zuiv0, rc-6o4ad, rc-s60x6)
found five places where the rendered docs contradict shipped code or canon, or
leave operators with the wrong operational model:

1. `throw` raises `CamelError::Business`, which the declarative engine never
   redelivers (zero redeliveries, step runs once) while the matched
   `on_exceptions` disposition still applies — `handled_by` still delegates;
   an inline `steps` pipeline is skipped by the `Propagate` disposition and
   `steps` + `handled_by` are mutually exclusive on one clause
   (`camel-processor/src/error_handler.rs:389-396,569-577`,
   `camel-dsl/src/compile.rs:2945-2950`). Documented in canon
   (`openspec/specs/error-handler/spec.md`, ADR-0097) but absent from
   `docs/src`.
2. HTTP failures are typed (`CamelError::HttpOperationFailed { status_code,
   status_text }` plus the numeric `CamelHttpResponseCode` /
   `CamelHttpResponseText` exchange headers, set when the error is recorded),
   yet docs only show the `Display` string, inviting status parsing from the
   message.
3. `concepts/error-handling.md:192-195` and `yaml-dsl/route-level-config.md:44-45`
   contradict each other on retry inheritance: a clause without a `retry`
   block inherits the route-level `retry` entirely (`camel-dsl/src/compile.rs:1086-1090`,
   `clause.retry.or(def.retry)`, no field-wise merge). `error-handling.md`
   states this correctly and stays as-is; `route-level-config.md` drops the
   route-level condition and is fixed. `max_attempts` must be
   > 0 (`compile.rs:2964-2968`); the `route-level-config.md` field table says
   only "integer" and gains the constraint.
4. seda's async handoff interacts badly with camel-mqtt `ackMode=manual`:
   the manual acknowledgement (the client queues `PUBACK` for received QoS 1
   and `PUBREC` for QoS 2) follows the MQTT route's pipeline success, not the
   downstream seda completion — with the default
   `waitForTaskToComplete=IfReplyExpected`, an InOnly producer returns at
   enqueue, so for received QoS 1/2 the acknowledgement CAN be accepted by
   the broker before the downstream route has processed the exchange; any
   downstream failure or loss of queued work after the broker accepts it is
   unrecoverable. The reply-waiting remedies — `waitForTaskToComplete=Always`,
   or `IfReplyExpected` with `exchangePattern=InOut` (which waits
   conditionally) — apply to Single mode only: fanout rejects
   configurations that actually wait for a reply, and `IfReplyExpected` with
   `InOnly` does not wait, so it is allowed in fanout; `seda.md:106`'s
   existing "only `Never`" sentence is wrong and gets corrected.
   `size` bounds each channel (per subscriber in fanout); the
   `camel_queue_depth` gauge counts one envelope in Single mode, or one
   copy per fanout subscriber, from producer send until forwarding ends —
   in reply-waiting Single mode the envelope stays counted while forwarding
   awaits the downstream result, so the gauge is not a measure of downstream
   queue depth. None of this is warned in `mqtt.md` or `seda.md`.
5. `yaml-dsl/route-structure.md:33` says `sequential` defaults to `false`
   while `components/direct.md:101` says "Sequential is the default consumer
   model". `false` means "not explicitly serialized"; without `concurrent`
   the consumer default is left unchanged — for Direct that default is
   sequential (`camel-dsl/src/yaml.rs:518-528`). The sequential claim is
   scoped to Direct: SEDA reports `ConcurrencyModel::Concurrent`
   (`camel-component-seda/src/lib.rs:1266-1269`) with its own
   `concurrentConsumers` model.

## What Changes

- `docs/src/concepts/error-handling.md`: add a `Business` row to the error
  model table, a "Business errors" note (zero redeliveries; the matched
  disposition still applies — `handled_by` delegates, `Propagate` skips the
  clause's inline `steps`), and a typed-HTTP-failure note with a
  4xx-vs-5xx example that branches on the numeric `CamelHttpResponseCode`
  header (`CamelHttpResponseText` is the string status text).
- `docs/src/languages/simple.md`: note that `throw` raises
  `CamelError::Business` (zero redeliveries, still visible to
  `on_exceptions`/`handled_by`) and that HTTP status is typed, not parsed
  from the message.
- `docs/src/yaml-dsl/route-level-config.md`: fix the retry-inheritance
  sentence to match `compile.rs`; state `max_attempts` must be > 0.
- `docs/src/components/mqtt.md`: warn near the manual-ack text that the
  manual acknowledgement (PUBACK for received QoS 1, PUBREC for QoS 2)
  follows the MQTT route's pipeline success and, over a seda InOnly
  handoff, can be accepted by the broker before downstream completion;
  point at `waitForTaskToComplete=Always` or `IfReplyExpected` with
  `exchangePattern=InOut`, valid in Single mode only.
- `docs/src/components/seda.md`: document the async-handoff ack rule and the
  queue-depth / `size` semantics; correct the wrong "only `Never` is legal
  in fanout" sentence.
- `docs/src/components/direct.md` + `docs/src/yaml-dsl/route-structure.md`:
  clarify `sequential: false` semantics.

Explicitly excluded: code changes, canon spec edits, ADRs, `.opencode/*`,
`.github/*`, `flake.nix`. A possible `on_exceptions` HTTP-status predicate is
recorded as a suggested follow-up in the park report only (missions do not
create bd issues).

## Acceptance criteria

- Every edit matches verified code behavior (lines checked in this branch at
  dispatch commit `ca04451c8`).
- The retry-inheritance sentence in `route-level-config.md` agrees with the
  already-correct sentence in `error-handling.md:192-195` and with
  `compile.rs` clause-retry-or-route-default semantics; `error-handling.md`
  inheritance text stays unchanged; `max_attempts > 0` is stated in the
  `route-level-config.md` field table.
- mqtt.md warns that the manual acknowledgement (PUBACK for received QoS 1,
  PUBREC for QoS 2) follows MQTT-route success and can be accepted by the
  broker before downstream seda completion (downstream failure or loss of
  queued work after acceptance is unrecoverable); seda.md states the ack
  rule, the per-channel `size` bound, the remedies with their fanout
  restriction (fanout rejects only configurations that actually wait;
  `seda.md:106`'s "only `Never`" sentence is corrected), and the
  `camel_queue_depth` gauge semantics (send-until-forwarded, per subscriber
  in fanout; counts the in-flight envelope through a reply wait; not a
  measure of downstream queue depth).
- No doc text implies an HTTP status must be parsed from the error message;
  the 4xx/5xx example branches on the numeric `CamelHttpResponseCode` header
  after the error is recorded and implies no `on_exceptions` status matcher.
- The `sequential: false` clarification is scoped to Direct (consumer default
  unchanged without `concurrent`); SEDA's own `Concurrent` model is not
  contradicted.
- `openspec validate feedback-docs-truth --type change --json` passes with
  `skip_specs: true` (no behavior change).

## Risk budget

Docs-only. Acceptable risks: wording that is slightly more precise than the
surrounding page; a cross-reference added where a claim is owned by another
page. Out of bounds: changing canon (`openspec/specs/**`), restructuring
unrelated sections, proposing new features in prose.
