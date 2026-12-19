# Proposal: rabbitmq-stream-queues

## Why

User feedback item 9 (bd rc-ac6p9) asks whether the RabbitMQ component supports
RabbitMQ stream queues. It does not as a consumer contract: the route
subscription path passes no consume arguments (`basic_consume` with
`FieldTable::default()` at both the initial-start and reopen sites),
`queueArguments` feed only `queue_declare`, the frozen P1–P4 URI option set has
no stream/offset option, and unknown URI parameters fail closed. A user can
pass `x-queue-type: stream` through to a declaration (`autoDeclare=true`), but
has no offset control and no supported consumption contract. Docs carry one
vague Limitations bullet ("Streams, transactions, batching, and a manual ack
mode are not supported", `docs/src/components/rabbitmq.md:258`); the canon
spec is silent.

## What Changes

**Decision: document unsupported.** Stream queues are not supported as a
consumer contract, and the current behavior is pinned with unit tests.

- `design.md` carries the full audit: consume path (initial start AND reopen
  sites), declare path, option set, fail-closed handling, lapin 4.12 API
  surface, stream-queue client requirements, and the canon requirements that
  touch consuming.
- `docs/src/components/rabbitmq.md` gains a `## Stream queues` section that
  states the unsupported position precisely: no offset control (consume
  arguments are empty on the initial start and every reopen site), stream
  single-active-consumer unsupported, this component's behavior on stream
  queues unvalidated, declaration pass-through possible via `autoDeclare` +
  `queueArguments` with durability following `durableQueue`, the non-global
  prefetch still applies (broker-supported for streams), and unknown URI
  options fail closed. The Limitations bullet updates to point at it.
- `camel-component-rabbitmq` gains three unit tests that pin the behavior:
  unknown `x-stream-offset` URI option fails closed (`CamelError::InvalidUri`
  naming the parameter); the consume-arguments builder is empty by contract;
  `x-queue-type: stream` maps to a LongString declare entry.
- Canon `openspec/specs/rabbitmq-component/spec.md` gains one ADD-only
  requirement stating the unsupported position with three scenarios.

Support is rejected for this mission: it requires a new URI option (a MODIFIED
delta on the frozen "Option-phase alignment" parity contract), and stream
offset/QoS behavior on a live broker is unvalidated here — the Docker lane was
not run for this change (AGENTS.md records no RabbitMQ CI job). That exceeds
one bounded mission.

## Acceptance criteria

- `x-stream-offset` (any stream option) as a URI parameter fails closed,
  naming the parameter.
- The consume-arguments builder is pinned empty by a unit test; both route
  subscription call sites (initial start, reopen) use it.
- `x-queue-type: stream` via `queueArguments` maps to a LongString declare
  entry (unit-tested).
- Docs state the unsupported position as a consumer contract.
- Canon gains the ADD-only delta requirement; archive-safe (no existing
  scenario dropped).
- Gates: `cargo test -p camel-component-rabbitmq --lib`, clippy
  `-p camel-component-rabbitmq --all-targets -D warnings`, `cargo fmt --check
  --all`, `cargo xtask lint-unwrap`, `mdbook test` (docs changed),
  `bash scripts/gates-local.sh`, `openspec validate`. Local `--lib` results
  cover URI parsing, table emptiness, and declaration mapping; call-site
  wiring is verified by review, and broker behavior stays unvalidated
  (Docker lane not run).

## Risk budget

Low. Docs plus tests plus one behavior-identical helper extraction in
`consumer.rs` feeding two call sites. No ack/redelivery/confirm contract is
touched. No broker containers are started; the Docker lane is not run (no
RabbitMQ CI job exists), so broker behavior stays unvalidated.

dependencies: []
unlocks: [design]

Affected crates: camel-component-rabbitmq, docs. Reference: bd rc-ac6p9.
