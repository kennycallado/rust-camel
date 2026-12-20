## ADDED Requirements

### Requirement: canonical log.message language boundary

The canonical v2 route conversion (`compile_declarative_route_to_canonical`) SHALL accept a `log.message` expression only in the `simple` language — the accepted language set is exactly `{simple}`. A bare-string log message and a wrapped `simple` expression SHALL convert unchanged (the canonical `Log` step spec carries the message source as a plain string). A `log.message` expression in any other language — `rhai`, `jsonpath`, `xpath`, `js`, `minijinja`, or a name not registered in the language registry — SHALL fail the canonical conversion with a typed error that names `log.message`, the offending language, and the allowed set (`simple`). The full-DSL (v1) path is NOT restricted by this boundary: a `log.message` expression in any registered language SHALL keep lowering to the evaluating declarative-log step. The canonical boundary SHALL NOT change the parse vocabulary: `log.message` parses exactly the selector forms it accepted before — now including `js` and `minijinja`, which join the inline shorthand vocabulary at all 13 resolver call sites without changing any position's existing per-position form set — and the language check runs only at canonical conversion. A bare string (`log: "x"`) and a plain wrapped string (`log: {message: "x"}`) lower to Simple expressions; an explicit `value` string (`log: {message: {value: "x"}}`) lowers to a literal value source unless it contains `${`, in which case it lowers to a Simple expression.

#### Scenario: simple-language log message converts to canonical

- **GIVEN** a route with `log: "Got ${header.h}"` and a route with
  `log: {message: {simple: "Got ${header.h}"}}`
- **WHEN** `compile_declarative_route_to_canonical` runs on each route
- **THEN** each conversion succeeds and the canonical `Log` step carries the
  message source `Got ${header.h}`

#### Scenario: non-simple log message language is rejected naming the allowed set

- **GIVEN** a route with `log: {message: {rhai: "1 + 1"}}`
- **WHEN** `compile_declarative_route_to_canonical` runs on the route
- **THEN** the conversion fails with a typed error naming `log.message`, the
  language `rhai`, and the allowed set — the error contains `simple` as the
  allowed language and does not succeed silently

#### Scenario: unregistered log message language is rejected naming the allowed set

- **GIVEN** a route with
  `log: {message: {language: "no-such-language", source: "x"}}`
- **WHEN** `compile_declarative_route_to_canonical` runs on the route
- **THEN** the conversion fails with the same typed error naming
  `log.message`, the language `no-such-language`, and the allowed set
  (`simple`)

#### Scenario: js and minijinja log message shorthands parse but fail the canonical conversion

- **GIVEN** routes with `log: {message: {js: "exchange.id"}}` and
  `log: {message: {minijinja: "{{ body }}"}}`
- **WHEN** each route is parsed with the DSL entry points
- **THEN** parsing succeeds and the message lowers to an expression with
  language `js` (respectively `minijinja`)
- **WHEN** `compile_declarative_route_to_canonical` runs on each route
- **THEN** each conversion fails with the same allowed-set error naming
  `simple`

## MODIFIED Requirements

### Requirement: Script file source on expression objects

Every DSL expression object (the `script` step, `filter`/`when` predicate
blocks, `loop-while` expressions, and value-source expressions) SHALL accept
`source_file` as an alternative to the inline `source` pair, and SHALL define
exactly one source form **among the forms that position accepts**: the
predicate blocks, `loop-while`, and value-source positions accept
`language`+`source`, `source_file` (with optional `language`), and the inline
shorthand fields `simple`, `rhai`, `jsonpath`, `xpath`, plus the newly added
`js` and `minijinja`; value-source positions additionally accept `value`;
the `script` step accepts `language`+`source`, `source_file`, and the newly
added `js` and `minijinja` (it does not take the other inline shorthands).
Setting both `source` and `source_file` SHALL fail with a named error naming
the expression context, and setting no source form SHALL fail with the
existing alternatives error extended to name `source_file`.

#### Scenario: source_file alone is accepted

- **GIVEN** a route file containing `script: { source_file: "hello.rhai" }`
  next to a non-empty `hello.rhai`
- **WHEN** the route file is loaded
- **THEN** the expression compiles with the file's verbatim contents as its
  source

#### Scenario: source and source_file together are rejected

- **GIVEN** an expression object with both `source` and `source_file` set
- **WHEN** the route file is loaded
- **THEN** load fails before any file IO, naming the expression context,
  both field names, and the resolved `source_file` path

#### Scenario: no source form is rejected

- **GIVEN** an expression object with neither `source` nor `source_file` nor
  a shorthand field
- **WHEN** the route file is loaded
- **THEN** load fails with the exactly-one alternatives error naming
  `source_file` as an accepted form

#### Scenario: shorthand field and source_file together are rejected

- **GIVEN** an expression object with `rhai` and `source_file` both set
- **WHEN** the route file is loaded
- **THEN** load fails because exactly two source forms are defined

#### Scenario: js shorthand and source_file together are rejected

- **GIVEN** an expression object with `js` and `source_file` both set
- **WHEN** the route file is loaded
- **THEN** load fails because exactly two source forms are defined

#### Scenario: minijinja shorthand and source_file together are rejected

- **GIVEN** an expression object with `minijinja` and `source_file` both set
- **WHEN** the route file is loaded
- **THEN** load fails because exactly two source forms are defined

#### Scenario: js and minijinja shorthands lower to their registered languages

- **GIVEN** a route file with `transform: { js: "body + '_processed'" }` and
  a route file with `transform: { minijinja: "{{ body }}-out" }`
- **WHEN** each route file is loaded
- **THEN** the first lowers to an expression with language `js` and source
  `body + '_processed'`, the second to language `minijinja` and source
  `{{ body }}-out`
- **AND** the same shorthand forms lower identically in the other
  resolver-covered positions — representative, not exhaustive:
  `set_body`, `set_header`, a `filter` predicate, `loop.while`,
  `split.expression`, and `log.message`

#### Scenario: script accepts the new shorthand keys

- **GIVEN** a route file with `script: { js: "exchange.id" }` and a route
  file with `script: { minijinja: "{{ body }}" }`
- **WHEN** each route file is loaded
- **THEN** each lowers to an expression with language `js` (respectively
  `minijinja`) and the authored source — parse and lowering only; script
  step execution keeps its existing mutating-expression requirement

#### Scenario: two new shorthand keys together violate the exactly-one rule

- **GIVEN** a value-source expression object with both `js` and `minijinja`
  set
- **WHEN** the route file is loaded
- **THEN** load fails with the exactly-one alternatives error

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
  (`language`+`source`, `source_file`, `rhai`, `jsonpath`, `xpath`, `js`,
  `minijinja`)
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
  `log: "Got ${header.h}"` and `log: {message: "plain"}` lower to Simple
  expressions (the message field always uses Simple for bare and plain
  wrapped strings), `log: {message: {value: "plain"}}` and
  `log: {message: {value: "null"}}` lower to literals, a `value` string
  containing `${` (e.g. `{value: "Got ${header.h}"}`) lowers to a Simple
  expression, and each selector form lowers to its per-form expression

#### Scenario: js and minijinja log message selectors lower to their languages

- **GIVEN** `log: {message: {js: "exchange.id"}}` and
  `log: {message: {minijinja: "{{ body }}"}}`
- **WHEN** the route file is loaded (both entry points)
- **THEN** each config lowers to the per-form expression with language `js`
  (respectively `minijinja`) — the new keys are accepted at the
  `log.message` position alongside its existing selector forms
