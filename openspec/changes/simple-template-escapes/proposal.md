# Proposal: simple-template-escapes

## Why

The Simple language template mode has no escape convention for `${`. A literal
`${...}` cannot be authored: `${env:X}` is a delegate atom that fails at
evaluation, `${HOME}` is a bare-word slot that fails at creation, and an
unclosed `${` is a compile-time parse error. The e_opus ruling 773 split the
rejected combined change `dsl-literal-placeholder-preserve` (rc-luew6) into two
parts: this change (part A) adds the Simple template-mode escape grammar; part
B (rc-luew6, camel-dsl only, starts after A is archived) encodes inserted
env/arg text with these escapes. Part B cannot start until the grammar exists.

bd: rc-jgee2 (blocks rc-luew6).

## What Changes

- Template mode (`parse_template` in `camel-language-simple`) gains exactly two
  escapes, backslash checked first:
  - `\\` → literal `\`
  - `\${` → literal `${` (never opens a slot, never an unclosed-error)
- A single `\` before any other character stays as-is; the character after it
  is processed normally. A trailing `\` stays as-is.
- The escape product is literal text, not a template slot.
- Predicate mode is UNCHANGED (its quoted-string escapes and `${` handling stay
  exactly as they are). `$$` stays a non-escape.
- Compatibility breaks (stated in spec + docs), audited against the whole
  repo — zero affected fixtures:
  - `\\` in a template now collapses to a single `\` (was: two backslashes).
  - `\${name}` in a template now renders the literal text `${name}` (was: a
    verbatim backslash followed by a live slot — `\${header.h}` with
    `h=B` used to render `\B`).
- Docs: the escape table is added to the Simple language doc page.
- Excluded: camel-dsl (part B), camel-cli, camel-lint, env-pass changes.

## Affected crates

- `camel-language-simple` (code + tests)
- docs (`docs/src/languages/simple.md`) and
  `openspec/specs/language-value-boundary` (spec canon, via delta)

## Acceptance criteria

- Each escape produces the literal characters: `\\` → `\`, `\${` → `${`.
- A lone `\` before any other char (`\x`, `\$`, `\{`, trailing `\`) stays as-is.
- `\${header.h}` renders literal `${header.h}`; `\\${header.h}` renders `\`
  followed by a LIVE slot for `header.h`.
- Existing `${body}` / `${header.x}` / `${body.foo}` slot behavior unchanged.
- Predicate mode behaves exactly as before (invariance test).
- The `\\` collapse has an explicit compatibility-break test.
- `openspec validate simple-template-escapes --type change` passes.

## Risk budget

- The only behavior changes are the two template-mode compat breaks. Repo
  audit (`\\`, `\\\\`, `\${`, `\\${` across live yml/yaml/md and `crates/`
  `*.rs`, exposure verdicts and hit counts in design.md) found ZERO fixtures/
  examples/docs authoring either break inside a Simple-template template-mode
  string within the searches' coverage — all hits are URL-redaction tests,
  TOML glob quoting, XSLT/JS/Rhai encoders, predicate quoted-string escapes,
  or route-template `{{` grammar.
- Single-crate scope; any change outside `camel-language-simple` (+ docs/spec)
  is out of bounds and stops the mission.
