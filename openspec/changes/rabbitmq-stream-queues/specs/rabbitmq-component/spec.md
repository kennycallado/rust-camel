## ADDED Requirements

### Requirement: Stream queue consumption is not supported

The component SHALL NOT offer AMQP 0-9-1 stream-queue consumption as a
supported contract. Every route subscription — the initial start AND every
reopen (post-reconnect restart and channel-local reopen on a healthy
connection) — SHALL pass an empty consume-arguments table to
`basic_consume`, so no stream offset or group argument is ever carried; the
URI option set SHALL NOT contain a stream-offset option, and unknown stream
options SHALL fail closed. `queueArguments` SHALL feed `queue_declare` only,
so passing `x-queue-type: stream` through to a declaration whose durability
follows `durableQueue` (default `true`, `false` accepted by the parser) is
possible with `autoDeclare=true`; the declare RPC awaits the broker's
response and propagates rejection, but broker acceptance is not tested by
this component's local suite, and RabbitMQ stream queues must be durable.
The non-global prefetch (`basic_qos`) the
component already sets is unchanged. The direct reply-to consumer is not a
route subscription and is out of scope for this requirement.

#### Scenario: unknown stream offset URI option fails closed

- **GIVEN** the frozen rabbitmq URI option set
- **WHEN** an endpoint URI carries `x-stream-offset` (or any other unknown
  stream option)
- **THEN** parsing fails closed with `CamelError::InvalidUri` naming the
  offending parameter

#### Scenario: route subscription passes no consume arguments

- **GIVEN** the consume-arguments builder every route subscription call site
  uses (initial start and every reopen)
- **WHEN** the builder prepares the table passed to `basic_consume`
- **THEN** the prepared table is empty

#### Scenario: queue arguments map for declaration only

- **GIVEN** `queueArguments` containing `{"x-queue-type":"stream"}`
- **WHEN** the declare mapping builds the `FieldTable` for `queue_declare`
- **THEN** the table carries `x-queue-type` as a long-string `"stream"` entry
