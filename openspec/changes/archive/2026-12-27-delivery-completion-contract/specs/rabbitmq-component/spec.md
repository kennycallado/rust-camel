## MODIFIED Requirements

### Requirement: Consumer acknowledges only after route completion

The consumer SHALL deliver each message into the route pipeline and
`basic_ack` the delivery tag only after the route completes successfully
(kafka/mqtt contract). Prefetch (`prefetch`, default 10) SHALL bound
in-flight deliveries per channel and `concurrentConsumers` (default 1)
SHALL run that many channel+consumer loops with explicit readiness
before route activation.

The completion stages for this requirement are defined by the delivery-completion-semantics capability: route success is S3 and an applied `basic_ack` is S4; a dropped stale tag or an abandoned delivery records no settlement.

#### Scenario: ack follows route completion

- **GIVEN** a docker-backed broker, a queue with one message, and a
  route that blocks until released
- **WHEN** the consumer processes the message and the route has not yet
  returned
- **THEN** the message remains unacknowledged on the broker; when the
  route returns Ok the message is acked

#### Scenario: concurrent consumers register on the queue

- **GIVEN** a consumer endpoint with `concurrentConsumers=3` and
  `prefetch=5`
- **WHEN** the consumer starts against a docker-backed broker
- **THEN** the queue reports three consumers and each channel holds at
  most five unacked deliveries

### Requirement: Publisher confirms are always enabled

The producer SHALL enable publisher confirms on its channel; every
publish SHALL wait for the broker confirm bounded by `confirmTimeout`
(default 5 s). A confirm not received within the bound, or a nack from
the broker, SHALL fail the exchange. With `mandatory=true` (default
false), an unroutable message returned via basic.return SHALL fail the
exchange with an error naming the exchange and routing key.

The completion stages for this requirement are defined by the delivery-completion-semantics capability: confirmed success is S1, a broker basic.return or nack is an explicit negative verdict, and a confirm timeout after basic_publish leaves delivery unknown.

#### Scenario: confirm timeout fails the exchange

- **GIVEN** a producer whose confirm wait is bounded by
  `confirmTimeout=1000` against a broker that stalls confirms
- **WHEN** a publish awaits its confirm
- **THEN** the exchange fails with a confirm-timeout error within the
  bound

#### Scenario: unroutable mandatory publish fails

- **GIVEN** a mandatory publish to a routing key with no bound queue
- **WHEN** the broker returns the message
- **THEN** the producer exchange fails with an error naming the
  exchange and routing key
