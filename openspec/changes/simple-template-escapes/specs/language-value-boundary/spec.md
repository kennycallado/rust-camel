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
slot. An unclosed interpolation is defined as an UNESCAPED `${` recognized by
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
A literal `${...}` is produced by the template-mode `\${` escape, or through a
path that does not run the template gate — a nested literal (not gated) or an
explicit script string.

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
