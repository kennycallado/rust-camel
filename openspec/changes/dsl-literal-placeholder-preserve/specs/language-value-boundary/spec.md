## MODIFIED Requirements

### Requirement: Environment and job-argument substitutions are trusted

Route-source substitution SHALL handle `${env:NAME}` ONLY and SHALL fail
closed for an unescaped `${arg:NAME}`. `${arg:NAME}` is NOT substituted on
the route path: the tree walk passes an empty argument lookup and fails
closed (`camel-dsl/src/env_interpolation.rs`,
`interpolate_env_tree_with_provenance` calls `interpolate_value(..., &|_| None,
...)`), so an unescaped `${arg:NAME}` in a route source SHALL fail to load. Job
arguments SHALL be substituted only on the `camel-cli` job execution/send path
(`crates/camel-cli/src/commands/job/document.rs`, `interpolate_with_args`).
Substituted text is trusted operator configuration (ADR-0032); at
UNPROTECTED positions (destination URIs, ids, selectors, the legacy
whole-text splice, the job path, route-template materialization) a
`${...}` token it introduces MAY be interpreted as a template slot. At
PROTECTED route-value positions (the value-source gate positions named by
the dsl requirement "Route-value positions preserve substituted literal
`${...}`"), a `${...}` token introduced by substitution, or produced by the
`$${...}` escape form, SHALL be rendered as literal text via the
per-span escape; an escape-forming join boundary SHALL fail the load per
the join rule. The `$${...}` escape form (`$${env:X}` / `$${arg:X}`) at a
protected position emits the literal text `${...}` on the wire.

#### Scenario: env value equal to a slot becomes a slot

- **GIVEN** an environment variable `NAME` whose value is `${header.h}`, and a
  step `set_body: "Hello ${env:NAME}"` with header `h` equal to `B`
- **WHEN** the route is compiled and the step runs
- **THEN** the body SHALL be the literal text `Hello ${header.h}` — data
  never assembles a live slot at a protected route-value position
  (SUPERSEDED by this change; the pre-change behavior — a live slot,
  wire `Hello B` — is pinned by `probe_4f_whole_scalar_slot_value` in
  `probe-log.md`)

#### Scenario: plain env value stays literal

- **GIVEN** an environment variable `NAME` whose value is `B`, and a step
  `set_body: "Hello ${env:NAME}"`
- **WHEN** the route is compiled
- **THEN** the compiled value source SHALL be the literal string `Hello B`
  (no `${` remains, so no template)

#### Scenario: unescaped route arg fails to load

- **GIVEN** a route source containing `set_body: "Hello ${arg:NAME}"`
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with an unresolved `NAME` error; `${arg:NAME}` is
  substituted only on the `camel-cli` job path

#### Scenario: escaped env literal becomes a slot and fails at runtime

- **GIVEN** a route source containing `set_body: "$${env:NAME}"` with `NAME`
  set to `B`
- **WHEN** the route is compiled and the step runs
- **THEN** the body SHALL be the literal text `${env:NAME}` — the escape
  product no longer compiles as a `lang:` slot at a protected route-value
  position (SUPERSEDED by this change; the pre-change behavior — compile
  success, runtime failure `Language 'env' not found` — is pinned by
  `probe_4a_dollar_dollar_env_token` in `probe-log.md`)

### Requirement: Bare top-level string value sources interpolate consistently

In a declarative route, a bare **top-level** string value source that
contains an AUTHORED `${...}` slot SHALL be compiled as a Simple template
expression, whichever verb carries it (`log:`, `set_body:`, `set_header.value`,
`set_header_if_absent.value`, `set_property.value`, `transform:`). An
AUTHORED `${...}` in such a bare string SHALL NOT reach the Exchange as
literal text (a `${...}` inserted by env/arg substitution is governed by
the dsl requirement "Route-value positions preserve substituted literal
`${...}`" and DOES reach the wire as literal text at protected positions).
`set_header_if_absent` shares `SetHeaderStep` and
`parse_value_source` but is produced by REST lowering, not authored directly
(`#[serde(skip_deserializing)]`); its `value` is gated through the same helper. This covers both the bare scalar form
(`set_body: "Got ${header.h}"`) and the object `value:` form
(`set_body: {value: "Got ${header.h}"}`); both SHALL compile through one shared
helper, used by the bare body and transform arms and by `parse_value_source`
for the header/property/log value forms. A top-level bare string without a
`${...}` slot SHALL remain a literal value. A string **nested inside an object
or array literal** SHALL remain literal, gate or no gate. The same helper SHALL
serve both the YAML and JSON route compilers, and `log:` SHALL keep compiling
its bare string to a Simple expression.

#### Scenario: bare log interpolates

- **GIVEN** a step `log: "Got ${header.h}"` with header `h` equal to `B`
- **WHEN** the route is compiled and the step runs
- **THEN** the message SHALL be `Got B`

#### Scenario: bare set_body interpolates

- **GIVEN** a step `set_body: "Got ${header.h}"` with header `h` equal to `B`
- **WHEN** the route is compiled and the step runs
- **THEN** the body SHALL be the text `Got B`

#### Scenario: object value form interpolates

- **GIVEN** a step `set_body: {value: "Got ${header.h}"}` with header `h`
  equal to `B`
- **WHEN** the route is compiled and the step runs
- **THEN** the body SHALL be the text `Got B`, compiled through the same
  shared helper as the bare scalar form

#### Scenario: bare set_header value interpolates

- **GIVEN** `set_header: {key: x, value: "Got ${header.h}"}` with header `h`
  equal to `B` and no explicit `simple:`
- **WHEN** the route is compiled and the step runs
- **THEN** header `x` SHALL be the string `Got B`

#### Scenario: plain literal is unchanged

- **GIVEN** a step `set_body: "order"` with no `${...}`
- **WHEN** the route is compiled
- **THEN** the value source SHALL remain a literal string `order`

#### Scenario: a formerly-literal template-looking string now fails to compile

- **GIVEN** a step `set_body: "echo ${HOME}"` (or a JS template payload such as
  `` set_body: "`${name}`" ``) intended as a literal string
- **WHEN** the route is compiled
- **THEN** compilation SHALL fail with an `unrecognized token` parse error
  (the top-level string is now gated and `${HOME}` is not a valid Simple atom).
  This is a BREAKING change; the commit carries `!:` or `BREAKING CHANGE:`

#### Scenario: nested literal is not gated

- **GIVEN** a step `set_body: {value: {nested: "${header.h}"}}` (or an
  equivalent JSON object literal)
- **WHEN** the route is compiled
- **THEN** the nested string SHALL remain the literal `"${header.h}"`; only a
  top-level string SHALL be gated

#### Scenario: JSON and YAML agree

- **GIVEN** the same route authored once in YAML and once in JSON, each with a
  bare top-level `set_body: "Got ${header.h}"`
- **WHEN** both are compiled to declarative routes
- **THEN** both SHALL produce a Simple template expression with the same source
