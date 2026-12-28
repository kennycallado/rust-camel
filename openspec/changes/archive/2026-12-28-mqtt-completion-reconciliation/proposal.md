# Proposal: mqtt-completion-reconciliation

## Why

`rc-amda1` reconciles canonical MQTT statements after the `rc-zklnu` completion
slice (archived `2026-12-27-mqtt-completion-semantics`). The canonical
`delivery-completion-semantics` spec still records MQTT as not emitting
`camel_component_operations_total`, and it does not name
`e:mqtt:reconnect-exhaustion`. The MQTT guide and crate CONTEXT do not separate
the 10 s connection-attempt timeout from CONNACK-gated startup readiness and
consumer reconnect exhaustion. They also do not document MQTT metrics or the
public `MqttProducer::new` runtime-observability parameter.

The archived `delivery-acceptance-matrix` design (read-only) still marks MQTT
readiness, reconnect exhaustion, and operation metrics as gaps. A change MUST
NOT edit archived artifacts. This proposal records that stale wording instead.

## What Changes

Affected crate: `camel-component-mqtt` documentation only (`CONTEXT.md`). No
Rust source or test change.

- Spec delta in this change dir only: `delivery-completion-semantics` MODIFIED
  requirements `Observable signals contract` and `Compatibility notes and no
  silent default changes`. MQTT SHALL emit `camel_component_operations_total` at
  `operation="publish"` and `operation="consume"` for returned publish results
  and completed dispatches (dropped pending work records no outcome, except a
  confirmed publish whose synchronous validation fails before the future is
  returned), forward failures as `e:mqtt:publish` and `e:mqtt:consume`, and
  record `e:mqtt:reconnect-exhaustion` on consumer reconnect exhaustion. JMS
  absence remains implementation evidence, not an
  exemption. The compatibility requirement marks the MQTT metrics, readiness,
  and reconnect gaps resolved and keeps the JMS gap. All other requirements and
  scenarios stay unchanged.
- No `mqtt` delta. `openspec/specs/mqtt/spec.md` carries no stale
  observable-signal or readiness text. The canonical `S4` pointer wording in
  untouched requirements stays unchanged.
- Docs: `docs/src/components/mqtt.md` and `crates/components/camel-mqtt/CONTEXT.md`
  distinguish the 10 s connection-attempt timeout from CONNACK startup readiness
  and consumer reconnect exhaustion. They document the publish/consume operation
  metrics, the reconnect-exhaustion error, and the public `MqttProducer::new`
  runtime parameter.
- Park report hands the master release-note text for the `MqttProducer::new`
  parameter and this reconciliation. It also hands exact append-note text for
  `rc-3noc9`: its acceptance tests MUST NOT assert MQTT metric absence.

Explicitly excluded: production code, tests, canonical specs and archive, ADRs,
`.github/**`, `.opencode/**`, `flake.*`, other crates, committed release notes,
and bd mutations.

## Acceptance criteria

- `openspec validate mqtt-completion-reconciliation --type change --strict --json`
  passes with `valid: true`.
- The spec delta names the verified metric labels and `e:mqtt:reconnect-exhaustion`,
  and leaves JMS absence-not-exemption intact.
- `docs/src/components/mqtt.md` and `crates/components/camel-mqtt/CONTEXT.md`
  state the 10 s per-attempt timeout, CONNACK readiness, consumer reconnect
  exhaustion, metrics, and the public parameter.
- `cargo xtask lint-doc-links`, `cargo xtask lint-context-citations`,
  `cargo xtask lint-metric-labels`, `cd docs && mdbook test`, and
  `bash scripts/gates-local.sh` exit 0.
- The park report carries release-note and `rc-3noc9` append-note text plus a
  gate table with exit codes.

## Risk budget

Acceptable: documentation and spec wording only. Out of bounds: any behavior
change, any canonical or archive edit, any bd mutation, any default change.
