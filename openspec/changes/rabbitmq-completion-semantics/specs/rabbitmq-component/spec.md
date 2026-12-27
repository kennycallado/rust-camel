## MODIFIED Requirements

### Requirement: Publisher confirms are always enabled

The producer SHALL enable publisher confirms on its channel; every
publish SHALL wait for the broker confirm bounded by `confirmTimeout`
(default 5 s). A confirm not received within the bound, or a nack from
the broker, SHALL fail the exchange. With `mandatory=true` (default
false), an unroutable message returned via basic.return SHALL fail the
exchange with an error naming the exchange and routing key.

On a confirm timeout the producer SHALL first apply the channel cleanup that the
delivery-completion-semantics capability requires: it invalidates the cached
channel, or it uses the dedicated mandatory channel, and it makes a best-effort
channel close bounded by 1 s. Only then does it return the confirm-timeout
error. The total time to failure is therefore at most `confirmTimeout` plus
1 s. The two bounds are separate.

The completion stages for this requirement are defined by the delivery-completion-semantics capability: confirmed success is S1, a broker basic.return or nack is an explicit negative verdict, and a confirm timeout after basic_publish leaves delivery unknown.

#### Scenario: confirm timeout fails the exchange

- **GIVEN** a producer whose confirm wait is bounded by
  `confirmTimeout=1000` against a broker that stalls confirms
- **WHEN** a publish awaits its confirm
- **THEN** the exchange fails with a confirm-timeout error no earlier
  than the 1000 ms confirm bound and no later than that bound plus the
  separate 1 s best-effort channel-close bound

#### Scenario: unroutable mandatory publish fails

- **GIVEN** a mandatory publish to a routing key with no bound queue
- **WHEN** the broker returns the message
- **THEN** the producer exchange fails with an error naming the
  exchange and routing key
