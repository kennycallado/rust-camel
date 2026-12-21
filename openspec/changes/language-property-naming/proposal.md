# Proposal: language-property-naming

## Why

bd rc-fa22o (e_opus note): the same "read exchange state / write exchange state"
intent is spelled differently across the three language engines — MiniJinja
calls the exchange-property map `exchangeProperty` (no `properties` alias),
JavaScript exposes `camel.set_property(name, value)` but no
`camel.set_header(name, value)` (while `camel.header(name)` already reads),
and Rhai already has the full consistent surface. Authors moving templates or
scripts between engines hit avoidable naming friction. The probe confirmed the
bd note is half-stale: JS `header()` readers already exist; the real gaps are
the MiniJinja `properties` alias and the JS `camel.set_header` mutator.

## What Changes

- `camel-language-minijinja`: add a `properties` context entry that resolves to
  the same map as `exchangeProperty` (back-compat: `exchangeProperty` stays).
  Mirror the alias in the measurement context so alias-using templates measure
  correctly. Update template-context doc comments and the crate README
  enumeration (S3 bullet).
- `camel-language-js`: add `camel.set_header(name, value)` mirroring
  `camel.set_property` exactly — writes into the live headers view (write-back
  picks it up), and in read-only mode installs the same throwing mutator.
  Update the bindings doc comment, README table, and CONTEXT.md wording.
- `camel-language-rhai`: no change — probe confirms its surface
  (`body`/`headers`/`properties` + four readers, assignment-based mutation)
  matches its documented canonical names.
- Delta specs under `openspec/changes/language-property-naming/specs/`
  (two MODIFIED requirements in the `language-value-boundary` domain).
- Explicitly excluded: `docs/src/languages/*.md` mirrors AND the
  `docs/src/components/template.md` context-surface paragraph (both are
  master documentation-mirror items — the alias and the shifted
  `max-context-size` accounting must be described there post-merge),
  any new naming scheme beyond this alias + mirror, Rhai changes.

## Acceptance criteria

- MiniJinja template `{{ properties.k }}` renders identically to
  `{{ exchangeProperty.k }}`; both spellings tested.
- JS mutating script `camel.set_header("k", "v")` writes back to exchange
  headers; read-only mode throws the same sentinel way as
  `camel.set_property`; live-view semantics hold.
- Existing MiniJinja `exchangeProperty` behavior unchanged (back-compat).
- `cargo test -p camel-language-minijinja`, `cargo test -p camel-language-js`
  green; clippy `-D warnings` clean on both crates; `cargo fmt --check` clean.
- `openspec validate language-property-naming --type change` passes.

## Risk budget

Low. Additive surface only: one alias entry (same underlying map) and one
mutator mirroring an existing one. No exchange semantics, write-back
transaction, or read-only rejection logic changes. Template back-compat is
preserved (`exchangeProperty` untouched); the one behavioral edge is
`max-context-size` accounting, which now counts both names — templates
sized exactly at the boundary may need headroom, covered by a boundary
test. Out of bounds: renaming anything, touching
Simple/Rhai, or extending the surface beyond the alias + mirror.

Bd: rc-fa22o
