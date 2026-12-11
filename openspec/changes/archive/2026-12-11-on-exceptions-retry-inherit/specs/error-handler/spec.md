## ADDED Requirements

### Requirement: route-level retry is the default policy

The route-level `error_handler.retry` block SHALL be the default redelivery
policy for the route's error handler. An `on_exceptions` clause that declares
its own `retry` block SHALL override the route policy entirely for errors the
clause matches: no backoff field is merged from the route block. An
`on_exceptions` clause that omits `retry` SHALL inherit the route policy. An
error that matches no clause SHALL be handled by a catch-all fallback policy
carrying the route policy, evaluated after every authored clause so
first-match-wins ordering of the authored clauses is preserved. When the
route declares no `retry` block and the matched clause declares none, the
step SHALL run exactly once with zero redeliveries (scenario (a) of
"clause-level handled_by delegation" is unchanged and stays green). The
zero-redelivery statement in "clause-level handled_by delegation" applies
when neither the clause nor the route declares a `retry` block; a
`handled_by` clause that inherits the route policy delegates once the
redeliveries are exhausted and carries the headers of its scenario (b).
This requirement governs policy selection in the dsl lowering only; the
runtime redelivery engine keeps its existing exemptions (a `Business` error
is never redelivered) and header accounting.

#### Scenario: clause without retry inherits the route policy

- **GIVEN** a route with a route-level `retry` block of `max_attempts: 4`
  (1 ms backoff) and an `on_exceptions` clause with `handled: true` matching
  a non-business step failure (message contains `boom`) that declares no
  `retry` block
- **WHEN** the step fails on every attempt with that non-business error
- **THEN** the step executes 5 times total (the original execution plus 4
  redeliveries) and the exchange returned by the route carries
  `CamelRedeliveryMaxCounter: 4`

#### Scenario: clause retry overrides the route policy entirely

- **GIVEN** a route with a route-level `retry` block of `max_attempts: 4`
  and an `on_exceptions` clause with `handled: true` matching the same
  non-business failure that declares `retry: {max_attempts: 2}` (1 ms
  backoff)
- **WHEN** the step fails on every attempt
- **THEN** the step executes 3 times total (the original execution plus 2
  redeliveries, not 5) and the exchange returned by the route carries
  `CamelRedeliveryMaxCounter: 2`
- **AND** the matching clause policy's redelivery values equal the clause
  block (`max_attempts: 2` and its own backoff), not the route block

#### Scenario: unmatched error gets the route policy

- **GIVEN** a route with `dead_letter_channel: "mock:dlc"`, a route-level
  `retry` block of `max_attempts: 4`, and an `on_exceptions` clause with
  `handled: true` whose matchers do not match the failing step's
  non-business error
- **WHEN** the step fails on every attempt
- **THEN** the authored clause does not fire (the route still fails), the
  catch-all fallback applies the route policy, the step executes 5 times
  total, and the exchange delivered to `mock:dlc` carries
  `CamelRedeliveryMaxCounter: 4`

#### Scenario: no retry block anywhere means zero redeliveries

- **GIVEN** a route with no route-level `retry` block and an `on_exceptions`
  clause with `handled: true` matching the failing step's non-business error
  that declares no `retry` block
- **WHEN** the step fails once
- **THEN** the step executes exactly once, no redelivery occurs, and the
  exchange returned by the route carries NO `CamelRedelivered` header
