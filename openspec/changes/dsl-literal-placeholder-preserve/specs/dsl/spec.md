# dsl-literal-placeholder-preserve — dsl delta

## ADDED Requirements

### Requirement: Route-value positions preserve substituted literal `${...}`

Route-source env/arg interpolation (the YAML and JSON tree walks) SHALL mark
interpolation-produced literal-intent `${...}` text with the Simple-language
backslash escape, but ONLY at protected positions whose decoder is the bare
top-level string value gate (or an always-Simple field), ONLY in LITERAL
RUNS — never inside an authored `${...}` slot region, where slot content
keeps today's grammar (canon) — and with span awareness so that no inserted
span can assemble a live slot across a literal-run boundary AND no protected
scalar is rejected where the unprotected path is accepted. The encoder SHALL
double interior backslashes and escape `${` in inserted values and SHALL
emit the product of a `$${env:X}` / `$${arg:X}` escape as `\${env:X}` /
`\${arg:X}` (with the seam rules below), so the template-mode escapes (`\\`,
`\${`) decode span content back exactly. The protected positions are:

- the bare string scalar of `set_body` / `transform`, their bare SEQUENCE
  child (a bare literal array is a Literal-branch body), and their `value`
  child subtree (including nested object/array literal strings);
- the `value` child subtree of `set_header` and `set_property`;
- the bare string scalar of `log`, and its `message` child (bare scalar or
  `value` wrapper).

Verb names SHALL be recognized ONLY as DIRECT keys of a STEP mapping — an
element mapping of a step list — and a step-list key SHALL trigger step
scoping ONLY inside a RECOGNIZED step container: the route objects and the
clause/config structs that own step-list fields (`steps` under route,
on-exception, loop, predicate-block, do-try, catch-clause, finally, split,
multicast, transacted, idempotent-consumer, throttle, load-balance, and
REST-operation objects; `fallback` under circuit-breaker; `otherwise` under
choice; `on_miss` under cache; `steps` under MCP tool and MCP resource
objects, whose pipelines are lowered into real routes). Every other descent
— a `throw` step's `data` object (whose keys, including a `steps` key, are
diagnostic data), endpoint `parameters` maps, the route-level `parameters`
map, value-source config objects, or any non-container mapping — SHALL treat
step-list and verb names as ordinary unprotected fields. Within a
value-source or log-message mapping, ONLY the `value` key (and the
`message` key under `log`) descends protected; the selector fields
(`source_file`, `simple`, `source`, `language`, `rhai`, `js`, `jsonpath`,
`xpath`, `minijinja`) and the `key`/`name` and `level` siblings SHALL keep
byte-identical interpolation output (raw `${...}` text). Destination URIs,
route ids, mapping keys (authored and interpolated), and all non-value
fields SHALL keep byte-identical output. `set_header_if_absent` SHALL NOT be
a protected walk position (it is REST-generated after the walk, never
authored); its gate-side lowering is unchanged. RouteTemplate materialization
(`template/materializer.rs`) SHALL keep today's semantics at the PATH level:
it substitutes parameters and parses without ever running env interpolation,
so materialized bodies reach the gate unprotected. Protection SHALL be
sticky within a protected subtree, SHALL ignore sequence indices (covering
nested step positions at any depth), and SHALL NOT leak to sibling or
unrelated fields.

Under protection the walk SHALL process each token-bearing protected scalar
as follows. First it SHALL mask authored `\${` sequences out of the scanner
with EXACTLY the template decoder's literal-run scan order — one
left-to-right pass where an authored `\\` pair consumes both backslashes
unmasked, a `\${` at the cursor in a literal run is masked, and an UNESCAPED
`${` opens a SLOT REGION ending at the first `}` (the decoder's own rule)
inside which NOTHING is masked and the scanner keeps interpolating tokens
exactly as today (slot content keeps today's grammar) — and SHALL restore
the masked sequences verbatim afterwards. A mask consumed by scanner
selection (a lookup value chosen over a masked default) simply ceases to
exist; a mask surviving into a selected default product SHALL be restored
wherever it lands. Authored `\${` in a literal run is kept intact (hidden
from the scanner, restored verbatim, decoded once by the template decoder)
and never double-escaped — the encoder only ever rewrites marked inserted
spans in literal runs, never authored text and never slot content. The mask
is deliberately NARROW: exactly `\` `$` `{` at the cursor, nothing else —
token delimiters stay visible, so a default value ending in a backslash
(`${env:NAME:-C:\}`) SHALL keep resolving exactly as today, and `\$` pairs
not followed by `{` SHALL stay untouched. Second, the scanner SHALL run with
inserted spans marked (escape products, `$$` products, and substituted
values), and SHALL screen LOOKUP-resolved text: a resolved value carrying a
marker codepoint SHALL abort protection for that scalar (today's exact
unprotected output), so marker codepoints can never enter from data. Third,
a post-pass SHALL apply the template decoder's own scan order to the
assembled result as an event stream of emitted characters and span
boundaries — empty spans contribute nothing, adjacent characters SHALL be
classified with their origin ACROSS empty spans, and slot regions (an
unescaped authored `${` up to the first `}`) are tracked on the assembled
text exactly as the decoder sees them — with these rules: an inserted span
inside a slot region SHALL be emitted RAW verbatim (byte-identical to
today's output, where substituted slot content keeps today's grammar); in a
literal run, an inserted span whose content starts with `${` SHALL be
emitted with the `\${` escape when the authored backslash run immediately
before it is EVEN, and WITHOUT the escape (raw `${`) when that run is ODD —
the authored lone backslash then serves as the escape and the rendering
stays byte-identical to the unprotected path; the TRAILING backslash run of
an inserted span SHALL be emitted RAW (undoubled), so a substituted value
ending in `\` keeps today's exact outcome beside an authored `${...}` slot —
an odd run escapes the authored slot to literal text and an even run keeps
today's live-slot behavior — while interior backslashes are doubled (a
declared data-fidelity change that strictly adds escaping and can never
introduce a rejection); an inserted span whose content ends with `$`
followed (across empty spans) by a `{` SHALL emit a `\` escape prefix on
that final `$` when the boundary is not both-authored-intent — the prefix
fires when the `{` opens an INSERTED span (whatever the `$` origin) and
when a data (`substituted-value`) `$` precedes an authored `{` — while a
`$$`-product `$` followed by AUTHORED `{` SHALL keep today's live-slot
behavior byte-for-byte (the canon route-file rule: `$${header.h}` reaches
the wire as a literal `$` plus the live `${header.h}` slot); the inserted
`\` is consumed by the resulting `\${` escape, so the value's `$` still
renders and no data is lost. The scanner itself is untouched, keeping the
camel-lint SYNC and all unprotected paths byte-identical. Reserved-sequence
notes: authored `\${slot}` renders literally since the template-mode escapes
landed — B never breaks it and never masks inside slots; an authored lone
backslash before an escape product or a substituted value keeps today's
exact rendering; an authored even backslash run before an escape product
renders the literal where today it assembled a live slot (a failure class).
When a protected scalar's encoded form would exceed Simple's source length
limit, the walk SHALL re-run that scalar unprotected (today's raw semantics,
including today's over-limit rejection if the raw form also exceeds the
limit) — no NEW load-time rejection is introduced. The value gate SHALL
decode the two template escapes on its literal branch wherever that branch
is the final decoder: a top-level string without `${` (including a
backslash-only substituted value), and nested object/array literal string
leaves recursively — the string elements of a bare literal array included —
so substituted backslashes reach the Exchange as a single `\`. A top-level
string containing `\${` contains `${` and takes the Simple branch, where the
landed template decoder consumes the escape — the gate adds no decode there.
Authored `${...}` text in a protected scalar SHALL NOT be rewritten: a
directly authored unknown slot SHALL keep today's failure at Simple
expression creation (`unrecognized token` for a bare-word atom, surfaced
through route compilation), and normal Simple slots SHALL keep expanding.
The legacy whole-text splice (`interpolate_env_with`), the JSON repair
splice, and the `camel-cli` job path (`interpolate_with_args`) SHALL keep
today's byte-identical semantics (no protection on the fallback/job paths).
A whole-scalar `${env:...}` substitution whose value is a clean integer SHALL
keep today's typed-probe coercion (protection fires only when the
substituted text contains `${` or `\`, which no clean integer does).

#### Scenario: escape product stays literal on the wire

- **GIVEN** a route file with `- set_body: '$${env:NAME}'` and an injected
  lookup that resolves `NAME` to `B`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be the literal text `${env:NAME}` — the route
  compiles and no `Language 'env' not found` failure occurs

#### Scenario: env value containing a placeholder stays literal on the wire

- **GIVEN** a route file with `- set_body: 'x=${env:NAME}'` and an injected
  lookup that resolves `NAME` to `x${foo}y`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be the literal text `x=x${foo}y` — the substituted
  value is data, not a template

#### Scenario: value text containing backslash-dollar round-trips exactly

- **GIVEN** a route file with `- set_body: '${env:NAME}'` and an injected
  lookup that resolves `NAME` to `a\${b}c`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be the literal text `a\${b}c` — the encoder doubles
  the value's interior backslash and escapes its `${`, and the template
  escapes decode the pair back exactly

#### Scenario: backslash-only substituted value loses its doubling

- **GIVEN** a route file with `- set_body: 'p=${env:NAME}'` and an injected
  lookup that resolves `NAME` to `C:\tmp`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be the literal text `p=C:\tmp` — the encoded
  `C:\\tmp` carries no `${`, takes the value gate's literal branch, and the
  doubled backslash decodes to one

#### Scenario: authored backslash-escaped env token survives a slot-shaped value

- **GIVEN** a route file with `- set_body: '\${env:NAME}'` (single-quoted
  YAML — the backslash is literal) and an injected lookup that resolves
  `NAME` to `${header.h}`, with header `h` equal to `B`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be the literal text `${env:NAME}` — the authored
  `\${` sequence masks the token from the scanner (no substitution fires),
  and the template decoder renders it literally; the slot-shaped value is
  never read and no live slot is created

#### Scenario: authored lone backslash before an escape product stays byte-identical

- **GIVEN** a route file with `- set_body: '\$${env:NAME}'` (authored
  backslash, then the `$$` escape token) and an injected lookup that
  resolves `NAME` to `B`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be the literal text `${env:NAME}` — the authored
  lone backslash serves as the template escape for the raw-emitted product
  (odd-run rule), byte-identical to today's rendering, and no live slot is
  assembled

#### Scenario: inserted dollar plus slot-shaped value cannot assemble a slot

- **GIVEN** a route file with `- set_body: '$$${env:NAME}'` (authored `$$`,
  then the token) and an injected lookup that resolves `NAME` to
  `{header.h}`, with header `h` equal to `B`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be the literal text `${header.h}` — the inserted
  `$` receives the escape prefix (the boundary's `{` is inserted data) and
  the assembled boundary decodes literally; the header is NOT read and no
  live slot is created

#### Scenario: canon dollar-dollar header slot stays live

- **GIVEN** a route file with `- set_body: '$${header.h}'` (authored `$$`
  before an AUTHORED slot) with header `h` equal to `B`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be `$B` — the `$$` product is authored-intent
  text and the following `{` is authored, so no escape prefix fires and the
  canon route-file behavior (a literal `$` plus the live header slot) is
  preserved byte-for-byte

#### Scenario: inserted dollar assembles nothing across an empty span

- **GIVEN** a route file with `- set_body: '$$${env:EMPTY}${env:N}'` (two
  tokens separated by nothing) with an injected lookup resolving `EMPTY` to
  the empty string and `N` to `{header.h}`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be the literal text `${header.h}` — the empty
  span between the two products is skipped in the seam classification, so
  the inserted `$` still sees the slot-shaped value and no live slot is
  assembled

#### Scenario: substitution inside an authored quoted slot compiles like today

- **GIVEN** a route file with `- set_body: '${"${env:VALUE}"}'` (an authored
  slot whose quoted content carries an env token) and an injected lookup
  that resolves `VALUE` to `a\"b`
- **WHEN** the route loads
- **THEN** the route SHALL compile exactly as today — the substituted text
  inside the slot region is emitted raw (the literal-run escapes never
  apply inside slot content), so the slot's quoted string parses and no
  doubled backslash corrupts it

#### Scenario: authored backslash escape inside a slot keeps interpolating

- **GIVEN** a route file with `- set_body: '${"a\${env:VALUE}b"}'` (the
  `\${` sequence sits inside the slot's quoted content) and an injected
  lookup that resolves `VALUE` to `n`
- **WHEN** the route loads
- **THEN** the route SHALL compile exactly as today — the mask never applies
  inside a slot region, so the scanner still substitutes the token after the
  backslash and the slot content is `${"a\nb"}` as before this change

#### Scenario: value ending in a backslash escapes a following authored slot exactly as today

- **GIVEN** a route file with `- set_body: '${env:SLASH}${header.h}'`, an
  injected lookup resolving `SLASH` to `x\`, and header `h` equal to `B`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be the literal text `x${header.h}` — the value's
  trailing backslash is emitted raw (undoubled), so the authored
  `${header.h}` is escaped to literal text exactly as today and the header
  is NOT read; the route compiles with no new rejection

#### Scenario: value backslash beside an unknown authored slot keeps the route compiling

- **GIVEN** a route file with `- set_body: '${env:SLASH}${unknown}'` and an
  injected lookup resolving `SLASH` to a single backslash
- **WHEN** the route loads
- **THEN** the route SHALL compile and the body SHALL be the literal text
  `${unknown}` — the raw trailing run keeps main's escape behavior; no NEW
  expression-creation failure is introduced (doubling the run would turn
  main's literal into a live unknown slot and a compile error)

#### Scenario: default ending in a backslash keeps resolving

- **GIVEN** a route file with `- set_body: '${env:NAME:-C:\}'` and no
  injected value for `NAME`
- **WHEN** the route loads and the step runs
- **THEN** the default SHALL resolve exactly as today and the body SHALL be
  the literal text `C:\` — the mask hides no token delimiter (the `\}`
  pair is not a `\${` sequence) and the trailing backslash run is emitted
  raw, reaching the wire as a single `\`

#### Scenario: substituted value ending in a dollar before an authored brace hardens

- **GIVEN** a route file with `- set_body: '${env:A}{x}'` and an injected
  lookup that resolves `A` to `y$`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be the literal text `y${x}` — the value's final
  `$` (data) carries the escape prefix against the authored `{`, the
  assembled `\${x}` decodes literally, and the value renders without loss;
  no live slot is assembled

#### Scenario: mixed live slot and escape product

- **GIVEN** a route file with `- set_body: '${body}!$${env:X}'`, body `hi`,
  and an injected lookup that resolves `X`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be `hi!${env:X}` — the authored `${body}` slot
  still expands while the escape product stays literal

#### Scenario: arg escape product stays literal on the route path

- **GIVEN** a route file with `- set_body: '$${arg:NAME}'`
- **WHEN** the route loads (the tree walk passes an empty argument lookup)
- **THEN** the route loads and the body SHALL be the literal text
  `${arg:NAME}` — the escape form never consults the argument lookup

#### Scenario: set_header value is protected and its key is not

- **GIVEN** a route file with
  `- set_header: {key: 'k-${env:N}', value: '$${env:V}'}`, an injected
  lookup resolving `N` to `a${b}c` and `V` to `B`
- **WHEN** the route loads and the step runs
- **THEN** header `k-a${b}c` SHALL hold the literal string `${env:V}` — the
  `value` child subtree is protected while the `key` field keeps raw
  substituted text

#### Scenario: log message expression selectors keep raw text

- **GIVEN** a route file with
  `- log: {message: {simple: 'x$${env:X}'}, level: 'info'}` and an injected
  lookup that resolves `X`
- **WHEN** the route document interpolates
- **THEN** the message's `simple` selector SHALL keep the raw text
  `x${env:X}` with no backslash (the explicit expression behaves exactly as
  today) while a bare or `value`-form log message at the same verb would be
  protected

#### Scenario: sibling selector fields keep raw text in YAML and JSON

- **GIVEN** a YAML route with
  `- set_body: {source_file: 'tpl$${env:X}.rhai', value: 'ok'}` and the same
  route authored in JSON, with an injected lookup resolving `X`
- **WHEN** each route document interpolates
- **THEN** the `source_file` selector SHALL keep the raw text
  `tpl${env:X}.rhai` (no backslash, so script-file resolution behaves
  exactly as today) while the `value` scalar is protected — in both formats

#### Scenario: endpoint parameters named like verbs keep raw text

- **GIVEN** a route file with a `- to: 'seda:x'` step carrying a sibling
  `parameters:` map whose `set_body` key holds `'$${env:P}'`, and an
  injected lookup that resolves `P`
- **WHEN** the route document interpolates
- **THEN** the parameter value SHALL keep the raw text `${env:P}` with no
  backslash — the verb name inside the endpoint `parameters` map (a
  non-container mapping) is an ordinary parameter, and the endpoint URI and
  its parameters behave exactly as today

#### Scenario: diagnostic data named like a step list keeps raw text

- **GIVEN** a route file with
  `- throw: {code: 'E', data: {steps: [{set_body: '$${env:X}'}]}}` and an
  injected lookup that resolves `X`, authored once in YAML and once in JSON
- **WHEN** each route document interpolates
- **THEN** the `data` object's `steps` entry SHALL keep the raw text
  `${env:X}` with no backslash — `throw.data` is not a step container, so
  its `steps` key is diagnostic data and the lowered template payload is
  byte-identical to today

#### Scenario: MCP tool pipeline steps are protected

- **GIVEN** a route file with an `mcp:` block whose tool declares
  `steps: [{set_body: '$${env:NAME}'}]` and an injected lookup that
  resolves `NAME`, authored once in YAML and once in JSON
- **WHEN** the route document interpolates and the tool's pipeline is
  lowered into its consumer route
- **THEN** the lowered step's body SHALL be the literal text `${env:NAME}` —
  the MCP tool step list is a recognized step container (its pipelines are
  real routes), so the walk protects it

#### Scenario: route-template materialization keeps today's semantics

- **GIVEN** a route template whose body contains
  `set_body: '$${env:NAME}'`, instantiated through the materializer with an
  injected lookup that resolves `NAME`
- **WHEN** the template is materialized
- **THEN** the materialized body SHALL keep today's exact semantics (the
  raw `${env:NAME}` text) — materialization substitutes parameters and
  parses without ever running env interpolation, so no protection applies
  on that path

#### Scenario: bare array literal body is protected and decodes

- **GIVEN** a route file with `- set_body: ['a', '$${env:X}']` and an
  injected lookup that resolves `X`
- **WHEN** the route loads
- **THEN** the body SHALL remain the literal array with elements `a` and
  `${env:X}` — the bare sequence is a Literal-branch body, so the walk
  protects its string elements and the gate decodes them

#### Scenario: destination URIs and non-value fields keep raw text

- **GIVEN** a route file with `- to: 'seda:x/$${env:VAR}/$${arg:NAME}'` and
  a second route whose `to` URI embeds `${env:N}` with `N` = `p${q}r`
- **WHEN** both routes load through the injected-lookup seam
- **THEN** both URIs SHALL carry the raw text `${env:VAR}` / `${arg:NAME}`
  (the canon destination-URI escape scenario still holds) and
  `p${q}r` respectively — no backslash is introduced outside value-source
  positions

#### Scenario: authored unknown slot keeps today's creation failure

- **GIVEN** a route file with `- set_body: 'x${foo}y'` carrying no env or
  escape tokens
- **WHEN** the route's value source compiles to a Simple expression
- **THEN** expression creation SHALL fail with today's `unrecognized token`
  parse error — authored `${...}` text is never rewritten into literal text

#### Scenario: nested object literal unescapes the protected form

- **GIVEN** a route file with
  `- set_body: {value: {msg: '$${env:X}'}}` and an injected lookup that
  resolves `X`
- **WHEN** the route loads and the step runs
- **THEN** the static object body SHALL contain the literal string
  `${env:X}` — the value gate's literal arm decodes the protected form in
  nested string leaves

#### Scenario: log message positions are protected and log level is not

- **GIVEN** a route file with `- log: '$${env:X}'`, a second route with
  `- log: {message: {value: '${env:N}'}}` where `N` = `x${foo}y`, and a
  third with `- log: {level: '${env:L}', message: 'm'}` where `L` = `in${x}fo`
- **WHEN** the routes load
- **THEN** the first route's log message SHALL be the literal `${env:X}`, the
  second route's SHALL be the literal `x${foo}y`, and the third SHALL keep
  today's raw substituted text at the `level` field (its unsupported-level
  failure is unchanged)

#### Scenario: encoding never creates a new source-length rejection

- **GIVEN** a protected value scalar whose encoded (escape-expanded) form
  would exceed Simple's source length limit
- **WHEN** the route document interpolates
- **THEN** the walk SHALL re-run that scalar unprotected (today's raw
  semantics) instead of emitting an over-limit source — no NEW load-time
  rejection is introduced by the encoding

#### Scenario: legacy splice and job path keep today's semantics

- **GIVEN** a document that does not survive the YAML round-trip (the
  legacy whole-text splice runs) containing `- set_body: '$${env:X}'`, and
  a job document interpolated through `interpolate_with_args` containing
  the same step
- **WHEN** each is interpolated
- **THEN** both SHALL emit the raw text `${env:X}` with no backslash — the
  fallback and job paths are byte-identical to today (a follow-up tracks
  extending protection there)
