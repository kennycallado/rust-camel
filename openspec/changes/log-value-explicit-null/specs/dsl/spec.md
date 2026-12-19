## ADDED Requirements

### Requirement: log.message wrapped explicit null is rejected at load

In a declarative route, a `log: { message: { ... } }` config whose wrapped
expression object sets `value` to an explicit JSON or YAML `null` SHALL be
rejected at load with a specific `CamelError::RouteError` naming `log.message`
and stating that `value: null` is not a valid log message value. For the
explicit-null case this null check SHALL run BEFORE the exactly-one source
count ("Script file source on expression objects") and BEFORE `source_file`
resolution ("Script file resolution and loading"), so a null plus any
selector form — or none — produces the null error, not the alternatives
error or a file diagnostic. Valid non-null and omitted-value log message
configurations keep every existing behavior: bare strings stay Simple
expressions, wrapped plain strings stay literals, and each selector form
resolves exactly as before.

#### Scenario: null with no selector is rejected with the null error

- **GIVEN** a route file containing `log: {message: {value: null}}`
- **WHEN** the route file is loaded (both the YAML and JSON entry points)
- **THEN** load fails with `log.message: \`value: null\` is not a valid log
  message value; set \`value\` to a string or remove it`
- **AND** the error does not contain the exactly-one alternatives text

#### Scenario: null with a selector is rejected with the null error

- **GIVEN** `log: {message: {value: null, simple: "Got ${body}"}}` and the
  same config with `value: null` combined with each other selector form
  (`language`+`source`, `source_file`, `rhai`, `jsonpath`, `xpath`)
- **WHEN** the route file is loaded
- **THEN** load fails with the same null error in every combination
- **AND** for the `source_file` combinations the failure happens before any
  file IO, even when the referenced file is missing

#### Scenario: valid non-null forms are unchanged

- **GIVEN** `log: "Got ${header.h}"`, `log: {message: "plain"}`,
  `log: {message: {value: "plain"}}`, `log: {message: {value: "null"}}`,
  `log: {message: {simple: "Got ${body}"}}`,
  `log: {message: {language: "simple", source: "Got ${body}"}}`,
  `log: {message: {rhai: "1 + 1"}}`, `log: {message: {jsonpath: "$.a"}}`,
  `log: {message: {xpath: "/a/b"}}`, and
  `log: {message: {source_file: "hello.rhai"}}` next to a non-empty
  `hello.rhai`
- **WHEN** the route file is loaded (both entry points)
- **THEN** each config lowers exactly as before this requirement was added:
  Simple expressions for bare strings and `${...}`-carrying values, a
  literal for wrapped plain strings (including the string `"null"`), and
  the per-form expression for each selector
