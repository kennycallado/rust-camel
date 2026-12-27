# Proposal: mqtt-completion-semantics

## Why

`rc-zklnu` is the MQTT implementation slice of the canonical
delivery-completion semantics contract
(`openspec/specs/delivery-completion-semantics/spec.md`). The archived
`delivery-completion-contract` change recorded four MQTT follow-ups as gaps:
no `camel_component_operations_total` emission, an unbounded consumer reconnect
loop, route cancellation not honored while a held route is in flight, and
readiness signalled before CONNACK. `rc-zklnu` (P2, discovered from `rc-h06p3`)
tracks closing the first three and deciding the readiness semantics.

## What Changes

Affected crate: `camel-component-mqtt` only, plus this change directory.

- **Metrics.** Emit
  `camel_component_operations_total{component="mqtt",operation="publish"|"consume",outcome}`
  through the uniform `ComponentMetrics` facade
  (`RuntimeObservability::component_metrics("mqtt")`):
  - producer: one observation per `Service::call` at the call's success/failure
    boundary, including validation/config failures (zero send attempts);
  - consumer: one observation per dispatched publish at the dispatch boundary
    (`ctx.send` / `ctx.send_and_wait` result).
  The effective per-component switch gates only the operations family; the
  facade's `e:mqtt:publish` / `e:mqtt:consume` error forwarding is never gated.
- **Bounded consumer reconnect.** Apply the resolved `NetworkRetryPolicy`
  (`should_retry(attempt + 1)` / `delay_for(attempt)`, reset on CONNACK) so the
  reconnect loop exhausts instead of retrying forever. On exhaustion record the
  error-family signal, call `ConsumerContext::mark_failed`, and return an error
  from the consumer task so route supervision observes the crash.
- **Held-route cancellation.** Make consumer dispatch cancellation-aware: while
  awaiting `ctx.send` / `ctx.send_and_wait`, select on the cancellation token;
  a cancellation abandons the dispatch without sending an acknowledgement,
  without a consume observation, and returns `Ok(())` promptly.
- **Readiness.** Signal readiness on the first CONNACK instead of before the
  task spawns, and fail startup on reconnect exhaustion
  (`mark_failed` + error return). This resolves the recorded
  "ready on task start" divergence. It is a behavior change recorded as a
  compatibility note in `design.md`; no configuration default changes.

Explicitly excluded: any crate other than `camel-component-mqtt`; the producer
reconnect loop (ticket item 2 names the consumer loop only); pending/confirmed
gauges (optional item 4); canonical spec edits; default changes
(`confirmPublish=false`, `ackMode=auto`, `publishAckTimeoutMs=30000`, reconnect
policy defaults unchanged); docs/ADRs/CI.

## Acceptance criteria

- `cargo test -p camel-component-mqtt` green with deterministic fake-broker
  tests proving: publish success/failure observations; consume success/failure
  observations; switch-off suppression with error forwarding intact; reconnect
  exhaustion after `max_attempts` attempts with `mark_failed` + error return;
  retry-and-recover when a rejection precedes a successful CONNACK; cancel while
  a held route is in flight returns `Ok(())` without PUBACK or consume op;
  readiness unresolved before CONNACK and resolved on CONNACK.
- `cargo clippy -p camel-component-mqtt --all-targets -- -D warnings`,
  `cargo fmt --check --all`, workspace build, `cargo test --workspace --lib`,
  hexagonal boundary suite, `openspec validate` and `bash scripts/gates-local.sh`
  exit 0 (N/A gates enumerated, MQTT lane passes).
- `skip_specs: true`: the change implements the already-canonical contract
  intent; canonical MQTT-absence wording is recorded as a reconcile follow-up
  in `design.md` rather than edited here.

## Risk budget

- Acceptable: readiness is now CONNACK-gated, so route startup waits for the
  broker handshake and fails on reconnect exhaustion; with the finite default
  reconnect policy (`max_attempts=10`) a running consumer returns `Err` after
  sustained outage instead of retrying forever (`max_attempts=0` keeps the old
  unlimited behavior). Recorded in `design.md` compatibility notes.
- Out of bounds: changing config defaults, touching other crates or canonical
  specs, diverging from the `ComponentMetrics` facade convention, unbounded
  waits or sleeps in tests.
