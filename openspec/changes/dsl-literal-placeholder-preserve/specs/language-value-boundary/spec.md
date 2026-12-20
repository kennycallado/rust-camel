# dsl-literal-placeholder-preserve — language-value-boundary delta

## MODIFIED Requirements

### Requirement: Simple template expressions preserve literal text

`SimpleLanguage::create_expression` SHALL parse its source in TEMPLATE mode.
In template mode the source is literal text plus `${...}` interpolation slots
only. Characters and words outside a slot — including `=`, `<`, `>`, `!`,
`&&`, `||`, `contains`, `null`, `true`, `false`, single and double quotes, and
whitespace — SHALL be preserved verbatim (except for the two template escapes
defined below) and SHALL NOT be re-parsed as
predicate grammar. The whole source SHALL be outer-trimmed first so a YAML
block scalar's trailing newline is absorbed; whitespace inside the source SHALL
be preserved. An empty (after trim) source SHALL be a parse error. The
unclosed-`${` rule takes precedence over the raw-literal rule: a source
whose scan recognizes an unescaped `${` that is never closed is governed by
the unclosed rule, not classified as a raw literal. An unclosed `${` (an
unescaped opener recognized by the scan) SHALL always be a parse error:
creation
SHALL fail with a message naming the construct (`unclosed interpolation`) and
the byte offset of the `${` in the trimmed source. An empty (or
whitespace-only) slot (`${}`) SHALL be a parse error naming the empty
interpolation. A `${` inside slot content (nested interpolation) SHALL be a
parse error. Literal `$`, `{`, and `}` outside a `${` remain verbatim text.

Template mode has exactly two escapes. The escapes are recognized ONLY during
a single left-to-right pass over the outer-trimmed source, in literal text
outside slots, checked backslash-first, and only as non-overlapping matches
at the current cursor; text already emitted by an escape is never rescanned.
The sequence `\\` SHALL collapse to a single literal `\`;
this is a deliberate compatibility break: a template that authored `\\`
intending two literal backslashes now renders one. The 3-character sequence
`\${` SHALL render the two characters `${` as literal text — it SHALL NOT
open a slot and SHALL NOT trigger the unclosed-`${` error. A single `\`
before any other character SHALL stay verbatim and SHALL NOT consume or
protect the character after it, so that character is processed normally:
`\\${header.h}` renders a literal `\` followed by a live `header.h` slot,
while `\${header.h}` renders the literal text `${header.h}`. A trailing `\`
SHALL stay verbatim. The escape product is literal text, never a template
slot. The two escapes make the template decoder the exact inverse of the
env-interpolation walk's encoder (the dsl capability's "Route-value
positions preserve substituted literal `${...}`" requirement), which doubles
backslashes and escapes `${` in inserted values under protected value-source
positions, so a walk-inserted escape product decodes back exactly. An
unclosed interpolation is defined as an UNESCAPED `${` recognized by
the scan whose slot is never closed; an escaped `\${` is never an unclosed
interpolation. The unclosed error's byte offset SHALL be the offset of the
`${` in the trimmed, undecoded source (offsets do not account for escape
collapse). The whole-slot rule is unchanged: a source that is exactly one
UNESCAPED `${...}` slot spanning the trimmed source keeps its native value;
`\${header.h}` is literal text and `\\${header.h}` is a mixed template, and
neither takes the whole-slot path. The new template-mode escapes apply only
to the template-mode literal scan: slot content and predicate mode do NOT
gain them, and predicate mode keeps its own existing quoted-string escape
conventions (a `\\` inside a predicate double-quoted string still decodes to
a single `\`). `$$` SHALL remain a non-escape.
"Simple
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

#### Scenario: Double backslash collapses to one literal backslash

- **GIVEN** an expression created from `C:\\tmp\\out` (template mode, no
  slot), evaluated with any exchange
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the string `C:\tmp\out`; an authored `\\` in a
  template SHALL collapse to a single `\` (compatibility break)

#### Scenario: Escaped dollar-brace renders a literal slot token

- **GIVEN** an expression created from `\${header.h}` with header `h` equal to
  `B`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the literal string `${header.h}`; no slot SHALL
  be opened and no lookup SHALL be performed

#### Scenario: Escaped dollar-brace never opens a slot and never errors

- **GIVEN** expression sources `\${}`, `\${`, and `pre \${ post`
- **WHEN** each expression is created and evaluated
- **THEN** no creation error SHALL occur (no empty-slot error, no
  unclosed-interpolation error) and the results SHALL be the literal strings
  `${}`, `${`, and `pre ${ post`

#### Scenario: Doubled backslash before a slot keeps the slot live

- **GIVEN** an expression created from `\\${header.h}` with header `h` equal
  to `B`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the string `\B` — a literal `\` rendered from
  the `\\` escape followed by the LIVE `header.h` slot value

#### Scenario: Lone backslash before any other character stays verbatim

- **GIVEN** expression sources `\x`, `\$`, `\{`, `a\ b`, and `x\`
- **WHEN** each expression is created and evaluated
- **THEN** the results SHALL contain the backslash verbatim and the next
  character processed normally: `\x` SHALL be `\x`, `\$` SHALL be `\$`, `\{`
  SHALL be `\{`, `a\ b` SHALL be `a\ b` (the interior space survives the
  outer trim), and `x\` SHALL be `x\` (the trailing backslash stays)

#### Scenario: Unclosed slot after a double-backslash escape is a parse error at the raw offset

- **GIVEN** an expression source `é\\${` (the `é` is two bytes; the trimmed,
  undecoded source is six bytes)
- **WHEN** the expression is created
- **THEN** creation SHALL fail with a parse error naming
  `unclosed interpolation` at byte offset `4` — the offset of the unescaped
  `${` in the trimmed, undecoded source; the preceding `\\` escape emits one
  literal `\` and does not protect the slot opener

#### Scenario: Triple backslash before a slot token composes the two escapes

- **GIVEN** an expression source `\\\${x` (three backslashes, then `${`,
  then `x`)
- **WHEN** the expression is created and evaluated
- **THEN** the result SHALL be the literal string `\${x` — the scan consumes
  `\\` (rendering one `\`) and then `\${` (rendering `${`) as non-overlapping
  matches at the cursor, with no rescanning; no slot SHALL be opened and no
  unclosed error SHALL occur

#### Scenario: Escaped literal text between live slots

- **GIVEN** an expression created from `${header.a} \${b} ${header.c}` with
  header `a` equal to `1` and header `c` equal to `2`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the string `1 ${b} 2` — the escaped token
  renders literally between the two live slots

### Requirement: Simple expressions treat whole literals as raw text

An expression source with no `${...}` slot SHALL evaluate to the raw source
text, after template-mode escape processing: the value is the source with the
two template escapes already applied — each `\\` and `\${` match consumed by
the scan (non-overlapping matches at the current cursor) applies once: a
consumed `\\` renders one `\` and a consumed `\${` renders `${`; with three
backslashes before `${`, the scan consumes `\\` and then `\${` and renders
`\${` without rescanning. Quoting, boolean words, numbers, and `null` SHALL NOT be
interpreted as literals of another type. This is a deliberate value-expression
semantic; the predicate grammar is unchanged. `$$` is NOT a Simple-template
escape:
At the Simple source level, after substitution, `$${header.h}` is a literal
`$` followed by the live `${header.h}` slot, not a literal `${header.h}`.
In a route file, the env pass first turns `$$` into `$`: `$${header.h}`
reaches Simple as the whole slot `${header.h}` and retains its native value.
To render `$` plus a slot from a route file, write `$$$${header.h}`.
A literal `${...}` is produced by the template-mode `\${` escape — authored
directly, or inserted by the env-interpolation tree walk under a protected
value-source position (the dsl capability's "Route-value positions preserve
substituted literal `${...}`" requirement) — or through a path that does not
run the template gate: a nested literal (not gated) or an explicit script
string.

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
`${...}` slot in such a bare string SHALL NOT reach the Exchange as
literal text. The exception is interpolation-inserted literal-intent text: a
`\${`-escaped sequence produced by the env-interpolation tree walk under a
protected value-source position (the dsl capability's "Route-value positions
preserve substituted literal `${...}`" requirement) SHALL reach the Exchange
as the literal `${...}` text through the template-mode backslash escape —
except when the walk's length guard leaves a scalar unprotected (an encoded
scalar that would exceed Simple's source length limit keeps today's raw
semantics, so no new load-time rejection is introduced).
`set_header_if_absent` shares `SetHeaderStep` and
`parse_value_source` but is produced by REST lowering, not authored directly
(`#[serde(skip_deserializing)]`); its `value` is gated through the same helper. This covers both the bare scalar form
(`set_body: "Got ${header.h}"`) and the object `value:` form
(`set_body: {value: "Got ${header.h}"}`); both SHALL compile through one shared
helper, used by the bare body and transform arms and by `parse_value_source`
for the header/property/log value forms. A top-level bare string without a
`${...}` slot SHALL remain a literal value, and its `\\` escape sequences
SHALL be decoded so a backslash-only substituted value reaches the Exchange
with a single backslash. A string **nested inside an object
or array literal** SHALL remain literal, gate or no gate, and its protected
`\${` / `\\` sequences SHALL be decoded with the same template-mode escapes
so the literal text survives. The same helper SHALL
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
