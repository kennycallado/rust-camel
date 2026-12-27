# Proposal: delivery-acceptance-matrix

## Why

The delivery evidence for MQTT and RabbitMQ is scattered across protocol tests.
Issue `rc-unawp` needs a common acceptance matrix before the completion-contract
work in `rc-h06p3`. Existing acknowledgements must not be mistaken for guarantees
about broker persistence, process recovery, or leadership.

## What Changes

- Audit nine delivery scenarios for both components and record evidence in `design.md`.
- Add deterministic MQTT acceptance tests with the existing fake broker harness.
- Add RabbitMQ local tests only where existing behavior has an uncovered invariant.
- Record absent capabilities and broker-dependent evidence without changing semantics.

Affected crates: `camel-component-mqtt` and `camel-component-rabbitmq`.
Production behavior, public interfaces, dependencies, other crates, and canonical
specifications stay unchanged. ADR-0027 and the component boundary in
`CONTEXT-MAP.md` govern the protocol scope.

## Acceptance criteria

- Each of the 18 matrix cells has one status: Covered, Gap, or N/A.
- Covered cells cite existing canonical requirements and executable tests.
- Gap cells identify new tests or explicitly blocked follow-up work for `rc-h06p3`.
- New local MQTT tests use the existing fake broker, bounded waits, and protocol
  events or barriers rather than sleeps.
- RabbitMQ local tests pass and all integration targets compile. Live broker
  verification is deferred, not run here or by an existing CI job.
- Required quality gates pass, and expert blessings and holistic review are
  committed inside the change directory.

## Risk budget

Only test code and test-only support may change. A fake broker can demonstrate
client protocol behavior, not broker durability or cluster failover. Unproven
capabilities remain explicit gaps. No production fix may be hidden in this work.
No merge, archive, push, or issue closure occurs in this mission.
