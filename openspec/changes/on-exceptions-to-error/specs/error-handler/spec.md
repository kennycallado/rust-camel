## ADDED Requirements

### Requirement: on_exceptions inline clause steps reject a to: step at load

For an `error_handler.on_exceptions` clause that reaches the clause-step
lowering — that is, after successful clause-step lowering and the
transacted check (the typed `OnExceptionStepsHandledByConflict` layout check
is higher precedence still, see the existing "typed layout conflicts and
hard load errors" requirement; the transacted-block rejection is pinned by
the scenario below) — a `to:` step at any nesting depth in the lowered
clause steps SHALL fail the load, before the unsupported-step filter, with a
`CamelError::RouteError` whose message names `error_handler.on_exceptions`,
names `` `to:` ``, and points to `handled_by`.

Existing behaviour is preserved exactly as implemented: if the
unsupported-step filter drops at least one step, the filtered warn fires and
the route loads (a clause whose steps are all executable neither warns nor
errors); the generic `handled=true but no executable steps remain` error
fires only when `handled=true`, the clause authors a nonempty inline step
list that reaches the unsupported-step filter, and no executable steps
remain.

#### Scenario: steps plus handled_by conflict keeps precedence

- **GIVEN** a route with an `on_exceptions` clause carrying both `handled_by`
  and `steps` that include a `to:` step (nested or top-level)
- **WHEN** the route loads
- **THEN** loading fails with the typed `OnExceptionStepsHandledByConflict`
  layout conflict, unchanged — the `to:` rejection is not reached

#### Scenario: transacted block containing a to: keeps precedence

- **GIVEN** a route with an `on_exceptions` clause whose `steps` contain a
  `transacted:` block that itself contains a `to:` step (the existing fixture
  shape, `crates/camel-dsl/tests/transacted_load_rejections.rs:305-317`)
- **WHEN** the route loads
- **THEN** loading fails with the transacted-block rejection naming
  `error_handler.on_exceptions` and `handled_by` and containing
  `transacted block`, unchanged — the `to:` rejection is not reached

#### Scenario: YAML clause to: step fails load naming to: and handled_by

- **GIVEN** a YAML route with
  `error_handler.on_exceptions: [{kind: "*", handled: true, steps: [{to: "direct:cleanup"}]}]`
- **WHEN** the route loads
- **THEN** loading fails with `CamelError::RouteError` whose message contains
  `error_handler.on_exceptions`, `` `to:` ``, and `handled_by`, and does not
  contain `no executable steps remain`

#### Scenario: JSON clause to: step fails load the same way

- **GIVEN** a JSON route whose `error_handler.on_exceptions` clause carries
  `steps` containing `{"to": "direct:cleanup"}`
- **WHEN** the route loads
- **THEN** loading fails with the same `CamelError::RouteError` whose message
  contains `error_handler.on_exceptions`, `` `to:` ``, and `handled_by`

#### Scenario: to: nested inside a container step fails load

- **GIVEN** a route with an `on_exceptions` clause whose `steps` contain a
  container step (e.g. `filter` or `choice`) whose nested steps contain a
  `to:` step
- **WHEN** the route loads
- **THEN** loading fails with the same `CamelError::RouteError` naming
  `` `to:` `` and `handled_by`

#### Scenario: mixed executable, unsupported and to: steps fail with the specific error

- **GIVEN** a route with an `on_exceptions` clause, `handled` unset, whose
  `steps` combine an executable step (e.g. a literal `log`), an unsupported
  inline step (e.g. `set_body`), and a `to:` step
- **WHEN** the route loads
- **THEN** loading fails with the specific `CamelError::RouteError` naming
  `` `to:` `` and `handled_by` — before this change the clause warned and
  loaded, so this failure is reachable only if the `to:` scan runs before the
  unsupported-step filter

#### Scenario: clause with executable steps remaining warns and loads

- **GIVEN** a route with an `on_exceptions` clause whose `steps` contain at
  least one executable step (e.g. a literal `log`) and one or more
  unsupported inline steps (e.g. `set_body`), with no `to:` step
- **WHEN** the route loads
- **THEN** loading succeeds; the unsupported steps are reported through the
  filtered warn

#### Scenario: handled true with no executable steps remain keeps the generic error

- **GIVEN** a route with an `on_exceptions` clause, `handled: true`, whose
  `steps` contain only unsupported inline steps (e.g. `set_body`) and no
  `to:` step
- **WHEN** the route loads
- **THEN** loading fails with the existing generic error whose message
  contains `no executable steps remain` and does not name `` `to:` ``
