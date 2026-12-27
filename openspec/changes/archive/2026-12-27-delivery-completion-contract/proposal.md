# Proposal: delivery-completion-contract

## Why

`rc-h06p3` records that MQTT, RabbitMQ, JMS, and Kafka do not define
publish and consume completion consistently. Users cannot tell from a
successful call whether the broker confirmed the publish, only queued it, or
never received it. Consumer acknowledgement timing, redelivery, duplicate
expectations, and observable signals also differ without one vocabulary. The
acceptance matrix (`rc-unawp`) left the cross-component contract and its gaps
for this ticket.

## What Changes

- Add capability spec `delivery-completion-semantics` with the five-stage
  vocabulary, protocol-specific producer and consumer completion rules,
  failure and uncertainty semantics, observable signals, timeout,
  cancellation, and shutdown bounds, and the backend capability matrix.
- Add pointer paragraphs to existing canonical requirements in the three
  canonical component specs `mqtt`, `rabbitmq-component`, and `jms` only where
  their completion semantics are normative today. Requirement and scenario
  titles stay unchanged. Kafka has no canonical component spec on main.
- Record compatibility notes, provenance citations (source paths and canonical
  requirement names for each behavior and bound), and the proposed ADR topic in
  `design.md`.
- Record the per-component implementation split for follow-up missions.

Explicitly excluded: production code, default changes, canonical spec edits,
docs edits, ADR authoring, bd create or close, merge, push, and archive. Kafka
has no canonical component spec, so no `kafka` delta is possible; authoring
one is a follow-up task.

## Acceptance criteria

- `openspec validate delivery-completion-contract --type change --json` passes.
- Every stage, producer completion point, consumer settlement rule, timeout,
  and metric claim cites current code or canon and marks absent capabilities as
  absent.
- Every MODIFIED requirement keeps its canonical title and scenario titles.
- Acceptance scenarios are executable GIVEN/WHEN/THEN statements with concrete
  option names and values.
- `cargo xtask lint-doc-links`, `cargo xtask lint-context-citations`, and
  `bash scripts/gates-local.sh` pass with Rust gates enumerated as N/A.

## Risk budget

Only `openspec/changes/delivery-completion-contract/**` changes. The contract
describes existing behavior and bounds future work; it does not alter runtime
behavior. Unproven or absent capabilities (pending and confirmed metrics,
Kafka DLQ, JMS delivery-mode forwarding, MQTT reconnect exhaustion) stay
explicit gaps rather than promises.
