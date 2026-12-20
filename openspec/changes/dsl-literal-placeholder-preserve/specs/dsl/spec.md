# dsl-literal-placeholder-preserve — dsl delta

## ADDED Requirements

### Requirement: Route-value positions preserve substituted literal `${...}`

Route-source env/arg interpolation (the YAML and JSON tree walks) SHALL mark
interpolation-produced literal-intent `${...}` text with the Simple-language
backslash escape, but ONLY at protected positions whose decoder is the bare
top-level string value gate (or an always-Simple field). The encoder SHALL
double backslashes and escape `${` in substituted values and SHALL emit the
product of a `$${env:X}` / `$${arg:X}` escape as `\${env:X}` / `\${arg:X}`,
so the template-mode escapes (`\\`, `\${`) decode it back exactly. The
protected positions are:

- the bare string scalar of `set_body` / `transform`, and their `value`
  child subtree (including nested object/array literal strings);
- the `value` child subtree of `set_header` and `set_property`;
- the bare string scalar of `log`, and its `message` child (bare scalar or
  `value` wrapper).

Every other field SHALL keep byte-identical interpolation output (raw
`${...}` text): the selector fields of a value-source mapping
(`source_file`, `simple`, `source`, `language`, `rhai`, `js`, `jsonpath`,
`xpath`, `minijinja`), the `key`/`name` and `level` siblings, destination
URIs, route ids, and all non-value fields. `set_header_if_absent` SHALL NOT
be a protected walk position (it is REST-generated after the walk, never
authored); its gate-side lowering is unchanged. Under protection the walk
SHALL mask exactly the literal 3-character sequence `\${` in the authored
scalar before interpolation and restore it verbatim afterwards, so the
scanner never interpolates through an authored escape while every token
delimiter stays visible: a default value ending in a backslash
(`${env:NAME:-C:\}`) SHALL keep resolving exactly as today, and `\$` pairs
not followed by `{` SHALL stay untouched. Authored `\\` SHALL NOT be masked
(the token after it keeps interpolating; the assembled `\\` + encoded value
decodes to `\` + literal data text). The scanner itself is untouched,
keeping the camel-lint SYNC and all unprotected paths byte-identical.
Reserved-sequence note: under protection a `\` before a slot now escapes it
— authored `\${body}` renders literal `${body}` where today it interpolated
live. The value gate SHALL decode the two template escapes on its
literal branch wherever that branch is the final decoder: a top-level
string without `${` (including a backslash-only substituted value) and
nested object/array literal string leaves, so substituted backslashes reach
the Exchange as a single `\`. Protection SHALL be sticky
within a protected subtree, SHALL ignore sequence indices (covering nested
step positions at any depth), and SHALL NOT leak to sibling or unrelated
fields. Authored `${...}` text in a protected scalar SHALL NOT be rewritten:
a directly authored unknown slot SHALL keep today's failure at Simple
expression creation (`unrecognized token` for a bare-word atom, surfaced
through route compilation), and normal Simple slots SHALL keep expanding.
When a substituted value ends in `\`, the encoder SHALL double it so an
immediately following authored `${...}` slot stays live. The encoder SHALL
NOT apply protection when the encoded scalar would exceed Simple's source
length limit: such a scalar keeps today's unprotected semantics, so no NEW
load-time rejection is introduced. The legacy whole-text splice
(`interpolate_env_with`), the JSON repair splice, and the `camel-cli` job
path (`interpolate_with_args`) SHALL keep today's byte-identical semantics
(no protection on the fallback/job paths). The value gate's literal arm
(nested object/array literal values) SHALL recursively decode the escape
sequences so nested literals preserve the literal text. A whole-scalar
`${env:...}` substitution whose value is a clean integer SHALL keep today's
typed-probe coercion (protection fires only when the substituted text
contains `${` or `\`, which no clean integer does).

#### Scenario: escape product stays literal on the wire

- **GIVEN** a route file with `- set_body: "$${env:NAME}"` and an injected
  lookup that resolves `NAME` to `B`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be the literal text `${env:NAME}` — the route
  compiles and no `Language 'env' not found` failure occurs

#### Scenario: env value containing a placeholder stays literal on the wire

- **GIVEN** a route file with `- set_body: "x=${env:NAME}"` and an injected
  lookup that resolves `NAME` to `x${foo}y`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be the literal text `x=x${foo}y` — the substituted
  value is data, not a template

#### Scenario: value text containing backslash-dollar round-trips exactly

- **GIVEN** a route file with `- set_body: "${env:NAME}"` and an injected
  lookup that resolves `NAME` to `a\${b}c`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be the literal text `a\${b}c` — the encoder doubles
  the value's backslash and escapes its `${`, and the template escapes decode
  the pair back exactly

#### Scenario: backslash-only substituted value loses its doubling

- **GIVEN** a route file with `- set_body: "p=${env:NAME}"` and an injected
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

#### Scenario: default ending in a backslash keeps resolving

- **GIVEN** a route file with `- set_body: '${env:NAME:-C:\}'` and no
  injected value for `NAME`
- **WHEN** the route loads and the step runs
- **THEN** the default SHALL resolve exactly as today and the body SHALL be
  the literal text `C:\` — the mask hides no token delimiter (the `\}`
  pair is not a `\${` sequence), and the protected product's doubled
  trailing backslash decodes on the wire

#### Scenario: value ending in a backslash keeps the next authored slot live

- **GIVEN** a route file with `- set_body: "${env:NAME}${header.h}"` and an
  injected lookup that resolves `NAME` to `x\`, with header `h` equal to `B`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be `x\B` — the doubled trailing backslash stays
  literal and the authored `${header.h}` slot still expands

#### Scenario: mixed live slot and escape product

- **GIVEN** a route file with `- set_body: "${body}!$${env:X}"`, body `hi`,
  and an injected lookup that resolves `X`
- **WHEN** the route loads and the step runs
- **THEN** the body SHALL be `hi!${env:X}` — the authored `${body}` slot
  still expands while the escape product stays literal

#### Scenario: arg escape product stays literal on the route path

- **GIVEN** a route file with `- set_body: "$${arg:NAME}"`
- **WHEN** the route loads (the tree walk passes an empty argument lookup)
- **THEN** the route loads and the body SHALL be the literal text
  `${arg:NAME}` — the escape form never consults the argument lookup

#### Scenario: set_header value is protected and its key is not

- **GIVEN** a route file with
  `- set_header: {key: "k-${env:N}", value: "$${env:V}"}`, an injected
  lookup resolving `N` to `a${b}c` and `V` to `B`
- **WHEN** the route loads and the step runs
- **THEN** header `k-a${b}c` SHALL hold the literal string `${env:V}` — the
  `value` child subtree is protected while the `key` field keeps raw
  substituted text

#### Scenario: sibling selector fields keep raw text in YAML and JSON

- **GIVEN** a YAML route with
  `- set_body: {source_file: "tpl$${env:X}.rhai", value: "ok"}` and the same
  route authored in JSON, with an injected lookup resolving `X`
- **WHEN** each route document interpolates
- **THEN** the `source_file` selector SHALL keep the raw text
  `tpl${env:X}.rhai` (no backslash, so script-file resolution behaves
  exactly as today) while the `value` scalar is protected — in both formats

#### Scenario: destination URIs and non-value fields keep raw text

- **GIVEN** a route file with `- to: "seda:x/$${env:VAR}/$${arg:NAME}"` and
  a second route whose `to` URI embeds `${env:N}` with `N` = `p${q}r`
- **WHEN** both routes load through the injected-lookup seam
- **THEN** both URIs SHALL carry the raw text `${env:VAR}` / `${arg:NAME}`
  (the canon destination-URI escape scenario still holds) and
  `p${q}r` respectively — no backslash is introduced outside value-source
  positions

#### Scenario: authored unknown slot keeps today's creation failure

- **GIVEN** a route file with `- set_body: "x${foo}y"` carrying no env or
  escape tokens
- **WHEN** the route's value source compiles to a Simple expression
- **THEN** expression creation SHALL fail with today's `unrecognized token`
  parse error — authored `${...}` text is never rewritten into literal text

#### Scenario: nested object literal unescapes the protected form

- **GIVEN** a route file with
  `- set_body: {value: {msg: "$${env:X}"}}` and an injected lookup that
  resolves `X`
- **WHEN** the route loads and the step runs
- **THEN** the static object body SHALL contain the literal string
  `${env:X}` — the value gate's literal arm decodes the protected form in
  nested string leaves

#### Scenario: log message positions are protected and log level is not

- **GIVEN** a route file with `- log: "$${env:X}"`, a second route with
  `- log: {message: {value: "${env:N}"}}` where `N` = `x${foo}y`, and a
  third with `- log: {level: "${env:L}", message: "m"}` where `L` = `in${x}fo`
- **WHEN** the routes load
- **THEN** the first route's log message SHALL be the literal `${env:X}`, the
  second route's SHALL be the literal `x${foo}y`, and the third SHALL keep
  today's raw substituted text at the `level` field (its unsupported-level
  failure is unchanged)

#### Scenario: encoding never creates a new source-length rejection

- **GIVEN** a protected value scalar whose encoded (escape-expanded) form
  would exceed Simple's source length limit
- **WHEN** the route document interpolates
- **THEN** the walk SHALL leave that scalar unprotected (today's raw
  semantics) instead of emitting an over-limit source — no NEW load-time
  rejection is introduced by the encoding

#### Scenario: legacy splice and job path keep today's semantics

- **GIVEN** a document that does not survive the YAML round-trip (the
  legacy whole-text splice runs) containing `- set_body: "$${env:X}"`, and
  a job document interpolated through `interpolate_with_args` containing
  the same step
- **WHEN** each is interpolated
- **THEN** both SHALL emit the raw text `${env:X}` with no backslash — the
  fallback and job paths are byte-identical to today (a follow-up tracks
  extending protection there)
