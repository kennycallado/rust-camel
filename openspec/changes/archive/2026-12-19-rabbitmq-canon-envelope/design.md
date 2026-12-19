# Design: rabbitmq-canon-envelope

## Approach

This is a spec-only canon sync. The delta aggregates every archived
rabbitmq-component requirement, applies later supersessions, and adds the
delivery-envelope requirement. No code or docs change.

### Audit: archived deltas

`ls openspec/changes/archive/*/specs/rabbitmq-component/` matches exactly one
delta:

- `2026-10-17-rabbitmq-component/specs/rabbitmq-component/spec.md` (417
  lines): 16 requirements, 33 scenarios. The only source with requirement
  text.

Two more archived changes touched rabbitmq behavior with `skip_specs: true`
(they carry no delta spec):

- `2026-10-29-rabbitmq-tls-transport` (bd rc-l8ohw): broker `tls` section
  (`ca_cert`), `amqps://` only, fail-closed boot validation for every
  configured broker, `server_name` boot-rejected. Its design.md holds the
  behavior description; no requirement text exists to copy.
- `2026-12-19-rabbitmq-redelivered-outbound` (bd rc-d4nyu): added
  `rabbitmq.redelivered` to the outbound drop set. Confirmed in code
  (`DELIVERY_ENVELOPE_HEADERS`, headers.rs:57) and docs
  (rabbitmq.md:183).

### Supersessions applied

Two behavioral supersessions and two wording-class items:

1. TLS provider (behavioral). The 2026-10-17 "Connection management" requirement pins
   lapin features `tokio`, `rustls--ring`, `rustls-native-certs` and forbids
   aws-lc edges (rc-2bofp gate). Current truth: ADR-0106 (2026-12-09) made
   aws-lc-rs the workspace single provider; the workspace manifest selects
   lapin (`Cargo.toml:220`, `default-features = false`) with
   `rustls--aws_lc_rs` + `rustls-native-certs`, and the crate inherits it
   via `lapin.workspace = true` (its own Cargo.toml carries only the
   rationale comment); docs rabbitmq.md:221 states the same. The delta
   rewrites that portion and
   replaces the "no aws-lc edge" scenario with a provider-selection scenario.
2. Envelope drop (behavioral). The 2026-10-17 "Header and property mapping" requirement
   says free-form headers travel "verbatim". Current truth: outbound drops
   the three delivery-envelope headers (headers.rs:185-192); the producer
   publish path and the reply publish path share the drop
   (producer.rs:62, reply.rs send_reply). The delta states the drop inside
   that requirement and adds a dedicated delivery-envelope requirement with
   scenarios.
3. Frozen parity set (wording refresh, no behavior change). The 2026-10-17 "Option-phase alignment" requirement
   speaks of per-phase parity lists. Current truth: the option table is the
   frozen P4 parity set, asserted by `metadata_parity_p4_frozen`
   (docs rabbitmq.md:94). The delta keeps the requirement name and states
   the frozen parity truth.
4. Scenario option units (wording class). The archived "Publisher
   confirms are always enabled" scenario says `confirmTimeout=1s` and the
   request/reply scenario said `replyTimeout=2s`; the docs URI table
   (rabbitmq.md:84-85) defines both options as integer milliseconds
   (defaults 5000 / 30000). The delta normalizes scenario values to
   millisecond integers (`confirmTimeout=1000`, `replyTimeout=2000`).
   Do not revert delta ms integers to the archived `s`-suffixed values.

### Expert corrections applied (spec-bless round 1)

The first spec-bless raised six semantic corrections, each verified
against the cited code and applied: TLS CA lifecycle (boot validation +
manager-construction reload + in-memory reuse on reconnect; any `tls`
section requires `amqps://`), envelope scope (reply receipt stamps only
`rabbitmq.redelivered`; both publish paths drop all three), free-form
serialization truth (non-string JSON rides as JSON text), the 60 s
consumer start cap and the autoDeclare-gated passive check, request/reply
semantics (one shared confirm-enabled channel; `replyTimeout` bounds the
post-confirm wait; replier OUT/IN selection and conversion-failure
silence), and Docker-tier scoping against the separate
`RABBITMQ_TLS_ITEST` TLS e2e tier.

### Enrichments from current docs (grounded, no invention)

- Topology: the exchange declare is always durable; for the default exchange
  the exchange declare and bind are skipped (rabbitmq.md:158). One scenario
  added.
- Request/reply: the reply is transient (delivery mode 1) and best effort; a
  failed reply publish records the ADR-0012 signal
  `b-prime:rabbitmq:reply-publish` and leaves the route disposition
  unchanged (rabbitmq.md:177-179).

### Provenance flags for the master

- The TLS transport requirement is authored from docs (rabbitmq.md "TLS
  (amqps://)" section) plus the archived TLS design, because no delta text
  exists. Behavior is implemented (tls.rs, config boot validation).
- The delivery-envelope requirement is authored from code (headers.rs) and
  docs (rabbitmq.md:183), as ordered by the mission.

### Knob check (code vs docs, no discrepancy open)

headers.rs: `RESERVED_HEADERS` (8 basic properties), `DELIVERY_ENVELOPE_HEADERS`
(exchange, routingKey, redelivered), inbound free-form pass first, reserved
second, envelope written LAST (spoof-proof; `inbound_delivery`), outbound
drops envelope names including route-set values, malformed reserved values
dropped without panic. docs rabbitmq.md:183 states the same three-field
envelope, the write-last protection, and the outbound drop. Producer target
comes from the URI only. No archived-text/code disagreement remains after
the two behavioral supersessions above.

### Canon layout and CLI flow

Neighbour canon (e.g. `openspec/specs/component-metrics-emission/spec.md`):
`# <name> Specification`, `## Purpose`, `## Requirements`,
`### Requirement:`, `#### Scenario:` with GIVEN/WHEN/THEN bullets. The delta
uses the expert-gated template: `## ADDED Requirements` under
`openspec/changes/rabbitmq-canon-envelope/specs/rabbitmq-component/spec.md`,
because no canon file exists to MODIFY. Flow:
`openspec validate rabbitmq-canon-envelope --type change --json` after every
edit; at master merge time `openspec archive rabbitmq-canon-envelope`
merges the delta into `openspec/specs/rabbitmq-component/spec.md`
(`specsUpdated: true`) and moves the change to `archive/`.

## Affected crates

- none: openspec artifacts only.

## Architecture boundaries

No Runtime, DSL, Components, Services, Languages, or Functions surface is
touched. The change writes planning artifacts under `openspec/changes/` only.

## Alternatives considered

- Copy the 2026-10-17 text verbatim without supersessions: rejected; the
  canon would state a ring provider and verbatim free-form forwarding that
  contradict the manifest, ADR-0106, docs, and code.
- Leave TLS out and only note the gap: rejected; the mission orders the
  complete current canon, and TLS behavior is implemented and documented.
  Provenance is flagged for the master instead.
- MODIFIED-style delta: impossible; there is no canon file to modify, so
  every requirement is ADDED.
