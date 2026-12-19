# Design: rabbitmq-stream-queues

## Audit (deliverable 1)

### Consume path

Route subscriptions call `basic_consume` from TWO sites, both with an empty
consume-arguments table:

- Initial start: `consumer.rs:918-925` — after `basic_qos(prefetch,
  BasicQosOptions::default())` (`:904-905`), `basic_consume(queue, tag,
  BasicConsumeOptions::default(), FieldTable::default())`.
- Reopen after reconnect: `consumer.rs:538-563`
  `register_consumer(channel, queue, prefetch)` — same `basic_qos` then same
  `basic_consume` shape; called from `consumer.rs:690`.

The last `FieldTable` is lapin's consume-arguments slot; it is hardcoded empty
at both sites. No code path can carry `x-stream-offset` or any other consume
argument. `register_consumer` serves EVERY reopen, not only post-reconnect:
`run_engine` (`:579-595`) distinguishes a still-healthy origin (channel-local
termination — `basic.cancel` from a deleted queue, or a soft channel close)
from a dead origin, and the healthy-origin path re-opens the subscription via
`register_consumer` on the same connection (`:644-690`), as does the
post-reconnect path. The empty-table rule therefore covers the initial start
and every reopen. A third, unrelated site: `reply.rs:360-371` consumes
`amq.rabbitmq.reply-to` (`no_ack: true`, empty table) for InOut replies —
direct reply-to is NOT a route subscription and stays out of this contract.

### Declare path

`topology.rs:160-167` `declare_topology` calls `queue_declare` with
`QueueDeclareOptions { durable: config.durable_queue, ..default }` and
`queue_arguments_field_table(&config.queue_arguments)` (`topology.rs:243`):
JSON scalars map String→LongString, i64→LongLongInt, f64→Double, bool→Boolean;
null/array/object fail closed at parse time. So `queueArguments` reaches ONLY
`queue_declare`. The component can pass `{"x-queue-type":"stream"}` through to
`queue_declare`; the declare RPC awaits the broker's response and propagates
rejection (`topology.rs:157-169, 189-205`), but this mission did not test
broker acceptance of a stream declaration.

### URI option set

`config.rs:133-163`: P1 `broker, queue, routingKey, persistent, contentType`;
P2 `requeueOnFailure, prefetch, concurrentConsumers`; P3 `confirmTimeout,
mandatory, autoDeclare, exchangeType, durableQueue, queueArguments`; P4
`replyTimeout`. No stream/offset option. `metadata.rs:24-83` mirrors the set;
canon requirement "Option-phase alignment" freezes it (parity test
`metadata_parity_p4_frozen`).

### Fail-closed handling

`config.rs:290-296`: every unknown query parameter rejects the URI with
`InvalidUri("unknown query parameter '<key>' for scheme 'rabbitmq'")`.

### lapin 4.12.3 API surface

`Channel::basic_consume(queue, consumer_tag, options: BasicConsumeOptions,
arguments: FieldTable)` — the consume-arguments channel exists and is one
`FieldTable` entry away. `Channel::queue_declare(queue, options:
QueueDeclareOptions, arguments: FieldTable)`. `FieldTable` wraps a
`BTreeMap<ShortString, AMQPValue>` with `insert` / `contains_key` / `inner`.

### What RabbitMQ stream queues require from a client

Declare with `x-queue-type: stream`. With `autoDeclare=true` the component can
pass that argument through to `queue_declare` (`topology.rs:71-75, 160-167`);
the declaration's durability follows `durableQueue` (default `true`, `false`
accepted by the parser, `config.rs:197, 419-427`). RabbitMQ stream queues
must be durable, so a stream declaration with `durableQueue=false` would be
rejected by the broker and fail the route start. At runtime the declare RPC
awaits the broker's response and propagates rejection (`topology.rs:157-169,
189-205`); this mission did not test broker acceptance of a stream
declaration. Passing the argument says nothing about consumption. Consuming
without `x-stream-offset` still delivers from
the broker's default position if the subscription succeeds — missing offset
control does not prevent delivery. Controlling the start position needs the
`x-stream-offset` consume argument (`first`, `last`, `next`, explicit offset,
timestamp, interval). QoS is NOT unavailable: both subscription paths set
non-global prefetch (`basic_qos`), and RabbitMQ supports non-global QoS for
stream queues (only global QoS is unsupported there). What this change
documents is: no offset control (empty consume-arguments table), stream
single-active-consumer unsupported (it requires the native RabbitMQ Stream
protocol, which lapin's AMQP 0-9-1 client cannot speak), and this component's
behavior on a stream queue unvalidated (no broker probe in this mission).

### Canon requirements that touch consuming

"Consumer start readiness and failure", "Topology checks at consumer start",
"Consumer acknowledges only after route completion", "Failure disposition
defaults to reject without requeue", "Reconnect safety for delivery tags",
"Option-phase alignment". None states a stream position. The unsupported
position exists only as one docs Limitations bullet
(`docs/src/components/rabbitmq.md:258`, "Streams, transactions, batching, and
a manual ack mode are not supported"); canon is silent.

## Decision (deliverable 2)

**Document unsupported.** Support is rejected:

1. A `streamOffset` URI option forces a MODIFIED delta on the frozen
   "Option-phase alignment" contract plus parity-test rework.
2. Stream offset and QoS behavior on a live broker is unvalidated here — the
   Docker lane was not run for this change (AGENTS.md ## COMPONENT LANES
   records no RabbitMQ CI job; `tests/**` need containers). Local `--lib`
   results therefore cover URI parsing, prepared-table emptiness, and
   declaration mapping only, not broker behavior.
3. Stream SAC requires the native Stream protocol, which lapin's AMQP 0-9-1
   client cannot speak — beyond this mission's reach regardless of scope.

## Implementation

- `consumer.rs`: extract `consume_arguments_field_table() -> FieldTable`
  returning the empty table; BOTH route-subscription sites use it — initial
  start (`:918-925`) and `register_consumer` (`:549-555`, every reopen:
  channel-local and post-reconnect). Review verifies both call sites pass the
  builder's table. `reply.rs` direct reply-to stays untouched. QoS, cleanup,
  and retry behavior unchanged. Behavior-identical; the function is the
  ratchet point the unit test pins.
- `topology.rs` tests: add `x-queue-type` mapping case.
- `config.rs` tests: fail-closed case for `x-stream-offset`.
- `docs/src/components/rabbitmq.md`: `## Stream queues` section before
  `## Limitations`; tighten the Limitations bullet to point at it.
- Spec delta: `specs/rabbitmq-component/spec.md` in the change dir — ADD-only
  requirement "Stream queue consumption is not supported" with three scenarios
  (fail-closed URI option; empty prepared consume arguments for initial and
  reopened route subscriptions; declare-argument mapping only). No MODIFIED
  requirement; every existing scenario header survives archive.

## Affected crates

- camel-component-rabbitmq: helper extraction + three unit tests (no public
  API change, no broker I/O).
- docs: stream-queues section.

## Boundaries respected

Data/control plane untouched: no ack, redelivery, confirm, or reconnect
contract changes. Relevant canon: ADR context per CONTEXT-MAP.md
(component fail-closed stance). No containers started; integration lane is
`cargo test -p camel-component-rabbitmq --lib` only.

## Tests (deliverable 3)

1. `stream_offset_uri_option_fails_closed` — arrange a URI
   `rabbitmq:default?queue=q&x-stream-offset=first`; act `from_uri`; assert
   `Err` = `CamelError::InvalidUri` naming `x-stream-offset`.
2. `consume_arguments_table_is_empty_by_contract` — act
   `consume_arguments_field_table()`; assert `inner().is_empty()`. Both route
   subscription sites are wired to this builder (verified in review; the test
   itself cannot drive lapin).
3. `x_queue_type_reaches_queue_declare_mapping` — arrange
   `queueArguments={"x-queue-type":"stream"}`; act
   `queue_arguments_field_table`; assert the table carries
   `x-queue-type` as `AMQPValue::LongString("stream")`. No consumption claim.

All pure unit tests (`cargo test -p camel-component-rabbitmq --lib`); they
follow `lint-test-sleep` (no sleeps) and `lint-unbounded-wait`. Local test
evidence covers exactly three things: URI parsing (fail-closed), the
emptiness of the prepared consume-arguments table, and the declaration
mapping. Nothing here asserts wire behavior; the wire contract (both call
sites consume the builder) is verified by review reading the diff.

## Spec disposition (deliverable 4)

ADD-only delta; `skip_specs` not used — the decision clarifies canon.
