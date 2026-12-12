## ADDED Requirements

### Requirement: route-level handler binds on every authoring surface

A route-level error handler declared on any authoring surface SHALL bind
through the single compile-time binding point: the builder API
(`RouteBuilder::error_handler`), the canonical API
(`RouteDefinition::with_error_handler`), and declarative YAML
(`error_handler:`) all set `RouteDefinition.error_handler`, and route
compilation SHALL construct the handler dispatch (the
`RouteChannelService` path) from that field. No authoring surface SHALL
drop the handler, and no second binding mechanism SHALL be introduced.
The declared handler policy chain (clauses, DLC, retry) SHALL evaluate for
route failures exactly as declared, on every surface.

#### Scenario: builder route binds a dead-letter handler

- **GIVEN** a builder-authored route from `direct:` with one failing step
  (a `TypeConversionFailed` system error) and
  `.error_handler(ErrorHandlerConfig::dead_letter_channel("mock:dlc"))`
- **WHEN** an exchange is sent to the route's `direct` consumer
- **THEN** `mock:dlc` receives exactly one exchange carrying the step error, and no captured log contains `Exchange failed with no error handler configured`.

#### Scenario: canonical route definition binds a dead-letter handler

- **GIVEN** a `RouteDefinition` built directly (`RouteDefinition::new` with
  a failing processor step) and `.with_error_handler` with
  `dead_letter_channel("mock:dlc")` (no builder involved)
- **WHEN** an exchange is sent to the route's `direct` consumer
- **THEN** `mock:dlc` receives exactly one exchange carrying the step error.

#### Scenario: declarative route binds a dead-letter handler

- **GIVEN** a YAML route from `direct:` with a failing step and
  `error_handler: { dead_letter_channel: "mock:dlc" }`
- **WHEN** an exchange is sent to the route's `direct` consumer
- **THEN** `mock:dlc` receives exactly one exchange carrying the step error.

### Requirement: producer-less handler dispatch reports the configured handler truthfully

When a failed exchange reaches a configured error handler's dispatch site
with no delegate producer, the site SHALL emit an ERROR record with the
structured `error` field and the message `Exchange failed; the configured
error handler has no delegate for this error`. Business errors SHALL NOT
emit this record. The record SHALL NOT change the selected disposition or
caller-visible outcome.

#### Scenario: log-only handler with a matching clause never reports a missing handler

- **GIVEN** a builder-authored route from `direct:` with one failing step
  (a `TypeConversionFailed` system error) and
  `.error_handler(log_only().on_exception(matching TypeConversionFailed).build())`
- **WHEN** an exchange is sent to the route's `direct` consumer
- **THEN** no log record contains "Exchange failed with no error handler
  configured", a dispatch record with the text "Exchange failed; the
  configured error handler has no delegate for this error" appears at ERROR
  level carrying the structured error, and the error still propagates to
  the caller

#### Scenario: route with no handler keeps the default failure record

- **GIVEN** a builder-authored `direct:` route with one step failing with
  `TypeConversionFailed`, and neither a route-level nor a global error
  handler
- **WHEN** an exchange is sent to the route
- **THEN** the caller receives the original error, `camel_component_direct`
  records `direct consumer pipeline error` at ERROR, and neither terminal
  handler message appears.
