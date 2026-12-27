## MODIFIED Requirements

### Requirement: JMS bridge consumer settles each delivery after route completion

The JMS bridge consumer SHALL open the session with `CLIENT_ACKNOWLEDGE` and
SHALL hold at most one unacknowledged delivery per consumer session. It SHALL
attach a unique reservation token and a subscription generation to each
forwarded delivery. The Rust consumer SHALL submit the route with
`send_and_wait` rather than fire-and-forget `send`. A unary `Complete` RPC SHALL
validate the subscription, the generation, and the token, and SHALL hand the
decision to the owner thread, which is the only thread that touches the
session. A stop SHALL wake the owner thread.

Settlement SHALL linearize at the owner thread's terminal decision for the
current reservation. A validated `COMMIT` SHALL mark the reservation committed
and acknowledge exactly once. A validated `ROLLBACK` SHALL recover the session.
A stop, a cancel, or a disconnect observed before the decision SHALL prevent
any acknowledgement or recovery. A stop, a cancel, or a disconnect observed
after the decision SHALL NOT undo it; the session closes and an executed
acknowledgement stands. Settlement SHALL be idempotent and terminal per
reservation: a duplicate or late completion SHALL never produce a second
acknowledgement. When a `COMMIT` executes and its response is lost, the
acknowledgement SHALL stand; the Rust consumer SHALL NOT retry the completion
and SHALL NOT produce a speculative acknowledgement. The Rust consumer SHALL
drop the stream when a completion fails or is uncertain.

On the Rust side, `send_and_wait` SHALL map `Ok` to `COMMIT`. It SHALL map
`Err`, including `ChannelClosed`, to `ROLLBACK` or a stream drop, and SHALL
never map an error to `COMMIT`. The `b-prime:jms:consumer-send` metric and the
`outside-contract` log annotation SHALL stay in place.

A message conversion failure SHALL count as a reservation failure. The owner
thread SHALL recover the session before it receives another message, and SHALL
NOT receive another message until recover completes. If recover fails, the
owner thread SHALL close the session without acknowledging. `Completed`,
`Stopped`, and a handled error SHALL all count as success (ADR-0024). There
SHALL be no completion deadline. Teardown SHALL trigger only on cancel,
disconnect, stop, or shutdown.

`acknowledgementMode` and `transactionMode` SHALL NOT change the bridge-managed
settlement. The bridge SHALL always use `CLIENT_ACKNOWLEDGE` with completion
settlement. `transactionMode=Session` SHALL keep a startup warning that names
the bridge-managed settlement as the effective behavior.

The completion stages for this requirement are defined by the delivery-completion-semantics capability: route success is S3, the bridge acknowledgement is S4, and no completion deadline exists.

#### Scenario: Successful route commits exactly once

- **GIVEN** a route that completes or stops successfully
- **WHEN** the Rust consumer reports `COMMIT` for the current token and generation
- **THEN** the bridge SHALL acknowledge the message exactly once
- **AND** a duplicate completion for the same reservation SHALL NOT acknowledge again

#### Scenario: Propagated route error rolls back

- **GIVEN** a route that returns a propagated error
- **WHEN** the Rust consumer reports `ROLLBACK` for the current reservation
- **THEN** the bridge SHALL recover the session
- **AND** the message SHALL NOT be acknowledged
- **AND** the message SHALL be redelivered by the broker or provider

#### Scenario: ChannelClosed never commits

- **GIVEN** a `send_and_wait` that returns `Err(ChannelClosed)`
- **WHEN** the Rust consumer classifies the result
- **THEN** it SHALL report `ROLLBACK` or drop the stream
- **AND** it SHALL NOT report `COMMIT`

#### Scenario: Handled error and Stop commit

- **GIVEN** a route where an error handler absorbs a failure, or a Stop step halts the route
- **WHEN** the pipeline result reaches the Rust consumer
- **THEN** the result SHALL be a success
- **AND** the bridge SHALL acknowledge the message

#### Scenario: Cancel before the decision prevents acknowledgement

- **GIVEN** a delivered reservation with no terminal decision yet
- **WHEN** a stop, cancel, or disconnect reaches the owner thread
- **THEN** the bridge SHALL close the session without acknowledging or recovering
- **AND** the broker SHALL redeliver the message

#### Scenario: Cancel after the decision does not undo it

- **GIVEN** an owner thread that already decided `COMMIT` and acknowledged
- **WHEN** a stop, cancel, or disconnect follows
- **THEN** the acknowledgement SHALL stand
- **AND** the session SHALL close without a second acknowledgement

#### Scenario: Lost commit response still stands

- **GIVEN** a `COMMIT` that the owner thread executed successfully
- **WHEN** the completion response is lost and the Rust consumer sees an error
- **THEN** the acknowledgement SHALL stand
- **AND** the Rust consumer SHALL NOT retry the completion and SHALL NOT speculate a second acknowledgement

#### Scenario: Conversion failure recovers before the next receive

- **GIVEN** a message that fails conversion
- **WHEN** the owner thread counts the reservation failure
- **THEN** it SHALL recover the session before receiving another message
- **AND** it SHALL NOT receive another message until recover completes
- **AND** if recover fails it SHALL close the session without acknowledging

#### Scenario: Bridge-managed settlement ignores endpoint options

- **GIVEN** an endpoint with `acknowledgementMode=Auto` or `transactionMode=Session`
- **WHEN** the consumer starts
- **THEN** the bridge SHALL use `CLIENT_ACKNOWLEDGE` with completion settlement
- **AND** `transactionMode=Session` SHALL warn that bridge-managed settlement is effective

#### Scenario: A slow healthy route stays pending

- **GIVEN** a delivered message and a route that takes a long time to finish
- **WHEN** the stream stays healthy and no cancel, disconnect, stop, or shutdown occurs
- **THEN** the bridge SHALL keep the reservation pending
- **AND** it SHALL NOT apply a completion deadline
