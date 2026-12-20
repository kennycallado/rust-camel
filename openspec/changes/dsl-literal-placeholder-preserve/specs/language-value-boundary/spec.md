# dsl-literal-placeholder-preserve — language-value-boundary delta

## MODIFIED Requirements

### Requirement: Simple template expressions preserve literal text

`SimpleLanguage::create_expression` SHALL parse its source in TEMPLATE mode.
In template mode the source is literal text plus `${...}` interpolation slots
only. Characters and words outside a slot — including `=`, `<`, `>`, `!`,
`&&`, `||`, `contains`, `null`, `true`, `false`, single and double quotes, and
whitespace — SHALL be preserved verbatim and SHALL NOT be re-parsed as
predicate grammar. The whole source SHALL be outer-trimmed first so a YAML
block scalar's trailing newline is absorbed; whitespace inside the source SHALL
be preserved. An empty (after trim) source SHALL be a parse error. The
unclosed-`${` rule takes precedence over the raw-literal rule: a source
containing an unclosed `${` is governed by the unclosed rule, not classified
as a raw literal. An unclosed `${` SHALL always be a parse error: creation
SHALL fail with a message naming the construct (`unclosed interpolation`) and
the byte offset of the `${` in the trimmed source. An empty (or
whitespace-only) slot (`${}`) SHALL be a parse error naming the empty
interpolation. A `${` inside slot content (nested interpolation) SHALL be a
parse error. Literal `$`, `{`, and `}` outside a `${` remain verbatim text.
Template mode SHALL define exactly two escape sequences, consumed before slot
detection: `\\` SHALL emit a literal `\`, and `\${` SHALL emit the
two-character text `${` into the surrounding literal run — the latter SHALL
NEVER open a slot or trigger the unclosed-interpolation error. Every other
backslash (including `\$` not followed by `{`) stays verbatim text. The
escapes apply in literal runs only — inside slot content they are not
recognized (slot content keeps today's grammar). The two escapes make the
template decoder the exact inverse of the env-walk's encoder (the dsl
capability's "Route-value positions preserve substituted literal `${...}`"
requirement), which doubles backslashes and escapes `${` in substituted
values. A source made only of literal runs (no live slot)
SHALL evaluate to its unescaped text — the same raw-literal rule as before,
with escapes resolved. "Simple
template mode" is Simple's own literal-plus-`${}` grammar; it is NOT the
MiniJinja template engine (ADR-0047) and NOT RouteTemplate JSON-tree
substitution (ADR-0008).

#### Scenario: Operator-looking text stays literal

- **GIVEN** an expression created from `Got -> ${header.h}` with header `h`
  equal to `B`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the string `Got -> B`; no numeric comparison
  SHALL be attempted

#### Scenario: Keyword-looking text stays literal

- **GIVEN** an expression created from `value is null: ${header.h}` with
  header `h` equal to `B`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the string `value is null: B`, preserving the
  word `null`

#### Scenario: Whitespace and quoting in literal text are preserved

- **GIVEN** an expression created from `${header.h} 3 items` with header `h`
  equal to `B`, and an expression created from `literal 'quoted' text`
- **WHEN** each expression is evaluated
- **THEN** the results SHALL be `B 3 items` and `literal 'quoted' text`
  respectively

#### Scenario: Angle-bracket literals do not fail

- **GIVEN** an expression created from `<order>${header.h}</order>` with header
  `h` equal to `B`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be `<order>B</order>` and no parse error SHALL be
  raised

#### Scenario: Outer trim absorbs a block-final newline

- **GIVEN** an expression source `"Got ${header.h}\n"` with header `h` equal to
  `B`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be `Got B`, with no trailing newline, and the
  internal space of `Got ` SHALL be preserved

#### Scenario: Empty template is a parse error

- **GIVEN** an expression source `""` or `"   "`
- **WHEN** the expression is created
- **THEN** creation SHALL fail with a parse error

<!-- openspec-scenario-ops
renamed: Unclosed slot after a valid slot is a parse error -> Unclosed slot is always a parse error
-->

#### Scenario: Unclosed slot is always a parse error

- **GIVEN** expression sources `Got ${body`, `${header.h} ${`, and `${`
- **WHEN** each expression is created
- **THEN** creation SHALL fail with a parse error whose message names
  `unclosed interpolation` and the byte offset of the offending `${` in the
  trimmed source (4, 12, and 0 respectively); an unclosed `${` SHALL NOT be
  treated as literal text in any position

#### Scenario: Empty slot is a parse error

- **GIVEN** expression sources `${}` and `${   }`
- **WHEN** each expression is created
- **THEN** creation SHALL fail with a parse error whose message names the
  empty interpolation

#### Scenario: Nested interpolation is a parse error

- **GIVEN** expression sources `${${header.a}}` and `${header.a${b}`
- **WHEN** each expression is created
- **THEN** creation SHALL fail with a parse error

#### Scenario: Backslash escape renders a literal placeholder

- **GIVEN** an expression created from `\${env:NAME}`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the literal string `${env:NAME}` — the escape
  never opens a slot, no `Language 'env' not found` failure occurs, and the
  whole-source raw-literal rule applies to the unescaped text

#### Scenario: Escaped and live slots mix

- **GIVEN** an expression created from `x\${foo}y${header.h}` with header `h`
  equal to `B`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the string `x${foo}yB` — the escaped sequence
  stays literal text while the unescaped `${header.h}` slot expands

#### Scenario: Escaped dollar-brace never triggers the unclosed rule

- **GIVEN** an expression created from `\${abc` (escape consumed, no closing
  brace follows)
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the literal text `${abc` — creation SHALL NOT
  fail with `unclosed interpolation` because the escaped sequence is not a
  slot

#### Scenario: Double backslash stays literal backslash plus a live slot

- **GIVEN** an expression created from `\\${header.h}` with header `h` equal
  to `B`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the string `\B` — the `\\` escape emits one
  literal `\` and the unescaped `${header.h}` slot stays live

#### Scenario: A lone backslash-dollar without a brace stays verbatim

- **GIVEN** an expression created from `price is \$5` (backslash-dollar, no
  brace) and from `C:\temp ${header.h}` with header `h` equal to `B`
- **WHEN** each expression is evaluated
- **THEN** the results SHALL be `price is \$5` and `C:\temp B` — a backslash
  that does not precede `{` after a `$`, or does not form `\\` or `\${`,
  stays verbatim and the live slot still expands

### Requirement: Simple expressions treat whole literals as raw text

An expression source with no `${...}` slot SHALL evaluate to the raw source
text. Quoting, boolean words, numbers, and `null` SHALL NOT be interpreted as
literals of another type. This is a deliberate value-expression semantic; the
predicate grammar is unchanged. `$$` is NOT a Simple-template escape:
At the Simple source level, after substitution, `$${header.h}` is a literal
`$` followed by the live `${header.h}` slot, not a literal `${header.h}`.
In a route file, the env pass first turns `$$` into `$`: `$${header.h}`
reaches Simple as the whole slot `${header.h}` and retains its native value.
To render `$` plus a slot from a route file, write `$$$${header.h}`.
A literal `${...}` in a template result is produced only through the
template-mode backslash escape `\${` — authored directly, or inserted by the
env-interpolation tree walk under a protected value-source position (the dsl
capability's "Route-value positions preserve substituted literal `${...}`"
requirement) — or through a path that does not run the template gate (a
nested literal, or an explicit script string).

#### Scenario: Quoted text keeps its quotes

- **GIVEN** an expression created from `'abc'`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the string `'abc'`, quotes included

#### Scenario: Boolean, number, and null words are raw text

- **GIVEN** expressions created from `true`, `42`, and `null`
- **WHEN** each is evaluated
- **THEN** the results SHALL be the strings `true`, `42`, and `null`
  respectively — not `Value::Bool`, `Value::Number`, or `Value::Null`

#### Scenario: Escapes are raw text

- **GIVEN** an expression created from `"a\n"`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the five-character source text `"a\n"`, not a
  string containing a newline

### Requirement: Bare top-level string value sources interpolate consistently

In a declarative route, a bare **top-level** string value source that contains a
`${...}` slot SHALL be compiled as a Simple template expression, whichever verb
carries it (`log:`, `set_body:`, `set_header.value`,
`set_header_if_absent.value`, `set_property.value`, `transform:`). An AUTHORED
`${...}` slot in such a bare string SHALL NOT reach the Exchange as literal
text. The exception is interpolation-inserted literal-intent text: a
`\${`-escaped sequence produced by the env-interpolation tree walk under a
protected value-source position (the dsl capability's "Route-value positions
preserve substituted literal `${...}`" requirement) SHALL reach the Exchange
as the literal `${...}` text through the template-mode backslash escape —
except when the walk's length guard leaves a scalar unprotected (an encoded
scalar that would exceed Simple's source length limit keeps today's raw
semantics, so no new load-time rejection is introduced). A top-level string
without a `${...}` slot SHALL remain a literal value, and its `\\` escape
sequences SHALL be decoded so a backslash-only substituted value reaches the
Exchange with a single backslash. A string **nested inside an object
or array literal** SHALL remain literal, gate or no gate, and its protected
`\${` / `\\` sequences SHALL be decoded with the same template-mode escapes so
the literal text survives.
`set_header_if_absent` shares `SetHeaderStep` and
`parse_value_source` but is produced by REST lowering, not authored directly
(`#[serde(skip_deserializing)]`); its `value` is gated through the same helper. This covers both the bare scalar form
(`set_body: "Got ${header.h}"`) and the object `value:` form
(`set_body: {value: "Got ${header.h}"}`); both SHALL compile through one shared
helper, used by the bare body and transform arms and by `parse_value_source`
for the header/property/log value forms. The same helper SHALL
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

### Requirement: Environment and job-argument substitutions are trusted

Route-source substitution SHALL handle `${env:NAME}` ONLY and SHALL fail
closed for an unescaped `${arg:NAME}`. `${arg:NAME}` is NOT substituted on the
route path: the tree walk passes an empty argument lookup and fails closed
(`camel-dsl/src/env_interpolation.rs`,
`interpolate_env_tree_with_provenance` calls `interpolate_value(..., &|_| None,
...)`), so an unescaped `${arg:NAME}` in a route source SHALL fail to load. Job
arguments SHALL be substituted only on the `camel-cli` job execution/send path
(`crates/camel-cli/src/commands/job/document.rs`, `interpolate_with_args`).
Substituted text is trusted operator configuration (ADR-0032). Under the
protected value-source positions of the tree walk (the dsl capability's
"Route-value positions preserve substituted literal `${...}`" requirement),
interpolation-inserted `${...}` text — the product of the `$${env:X}` /
`$${arg:X}` escape forms and `${` sequences inside a substituted value — SHALL
be emitted as the Simple-language `\${` escape, so a substituted literal
`${...}` SHALL reach the Exchange as literal text instead of a template slot
(rc-luew6; this supersedes the earlier rc-yhvag deferral under which the
template gate treated the escape product as a `lang:` slot and the step failed
at runtime with `Language 'env' not found`), except when the walk's length
guard leaves a scalar unprotected — an encoded scalar that would exceed
Simple's source length limit keeps today's raw semantics, so no new
load-time rejection is introduced. On the legacy whole-text splice
and the job path, a `${...}` token the substitution introduces keeps today's
behavior: the escape product reaches the template gate as a `lang:` slot.

#### Scenario: env value equal to a slot becomes a slot

Supersession note (rc-luew6): before this change the substituted slot stayed
live and rendered `Hello B`. Value content is data: every `${...}` inside a
substituted value now stays literal under a protected value-source position.

- **GIVEN** an environment variable `NAME` whose value is `${header.h}`, and a
  step `set_body: "Hello ${env:NAME}"` with header `h` equal to `B`
- **WHEN** the route is compiled and the step runs
- **THEN** the compiled value source SHALL be a Simple template and the body
  SHALL be the literal text `Hello ${header.h}` — the header value is NOT
  read and the slot is NOT evaluated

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

Supersession note (rc-luew6): before this change the escape product reached
the template gate as a `lang:` slot and the step failed at runtime with
`Language 'env' not found`. The walk now emits the protected `\${` form.

- **GIVEN** a route source containing `set_body: "$${env:NAME}"` with `NAME`
  set to `B`
- **WHEN** the route is compiled and the step runs
- **THEN** the escape SHALL yield the protected `\${env:NAME}` source form,
  the route SHALL compile, and the body SHALL be the literal text
  `${env:NAME}` — no `Language 'env' not found` failure occurs
