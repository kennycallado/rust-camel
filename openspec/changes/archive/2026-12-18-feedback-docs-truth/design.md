# Design: feedback-docs-truth

## Approach

Docs-only correction batch. For each of the five bd items: verify the cited
code lines in this worktree at dispatch commit `ca04451c8`, then edit only the
named docs pages, keeping each page's existing voice (short declarative
sentences, tables for field sets, ADR cross-references where the page already
uses them).

Verified evidence per item (worktree paths, verified 2026-12-18):

1. **rc-1cxuw** — `throw` step compiles to `BuilderStep::DeclarativeThrow`
   (`camel-dsl/src/yaml.rs:1150-1185`: `code` required non-empty, `kind`
   optional default `"failed"`, `message` simple expression, `data` JSON
   object) and raises `CamelError::Business` (`camel-core/src/lifecycle/
   adapters/step_compilers/core.rs:470-486`). `is_business` matches the
   primary variant (`camel-processor/src/error_handler.rs:21-23`); the retry
   loop returns `RetryOutcome::Exhausted` immediately for business errors
   with zero redeliveries and the matching disposition still runs
   (`error_handler.rs:389-396`, `:541-617`). The `Propagate` disposition
   skips the clause's inline `steps` (`error_handler.rs:569-577`), and
   `steps` + `handled_by` are mutually exclusive on one clause
   (`compile.rs:2945-2950`, the typed `OnExceptionStepsHandledByConflict`).
   So the docs note says: zero *redeliveries* (the step runs once), the
   matched disposition still applies, `handled_by` still delegates, and the
   clause's inline `steps` run for `Handled`/`Continued` dispositions —
   not for `Propagate`. Intentional per
   `openspec/specs/error-handler/spec.md:426-448` ("SHALL NOT redeliver a
   `Business` error ... the matching disposition still runs") and
   ADR-0097. Note also: the error-model variant table in
   `error-handling.md` omits `Business`.
2. **rc-6et85** — `CamelError::HttpOperationFailed { method, url, status_code:
   u16, status_text, response_body }` (`camel-api/src/error.rs:343-352`);
   raised by camel-http when `throwExceptionOnFailure=true` (default) and the
   status is outside `okStatusCodeRange` (default `200-299`) at the producer
   response boundary (`crates/components/camel-http/src/lib.rs:3677-3702`;
   URI-parameter defaults at `:319-329,517-526`); `set_error()` sets
   `CamelHttpResponseCode` as a numeric header and `CamelHttpResponseText`
   as a string header when the error is recorded
   (`camel-api/src/exchange.rs:256-268`). `simple.md:97`
   shows the `Display` string without saying the status is typed — the only
   parse-inviting text. The 4xx/5xx example puts the `choice` step in the
   delegated route's `steps` (never beside `handled_by` in the same clause —
   they are mutually exclusive, `compile.rs:2945-2950`),
   branching on `${header.CamelHttpResponseCode}`, implying no
   `on_exceptions` status matcher.
   `exchange-message.md:114` already documents the headers; cross-reference,
   do not duplicate.
3. **rc-zuiv0** — clause retry overrides the route default entirely; an
   omitting clause inherits it; no field-wise merge
   (`camel-dsl/src/compile.rs:1086-1090`). `validate_redelivery_policy`
   rejects `max_attempts == 0` with "redelivery max_attempts must be > 0"
   (`compile.rs:2964-2968`). `error-handling.md:192-195` already states the
   inheritance correctly; `route-level-config.md:44-45` drops the
   "no route-level retry" condition and is the contradicting sentence to fix;
   `route-level-config.md:16` (`max_attempts` row) gains the `> 0` constraint.
4. **rc-6o4ad** — seda default `waitForTaskToComplete=IfReplyExpected`
   (`camel-component-seda/src/lib.rs:178,299`); InOnly producers return at
   enqueue; the consumer's forwarder awaits `send_and_wait` only for
   `InOut`/`Always` exchanges (`seda.md:84,92-98` already describe the
   mechanics but not the ack-handoff consequence). camel-mqtt manual
   acknowledgement (`AckAfterSuccess`) calls `client.ack(&publish)` after
   the MQTT route's `send_and_wait` succeeds
   (`camel-mqtt/src/consumer.rs:280-294`); the rumqttc client queues
   `PUBACK` for received QoS 1 and `PUBREC` for QoS 2
   (`rumqttc-v4-next-0.34.0/src/client.rs:1108-1112,1636-1643`). The ack
   follows MQTT-route success, not downstream seda completion, so for
   received QoS 1/2 it CAN be accepted by the broker before downstream
   processing: downstream failure or loss of queued work after acceptance
   is unrecoverable. Wording keeps "can be accepted before" (a timing
   window), not "precedes processing". The reply-waiting remedies
   (`Always`, or `IfReplyExpected` with `exchangePattern=InOut`) hold for
   Single mode only; fanout rejects only configurations that actually wait
   — the conflict triggers on `should_wait`
   (`camel-component-seda/src/lib.rs:1396-1409`), so `IfReplyExpected` with
   `InOnly` does not wait and is allowed; `seda.md:106`'s existing
   "only `Never`" sentence is wrong and gets corrected.
   `size` bounds each channel — per subscriber in Fanout
   (`lib.rs:417-422`); the `camel_queue_depth` gauge counts one envelope in
   Single mode, or one copy per fanout subscriber, from producer send until
   forwarding ends (`lib.rs:440-448,560-577`); the depth claim is held
   (DepthGuard) through the whole `forward_envelope`, including the reply
   wait (`lib.rs:1109-1112,1303-1308`), so in reply-waiting Single mode the
   envelope stays counted while the downstream result is awaited and the
   gauge is not a measure of downstream queue depth. Warning goes near
   `mqtt.md:58` (ackMode row) and `:74` (manual-ack paragraph); seda.md gets
   the full rule.
5. **rc-s60x6** — `sequential && concurrent.is_some()` rejected;
   `sequential=false` with `concurrent` absent lowers to `None`, leaving the
   consumer's own default in charge (`camel-dsl/src/yaml.rs:518-528`).
   Scope the "sequential" claim to Direct: Direct's consumer default is
   sequential (`direct.md:97-101` describes the models); SEDA reports
   `ConcurrencyModel::Concurrent { max: concurrentConsumers }`
   (`camel-component-seda/src/lib.rs:1266-1269`). Clarify both
   `route-structure.md:33` and `direct.md:101`.

Each task below is one bd item, one or two files, no restructure of unrelated
sections. English prose per the AGENTS.md language policy.

## Affected crates

- None. `docs/src/**` only: `concepts/error-handling.md`,
  `languages/simple.md`, `yaml-dsl/route-level-config.md`,
  `components/mqtt.md`, `components/seda.md`, `components/direct.md`,
  `yaml-dsl/route-structure.md`.

## Architecture boundaries

No Runtime / DSL / Components / Services / Languages / Functions surface is
touched — documentation matches already-shipped behavior. Claims owned by
other pages are cross-referenced, not duplicated: the `CamelHttpResponseCode`
header contract stays in `concepts/exchange-message.md`, the error-disposition
algebra in `routes-pipelines.md`, the do-try snapshot rule in its spec.

## Spec disposition

`skip_specs: true` in `.openspec.yaml` — no behavior change; every doc
sentence added here matches shipped code and existing canon
(`openspec/specs/error-handler/spec.md` business-error requirement, ADR-0097,
ADR-0049-adjacent closed enums). No capability requirement, scenario, or
production behavior changes; nothing under `openspec/specs/**` is edited.

## Phases (optional)

Omitted — single-phase change: five independent docs edits, no ordering
constraints between them.

## Alternatives considered

- A dedicated "HTTP error mapping" page: rejected — the typed-failure note
  belongs where error handling is taught; a new page would fragment three
  cross-references for one paragraph and one example.
- Extending the `on_exceptions` clause with an HTTP-status predicate:
  rejected — docs must not propose features; recorded as a suggested
  follow-up in the park report for the master instead (mission 744 order,
  rc-6et85).
- Rewriting `route-level-config.md` retry prose into a truth table:
  rejected — the page's style is prose sentences; one corrected sentence
  matches it and stays diff-tight.
