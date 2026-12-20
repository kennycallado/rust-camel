## ADDED Requirements

### Requirement: Static directory declarations are placement-checked

The compiler SHALL collect a `static_dir`/`staticDir` tree declaration only
at document positions the runtime route parser tolerates a free-form map —
the `parameters` map of a route, of a `to`/`wire_tap`/`enrich`/
`poll_enrich` step, or of an `enrich`/`poll_enrich` full config; a REST
operation's `parameters` map; a REST response's `headers` map; or a
`security_policy`/`marshal`/`unmarshal` `config` map.
At string-valued slots (route and step `parameters` maps,
`security_policy.config`) the declaration SHALL be a single root-relative
path string; a list or mapping value there is rejected as a type error
(the route parser rejects non-string parameter values at load). At
JSON-valued slots (a REST operation's `parameters`, a REST response's
`headers`, `marshal.config`, `unmarshal.config`) a string or a list of
path strings is accepted at any nesting depth. The compiler SHALL reject
the declaration at compile time — naming the authored key, the asset
class, the denied position, the permitted shape, and a valid authoring
example — wherever the runtime parser would reject the document because of
that key: an unknown mapping field, a non-string value in a string-valued
map, an unknown key in a bare `set_body`/`transform` value-source object
(a bare object is never a literal body and is rejected at load with the
unknown keys named), or a `templated_routes[].parameters` declaration
(template resolution rejects undeclared instance parameters and the
declaring template may live in another document, so compile rejects the
declaration fail-closed). Subtrees the parsers treat as opaque payload
data — `set_header`/`set_property` values, `set_body`/`transform` wrapped
`value` mappings and non-object literals, `throw.data`, REST request and
response schemas, `unmarshal.schema`, MCP tool `input_schema` objects, job
`execute.send.body`, `execute.send.headers`, and the whole job `args:`
subtree (its keys are argument names, not asset positions), and every
position nested inside them — remain ordinary document data: not collected
and not rejected. Root-relative paths and the absence of dynamic
placeholders remain required at every accepted position, and the working
authoring shape — a static tree declared inside a route step's free-form
`parameters` map — SHALL keep compiling.

#### Scenario: Document-level static_dir fails at compile time

- **GIVEN** a route document with a document-level `static_dir` key
- **WHEN** compilation runs
- **THEN** it exits 2 with a compile error naming `static_dir`, the static
  directory class, the denied position, the permitted parameters shape,
  and a valid authoring example, and no artifact is produced (the runtime
  route parser would reject the unknown field at boot)

#### Scenario: Route-level staticDir fails at compile time

- **GIVEN** a route document whose route mapping carries a direct
  `staticDir` key beside `id` and `from`
- **WHEN** compilation runs
- **THEN** it exits 2 with the same compile-time rejection naming
  `staticDir` and the permitted shape, and no artifact is produced

#### Scenario: Step-level static_dir fails at compile time

- **GIVEN** a step mapping carrying `static_dir` directly beside its step
  key (not inside a `parameters` map)
- **WHEN** compilation runs
- **THEN** it exits 2 with the compile-time rejection and no artifact is
  produced

#### Scenario: Bare set_body object with static_dir fails at compile time

- **GIVEN** a route with `set_body: { static_dir: www }` (no `value`
  sibling — the bare value-source object)
- **WHEN** compilation runs
- **THEN** it exits 2 with the compile-time rejection, because the parser's
  lowering rejects the bare object naming the unknown `static_dir` key at
  load

#### Scenario: Templated-route parameters fail closed

- **GIVEN** a document whose `templated_routes` instance declares
  `parameters: { static_dir: www }`
- **WHEN** compilation runs
- **THEN** it exits 2 with the compile-time rejection, because template
  resolution rejects undeclared instance parameters and the declaring
  template may live in another document, so compile-time verification of
  boot-validity is impossible

#### Scenario: Job argument named static_dir is not a declaration

- **GIVEN** a job document whose top-level `args:` map declares
  `static_dir: { default: www }` (an argument name under the identifier
  grammar)
- **WHEN** compilation runs
- **THEN** compilation succeeds, no static asset is embedded, and the
  argument declaration passes through as ordinary job data

#### Scenario: List value in a string-valued parameters map fails closed

- **GIVEN** a route whose `to` step declares
  `parameters: { static_dir: [a, b] }`
- **WHEN** compilation runs
- **THEN** it exits 2 naming the string-value rule (each tree in its own
  scalar entry), because the route parser rejects non-string parameter
  values at boot

#### Scenario: Route parameters map stays green

- **GIVEN** a route document declaring `static_dir` as a single string
  inside the route's own free-form `parameters` map
- **WHEN** compilation runs
- **THEN** it succeeds and embeds the static tree exactly as a step
  `parameters` declaration does

#### Scenario: Opaque payload data is not a declaration

- **GIVEN** a route with a `set_header` step whose `value` mapping carries
  a `static_dir` key
- **WHEN** compilation runs
- **THEN** compilation succeeds, no static asset is embedded, and the value
  passes through as ordinary payload data (the parser tolerates any key
  inside a JSON value)

#### Scenario: Job payload and MCP tool schema are not declarations

- **GIVEN** a job document whose `execute.send.body` mapping carries a
  `static_dir` key, and a route whose MCP tool `input_schema` object
  carries a `static_dir` key
- **WHEN** compilation runs
- **THEN** both documents compile successfully with no static asset
  embedded for those keys (payload data, tolerated by their parsers)

#### Scenario: Step parameters shape keeps compiling

- **GIVEN** the working authoring shape — `static_dir` inside a route
  step's free-form `parameters` map
- **WHEN** compilation runs
- **THEN** it succeeds and the deterministic-expansion, symlink
  fail-closed, and nested-tree dedupe semantics are unchanged
