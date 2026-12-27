## MODIFIED Requirements

### Requirement: Environment and job-argument substitutions are trusted
Route-source substitution SHALL handle `${env:NAME}` ONLY and SHALL fail
closed for an unescaped `${arg:NAME}`. `${arg:NAME}` is NOT substituted on the
route path: the tree walk passes an empty argument lookup and fails closed
(`camel-dsl/src/env_interpolation.rs`,
`interpolate_env_tree_with_provenance` calls `interpolate_value(..., &|_| None,
...)`), so an unescaped `${arg:NAME}` in a route source SHALL fail to load. Job
arguments SHALL be substituted only on the `camel-cli` job execution/send path
(`crates/camel-cli/src/commands/job/document.rs`, `interpolate_with_args`).
Substituted text is trusted operator configuration (ADR-0032); a `${...}` token
it introduces MAY be interpreted as a template slot. The `$${...}` escape form
(`$${env:X}` / `$${arg:X}`) emits the literal text `${...}`, which the template
gate then treats as a `lang:` slot.

Substitution SHALL NOT carry provenance into the template gate: substituted
text is template-active and SHALL be handled byte-identically to authored text
at the same position. To keep a literal `${...}` in a template-gated position,
the text the gate sees SHALL carry the Simple template escape `\${`: in a route
file the author writes `\$${env:NAME}` (the env pass yields `\${env:NAME}`;
Simple renders the literal `${env:NAME}`), and inside an environment value or
job argument the value author writes `\${...}`. In a double-quoted YAML scalar
the backslash is written `\\`. Positions outside the template gate (endpoint
URIs, route ids, `simple:` selectors) are verbatim: there `$${env:NAME}` already
yields the literal `${env:NAME}`, and an added `\` stays in the value.

#### Scenario: env value equal to a slot becomes a slot
- **GIVEN** an environment variable `NAME` whose value is `${header.h}`, and a
  step `set_body: "Hello ${env:NAME}"` with header `h` equal to `B`
- **WHEN** the route is compiled and the step runs
- **THEN** the compiled value source SHALL be a Simple template
  `Hello ${header.h}` and the body SHALL be `Hello B`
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
- **THEN** the escape SHALL yield the literal text `${env:NAME}`, the template
  gate SHALL treat it as a `lang:expr` slot, the route SHALL compile, and at
  runtime the step SHALL fail with `Language 'env' not found` (use \$${env:NAME} for a literal)
#### Scenario: author escape keeps an env token literal
- **GIVEN** an environment variable `NAME` whose value is `B`, and a
  single-quoted step `set_body: '\$${env:NAME}'`
- **WHEN** the route is compiled and the step runs
- **THEN** the substituted scalar SHALL be `\${env:NAME}` and the body
  SHALL be the literal `${env:NAME}`
#### Scenario: env value with a Simple escape stays literal
- **GIVEN** an environment variable `NAME` whose value is `x\${foo}y`, and a
  step `set_body: '${env:NAME}'`
- **WHEN** the route is compiled and the step runs
- **THEN** the route SHALL load without an `unrecognized token` error and
  the body SHALL be the literal `x${foo}y`
