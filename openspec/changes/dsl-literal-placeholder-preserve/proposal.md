# Proposal: dsl-literal-placeholder-preserve

bd: rc-luew6 (part B of the e_opus-773 split; part A `simple-template-escapes`
landed `c0960d1fb` / archived `0f768fabf` — the Simple template-mode escape
grammar `\\` → `\` and `\${` → literal `${` already exists in canon).

## Why

Route-source env/arg interpolation (`camel-dsl::env_interpolation`) honors the
`$${env:X}` / `$${arg:X}` escapes and substitutes env/arg values verbatim, but
the produced literal `${...}` text then reaches the route-surface value gate
(`bare_string_value_source`): any top-level string value containing `${` is
lowered to a Simple template, so the literal becomes a `lang:` slot and the
step fails at runtime with `Language 'env' not found` (or `arg`, or whatever
namespace a substituted value carried). Escaping a literal `${...}` through
env interpolation is therefore impossible today — the escape is consumed,
then the product is re-interpreted as a live slot. Preservation was deferred
from rc-yhvag to **bd rc-luew6** (this change).

## What Changes

- **camel-dsl** (`env_interpolation.rs`): the YAML/JSON tree walk marks
  interpolation-produced literal-intent `${...}` text (escape products and
  `${` inside substituted values) with the Simple-language `\${` escape, but
  ONLY at value-source key positions matched to the gate decoder field for
  field (`set_body`, `transform`, their bare scalars and arrays and `value`
  child subtrees; `set_header.value`, `set_property.value`; `log` message
  subtrees; verb names only as direct keys of recognized step containers —
  including MCP tool/resource pipelines, which lower into real routes).
  The mechanism is span-aware AND literal-run-scoped: authored `\${`
  sequences are masked out of the scanner with exactly the template
  decoder's scan order (slot regions are never masked), inserted spans are
  marked, and a post-pass applies seam rules (odd/even authored-backslash
  runs, provenance-qualified `$`/`{` boundaries) so no live slot can be
  assembled across a boundary in a literal run while slot content keeps
  today's grammar; unencodable seams and marker collisions fall back to
  today's raw semantics. RouteTemplate materialization (which never runs env
  interpolation) is excluded at the path level. URIs, keys, ids, the legacy
  whole-text splice, and the job path keep byte-identical output.
- **camel-dsl** (`yaml.rs`): the value gate's literal arm decodes the two
  template escapes wherever the literal is the final decoder — a top-level
  string without `${` (a backslash-only substituted value, e.g. `NAME=C:\tmp`,
  no longer reaches the wire with a doubled backslash) and nested
  object/array literal string leaves.
- **Specs**: `dsl` gains a literal-preservation requirement (ADD);
  `language-value-boundary` is MODIFIED ×4 (every existing scenario header of
  the CURRENT canon is preserved verbatim; the two superseded scenarios keep
  their headers with supersession notes).
- **Docs**: `docs/src/configuration/env-interpolation.md` and
  `docs/src/yaml-dsl/step-verbs/basic.md` describe the new behavior.

Out of scope (unchanged): `camel-language-simple` (part A landed — no
further change), the `camel-cli` job path (`document.rs` whole-text splice)
follow-up bd, cache-key / throw-message / predicate surfaces, and
`camel-lint` (its SYNC'd scanner copy mirrors the unchanged default path).

## Acceptance criteria

- `set_body: '$${env:NAME}'` (NAME set) compiles and the body is the literal
  `${env:NAME}` on the wire — not a `lang:` slot failure.
- An env value containing `${...}` (e.g. `NAME=x${foo}y`) stays literal on
  the wire through `${env:NAME}`.
- `NAME=C:\tmp` reaches the wire with a single backslash (the literal branch
  decodes the encoded doubling).
- `${env:NAME:-C:\}` resolves to the default `C:\` exactly as today.
- The prefix-join attacks cannot build a live slot: an authored
  `'\${env:NAME}'` beside a slot-shaped value, an authored lone backslash
  joining an escape product (`'\$${env:NAME}'`), and an inserted `$`
  joining a slot-shaped value (`'$$${env:NAME}'` with `NAME={header.h}`)
  all render literal text.
- Unprotected selectors, URIs, and ids stay byte-identical to current
  behavior; every YAML fixture in the new tests is single-quoted and parses.
- Normal Simple slots (`${body}`, `${header.x}`) still expand; a directly
  authored unknown slot (`set_body: 'x${foo}y'`, no env tokens) still fails
  at COMPILE with `unrecognized token` exactly as today (canon scenario
  "a formerly-literal template-looking string now fails to compile"
  preserved); destination-URI escape semantics are unchanged.

## Risk budget

The walk change is gated on an enumerated key list pinned by tests, matched
to the gate decoder field for field through recognized AST container
contexts. The encoder is invertible against the landed template decoder for
span content (round-trip proof in design.md); seam rules are main-parity or
declared hardening, so no route main accepts becomes a rejection. Risk
accepted: `\${` becomes a reserved sequence in gated value-source positions
and Simple template sources (authored `\${` renders literally since part A
landed — the reserved-sequence cost is a `\` before a slot now escaping it
in protected positions, and interior backslash runs of substituted values
render verbatim where main's decoder collapsed them). Out of bounds:
predicate-grammar changes, camel-wide unescaping, new load-time rejections.
