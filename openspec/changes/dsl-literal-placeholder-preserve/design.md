# Design: dsl-literal-placeholder-preserve

bd: rc-luew6. Probe + audit performed on the worktree at main `a47685c8e`.

## Probe findings

### The pipeline (verified by source read)

1. **Interpolation** (`camel-dsl/src/env_interpolation.rs`) runs BEFORE route
   parsing. Scanner `interpolate_string` (private, shared by all paths) with
   grammar `ENV_RE`: arm 1 `$${env:X}`/`$${arg:X}` escape → emits the literal
   text `${env:X}` (one `$` stripped); arm 2 `$$` → `$`; arm 3
   `${env:NAME}`/`${arg:NAME}` → sanitized lookup value (or `:-default`).
   Two carriers: the YAML/JSON **tree walk** (`interpolate_value` /
   `interpolate_json_value` — canonical, key-aware) and the legacy
   **whole-text splice** (`interpolate_env_with`, also the job path via
   `interpolate_with_args`). The tree walk re-serializes to text; the
   document is re-parsed afterwards.
2. **The value gate** (`yaml.rs` `bare_string_value_source`, line 2543): a
   top-level `Value::String` containing `${` lowers to
   `ValueSourceDef::Expression { language: "simple", source }`; everything
   else stays a `Literal`. Serves BOTH route compilers (YAML line 2490 via
   `literal_value_source`, and the generic `value:` wrapper line 2825).
   Gate verbs (docs `basic.md` §"Value sources" confirms):
   `set_body`, `transform`, `set_header.value`, `set_property.value`,
   `set_header_if_absent.value` (REST lowering), `log` message (bare log
   string is ALWAYS Simple, with or without a slot — yaml.rs lines
   1103-1114). Nested object/array literal strings stay `Literal`.
3. **Simple template mode** (`camel-language-simple/src/parser.rs`
   `parse_template`): `${` always opens a slot; an unterminated `${` is a
   compile-time parse error, never literal text (rc-84p3k). There is NO
   escape convention today. Slot content parses as a delegate ATOM only when
   it carries no grammar tokens (`ns:name` shapes — `Language 'X' not found`
   surfaces at EVALUATION); a bare word (`${HOME}`, `${foo}`) is an
   `unrecognized token` parse error at CREATION (canon scenario "a
   formerly-literal template-looking string now fails to compile").
   `Expr::StringLit` and `InterpolatedPart::Literal` emit verbatim
   (evaluator lines 343, 397). Predicate mode (`parse`) is a separate
   scanner.
4. **Consequence**: an escape product `${env:X}` compiles (delegate atom)
   and fails at RUNTIME with `Language 'env' not found`; substituted-value
   content `${foo}` (bare word) fails at COMPILE with `unrecognized token`;
   substituted-value content `${header.h}` (valid atom) becomes a LIVE slot
   (canon scenario "env value equal to a slot becomes a slot"). The module
   doc (env_interpolation.rs lines 46-59) documents the deferred
   rc-luew6 case.
5. **camel-lint mirror** (`camel-lint/src/env_interpolation.rs`): mirrors
   ONLY the scanner + typing helpers for header-side validation (SYNC note
   rc-93wct). It does NOT mirror the tree walk or the value gate. No lint
   change needed as long as the scanner's default-path output stays
   byte-identical.

### Why the marker must be applied at interpolation time

Post-substitution, a scalar's text cannot distinguish authored `${...}`
(live-slot intent) from interpolation-inserted `${...}` (literal intent):
`set_body: "${body} $${env:X}"` and a value-carried `${foo}` produce
indistinguishable output. The scanner arms are the ONLY point where intent
is known: arm 1 products are literal by definition; arm 3 inserted values
are data by definition; unmatched spans are authored text and keep today's
semantics (a directly-authored `set_body: "x${foo}y"` still lowers to
Simple and still fails at runtime — preserved deliberately).

Options evaluated (mission order + bd design F6):

- **Convert to the simple language's own escape** — none exists; adopted by
  ADDING the escape pair `\\` / `\${` to template mode
  (Apache-Camel-compatible shape).
- **Private-use sentinel swapped at the simple-language seam** — rejected:
  field-blind insertion leaks invisible PUA bytes into every non-simple
  consumer (URIs, header keys, route ids) unless camel-wide stripping is
  added; a backslash pair is visible, debuggable, and provably invertible
  (a value that literally contains `\${foo}` encodes to `\\\${foo}` and
  decodes back to `\${foo}` exactly).
- **`${'...'}` quoted-slot rewrite (DSL-only)** — rejected: the literal
  branch (nested `value:` wrappers) would need a reverse-parse of the quoted
  form, quote-escaping inside data is unspecified, and the serialized
  document becomes unreadable.
- **Output-only classification (env/arg-namespace tokens stay literal)** —
  rejected: misses value-carried other-namespace tokens (`NAME=x${foo}y`),
  which the AC pins.
- **Field-blind conversion everywhere** — rejected: URIs and header keys
  would leak the backslash.

## Chosen mechanism

**`\${` backslash escape in Simple template mode, emitted by the camel-dsl
tree walk under value-source key positions.** Crate scope: `camel-dsl` +
`camel-language-simple` (2 crates — within the mission allowance; no public
API change, no new load-time rejections, no port/adapter).

### camel-language-simple (`parser.rs`, template mode only)

Template mode defines exactly TWO escape sequences, consumed before slot
detection, with `\\` checked FIRST:

- `\\` → literal `\` (one backslash);
- `\${` → literal `${` (never opens a slot, never triggers the
  unclosed-interpolation error — rc-84p3k keeps applying to UNESCAPED `${`).

Every other backslash (including `\$` not followed by `{`) stays verbatim.
Escapes apply in literal runs only; slot content keeps today's grammar.
This pair makes the template scanner the exact INVERSE of the walk's
encoder (below) — the round-trip is provable for arbitrary data:

- data `a\${b}c` → encoder (`\`→`\\`, then `${`→`\${`) → `a\\\${b}c` →
  decoder (`\\`→`\`, `\${`→`${`) → `a\${b}c` ✓;
- value ending in `\` before an authored slot: data `x\` → encoder → `x\\`
  → decoder → `x\`, and the following authored `${body}` is NOT swallowed
  (the `\\` consumed both backslashes) — the slot stays live.

The no-slot return (`Expr::StringLit`) must use the accumulated
(decoded) literal instead of raw `src` when escapes were consumed —
with no escapes the accumulated literal equals `src` byte-for-byte, so
today's shapes are unchanged. Source-length checking
(`check_source_len`) continues to apply to the source AS RECEIVED by
Simple (the encoded form); the walk-side guard below prevents the
encoding from pushing a previously-accepted scalar over the limit (no NEW
rejection).

Predicate mode (`parse`) is NOT changed: predicates never receive
walk-inserted escapes; an authored `\${` in a predicate keeps today's
`\` + live-slot behavior. `$$` is NOT a Simple escape (canon
language-value-boundary §"Simple expressions treat whole literals as raw
text" pins this; unchanged). Template-mode eval (`Expr::StringLit`,
`InterpolatedPart::Literal`) needs no change — both emit verbatim.

### camel-dsl (`env_interpolation.rs`)

Thread `protect_literals: bool` from the tree walks into `interpolate_string`
(crate-private signature change; public wrappers keep their signatures and
pass `false`):

- Arm 1 (escape product): emit `\${env:X}` / `\${arg:X}` instead of
  `${env:X}` / `${arg:X}` when protected; plain `${env:X}` / `${arg:X}`
  otherwise (byte-identical default path — the camel-lint SYNC and the URI
  canon scenario "escaped load-time namespaces stay legal" keep holding).
- Arm 3 (substituted value): when protected, ENCODE the inserted text —
  double every `\`, then escape every `${` to `\${` — IN THE INSERTED TEXT
  only. Authored text in the same scalar is never rewritten. The encoder is
  the exact inverse of the template decoder (see the camel-language-simple
  section for the round-trip proof), including the doubled trailing
  backslash that keeps an immediately following authored slot live.
- **Authored `\${` sequences are masked (protect mode only).** Before
  calling the scanner, the walk holds every literal 3-character sequence
  `\${` in the AUTHORED scalar out as a placeholder, runs the
  interpolation, and restores the sequences verbatim afterwards. Without
  this, an authored `\${env:NAME}` still interpolates (the scanner regex
  matches the token after the backslash) and a substituted value like
  `${header.h}` assembles `\\${header.h}`, which the decoder turns into
  `\` + a LIVE slot — the authored escape would be defeated. With masking,
  the authored sequence survives verbatim and the template decoder renders
  the literal `${env:NAME}`. The mask is deliberately NARROW: exactly `\`
  `$` `{`, nothing else — token delimiters stay visible, so a default
  value ending in a backslash (`${env:NAME:-C:\}`, whose `\}` pair hides
  nothing) still resolves exactly as today, and `\$` pairs not followed by
  `{` (`\$5`, `\$${x}` interiors) are untouched. Authored `\\` is NOT
  masked: `\\${env:X}` keeps its scanner behavior (the token after the
  pair interpolates; the assembled `\\` + encoded value decodes to `\` +
  literal data text). A `\${` inside a default span is masked and restored
  inside the resolution product, which the encoder then protects — the
  placeholder survives `[^}]*` (it carries no `$`, `{`, `}`, or `\`).
  The scanner itself is UNTOUCHED (the camel-lint SYNC copy and the
  unprotected paths keep today's exact regex semantics; URI loads are
  byte-identical). Reserved-sequence note (recorded in the delta): under
  protection a `\` before a slot now escapes it — authored `\${body}`
  renders literal `${body}` where today it interpolated live, and
  `\\${env:X}` renders literal `\${env:X}` where today it interpolated
  after the backslash.
- Arm 2 (`$$` → `$`): no conversion (output carries no `${`).
- **Length guard**: compute the encoded scalar length first; if it would
  exceed Simple's `check_source_len` limit (16 KiB), skip protection for
  that scalar entirely — today's raw semantics (slot failure or live slot)
  instead of a NEW over-length rejection.
- Protection is KEY-AWARE, active only in `interpolate_value` /
  `interpolate_json_value` (YAML + JSON twins), and matches the gate's
  decoder field-for-field (camel-dsl CONTEXT.md glossary: the bare
  top-level string value gate). Protected positions:
  - `set_body` / `transform`: the bare string scalar, and the `value`
    child subtree;
  - `set_header` / `set_property`: the `value` child subtree;
  - `log`: the bare string scalar, and the `message` child (scalar or its
    `value` wrapper).
  UNPROTECTED (raw text, byte-identical): the sibling selector fields
  (`source_file`, `simple`, `source`, `language`, `rhai`, `js`,
  `jsonpath`, `xpath`, `minijinja`), `key`/`name`, `level`, destination
  URIs, route ids, and every non-value field. Rationale: a `source_file`
  path or a rhai script carrying `\${` would resolve/render differently —
  a new load failure class; non-Simple decoders must never receive
  template escapes. `set_header_if_absent` is NOT a protected walk
  position (REST-generated after the walk, never authored — its gate-side
  lowering is unchanged).
  Protection is sticky within a protected subtree and ignores sequence
  indices, so nested step positions (`steps[i].set_body`) are covered at
  any depth.

  **Semantic decision (value-carried tokens).** The mission AC requires an
  env value containing `${...}` (e.g. `x${foo}y`) to stay literal — so ALL
  `${...}` content inserted by a substitution is escaped, including shapes
  that today form live slots. This supersedes canon scenario "env value
  equal to a slot becomes a slot" (language-value-boundary: `NAME`
  =`${header.h}` no longer yields `Hello B`; the body becomes the literal
  `Hello ${header.h}`). The scenario header is preserved with a supersession
  note, per the mission's delta rules. Operator impact: config-driven slot
  injection via env values is retired; dynamic destinations keep
  `routing_slip`/`recipient_list`, and the dsl delta documents it. The
  alternative (escaping only invalid-as-Simple content) was rejected: slot
  validity lives behind the language registry, a crate boundary the walk
  cannot see, and the mission order pins values as data ("an env/arg value
  containing `${...}` … remain literal text at runtime without becoming a
  simple template slot").
- The legacy whole-text splice (`interpolate_env_with`), the JSON repair
  splice, and the job path (`interpolate_with_args`) pass `false` — legacy
  documents keep byte-identical semantics (documented limitation: a
  fallback-path escape product still becomes a `lang:` slot failure).
- Module doc section "Route-surface `${}` gate" is rewritten (it currently
  documents the deferred failure).

### camel-dsl (`yaml.rs`)

The value gate's LITERAL arm decodes the two template escapes (`\\` → `\`,
`\${` → `${`) in BOTH places it is the final decoder:

- a top-level string WITHOUT `${` (a backslash-only substituted value, e.g.
  `NAME=C:\tmp`, encodes to `C:\\tmp`, carries no `${`, and would otherwise
  reach the wire with the doubled backslash);
- nested object/array literal string leaves (recursively).

A top-level string containing `\${` always contains `${` and takes the
Simple branch, where the same decoder runs. Reserved-sequence note: authored
`\\` in a top-level literal string previously reached the wire verbatim; it
now decodes to `\` (recorded in the spec delta). Authored plain-style YAML
single backslashes never contain `\\` and are unaffected.

### Typed-probe / provenance interplay (verified safe)

The whole-scalar provenance check (`is_whole_scalar_env_token`) runs BEFORE
substitution on the authored scalar — unaffected. Conversion fires only when
substitution output contains `${`; clean-integer/boolean values never do, so
typed-probe candidates and coercion subsets are unaffected.

## Spec disposition

- `openspec/specs/dsl/spec.md` — ADD requirement "Route-value positions
  preserve substituted literal `${...}`" (scenarios: escape product on the
  wire; env value containing `${...}` on the wire; backslash-dollar
  round-trip; backslash-only value decodes on the literal branch; authored
  `\${env:NAME}` prefix join stays literal; trailing-backslash + authored
  slot; mixed live slot + literal; arg escape product; set_header.value
  protection with key unprotected; sibling selector fields raw in YAML and
  JSON; URI and non-value fields byte-identical; authored unknown slot fails
  at expression creation; nested literal decode; log protection with level
  unprotected; length guard; splice/job-path legacy behavior).
- `openspec/specs/language-value-boundary/spec.md` — MODIFIED
  "Simple template expressions preserve literal text" (two-sequence escape
  grammar added: `\\` and `\${`, scan `\\` first; decoder is the inverse of
  the walk encoder),
  "Simple expressions treat whole literals as raw text" (the
  "literal `${...}` is produced only through a path that does not run the
  template gate" sentence superseded), "Bare top-level string value sources
  interpolate consistently" (SHALL-NOT-literal rule gains the
  interpolation-inserted exception), and "Environment and job-argument
  substitutions are trusted" (deferred-preservation sentences replaced; the
  "env value equal to a slot becomes a slot" and "escaped env literal
  becomes a slot and fails at runtime" scenarios superseded with preserved
  headers and supersession notes). Every existing scenario header of every
  MODIFIED requirement is preserved verbatim; only the two superseded
  scenarios' THEN blocks change.

`skip_specs` is NOT used: the canon requirements govern this behavior.

## Docs disposition

- `docs/src/configuration/env-interpolation.md`: escape table row for
  `$${env:VAR}` and the "Route-value interaction" section (currently
  documents the `Language 'env' not found` failure as intended).
- `docs/src/yaml-dsl/step-verbs/basic.md`: §"Value sources and `${}`
  interpolation" (lines 24-30 currently describe the broken escape).

## Test design (probe-pinned seams)

- **camel-language-simple unit tests** (`parser.rs` tests + template mode):
  `\${` whole-source → literal `${env:X}`; mixed
  `x\${foo}y${body}` → literal `x${foo}y` + body slot; escaped sequence
  never triggers unclosed-interpolation; `\\${header.h}` → `\B` (escape
  emits `\`, slot live); `\$5` and `C:\temp ${h}` stay verbatim + live;
  `$$` stays `$` + live slot; no-escape sources byte-identical (regression);
  the escape sequences are not recognized inside slot content.
- **camel-dsl unit tests** (`env_interpolation.rs` tests):
  protected positions per table (set_body scalar + value subtree,
  transform, set_header.value, set_property.value, log bare/message/wrapper);
  sibling fields unprotected in YAML and JSON (source_file keeps raw text,
  rhai/js selectors raw, set_header.key, log.level); URI/other fields
  byte-identical; splice and `interpolate_with_args` byte-identical;
  round-trip pins (`a\${b}c` data, trailing-`\` value + authored slot,
  backslash-only value `C:\tmp` decodes on the literal branch, authored
  `\${env:NAME}` prefix join stays literal, default-with-trailing-backslash
  token `${env:NAME:-C:\}` still resolves); length-guard skip;
  authored `\${` masking (restore verbatim, no interpolation through the
  sequence; `\$5` / `\}` untouched; `\\${env:X}` not masked).
- **Wire assertion** (cheap pipeline, no infra): load a route via
  `load_from_file_with_env` (injected lookup), take the lowered
  `ValueSourceDef`, evaluate the Simple expression with
  `SimpleLanguage::create_expression` against an exchange, assert the body
  text. Pins AC 1-3 end to end without a runtime process.
- **yaml.rs gate test**: nested object literal `value: {msg: "$${env:X}"}` —
  literal branch decodes to `${env:X}`.
- **Semantic-change guard**: `set_body: "Hello ${env:NAME}"` with
  `NAME=${header.h}` now renders the literal `Hello ${header.h}` (supersedes
  canon scenario "env value equal to a slot becomes a slot") — pinned so
  the supersession is deliberate and visible.
- **Authored unknown slot**: `set_body: "x${foo}y"` fails at Simple
  expression creation (`unrecognized token`) via route compilation, not at
  file load (yaml.rs lowers, step_resolution compiles).

## Known limitations (documented, out of scope)

- Job path (`camel-cli/src/commands/job/document.rs`, whole-text splice):
  escape products keep today's `lang:` slot failure → bd follow-up
  (discovered-from rc-luew6).
- Cache `key` and `throw.message` keep today's WALK semantics (no walk
  protection at those positions); the template-mode grammar change still
  applies to their authored Simple sources (the grammar is global to
  template mode) — authored escapes work there, walk-inserted protection
  does not.
- Predicate sources keep today's semantics (no template-mode escape in
  predicate mode).
- Authored `\\` / `\${` in gated value-source positions and Simple template
  sources becomes the escape pair (previously verbatim backslash + a live
  slot — an error class for `\${`, not a working feature).
