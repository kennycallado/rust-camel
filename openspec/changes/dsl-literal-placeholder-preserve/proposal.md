# Proposal: dsl-literal-placeholder-preserve

## Why

Route-source env/arg interpolation (`camel-dsl::env_interpolation`) honors the
`$${env:X}` / `$${arg:X}` escapes and substitutes env/arg values verbatim, but
the produced literal `${...}` text then reaches the route-surface value gate
(`bare_string_value_source`, mission359 Task 1.3): any top-level string value
containing `${` is lowered to a Simple template, so the literal becomes a
`lang:` slot and the step fails at runtime with `Language 'env' not found`
(or `arg`, or whatever namespace a substituted value carried). Escaping a
literal `${...}` through env interpolation is therefore impossible today —
the escape is consumed, then the product is re-interpreted as a live slot.
Preservation was deferred from rc-yhvag to **bd rc-luew6** (this change).

## What Changes

- **camel-language-simple**: template mode (`parse_template`) learns the
  backslash escape `\${` → literal `${`. Predicate mode is unchanged; `$$`
  stays a non-escape; `\\` stays literal.
- **camel-dsl** (`env_interpolation.rs`): the YAML/JSON tree walk marks
  interpolation-produced literal-intent `${...}` text (escape products and
  `${` inside substituted values) with the `\${` escape, but ONLY under
  value-source key positions (`set_body`, `transform`, `set_header.value`,
  `set_header_if_absent.value`, `set_property.value`, `log` message
  subtrees). URIs, keys, ids, the legacy whole-text splice, and the job path
  keep byte-identical output.
- **camel-dsl** (`yaml.rs`): the value gate's literal arm recursively
  unescapes `\${` in nested object-literal strings so nested literals also
  preserve literal text.
- **Specs**: `dsl` gains a literal-preservation requirement;
  `language-value-boundary` template-mode and whole-literal requirements are
  modified (escape grammar recorded — every existing scenario header is
  preserved).
- **Docs**: `docs/src/configuration/env-interpolation.md` and
  `docs/src/yaml-dsl/step-verbs/basic.md` describe the new behavior.

Out of scope: the `camel-cli` job path (`document.rs` whole-text splice)
keeps today's behavior (follow-up bd), cache-key / throw-message / predicate
surfaces are unchanged, and `camel-lint` needs no change (its SYNC'd scanner
copy mirrors the unchanged default path).

## Acceptance criteria

- `set_body: "$${env:NAME}"` (NAME set) compiles and the body is the literal
  `${env:NAME}` on the wire — not a `lang:` slot failure.
- An env value containing `${...}` (e.g. `NAME=x${foo}y`) stays literal on
  the wire through `${env:NAME}`.
- Normal Simple slots (`${body}`, `${header.x}`, `${body.foo}`) still expand;
  ordinary `${env:VAR}` resolution and `$$` behavior are unchanged.
- A directly-authored unknown slot (`set_body: "x${foo}y"`, no env tokens)
  still fails at COMPILE with `unrecognized token` exactly as today (canon
  scenario "a formerly-literal template-looking string now fails to
  compile" preserved); delegate-atom failures stay runtime.
- Destination-URI escape semantics are unchanged (canon scenario
  "escaped load-time namespaces stay legal" still holds).

## Risk budget

Grammar-compatible escape in template mode only; the walk change is gated on
an enumerated key list pinned by tests. Risk accepted: `\${` becomes a
reserved sequence in gated value-source positions and Simple template sources
(authored `\${` previously rendered `\` + a live slot — an error class, not a
working feature). Out of bounds: predicate-grammar changes, camel-wide
unescaping, new load-time rejections.
