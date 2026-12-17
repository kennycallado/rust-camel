# Proposal: template-env-reject

## Why

`${env:X_{{p}}}` inside a template body is silently passed through and fails at
runtime (`Language 'env' not found`). The env-name grammar
(`[A-Za-z_][A-Za-z0-9_]*`, `env_interpolation.rs`) stops at the first `{`, so
pass 1 never resolves the token, and interpolation runs only once, before
template materialization. The full fix (origin-aware post-materialization
interpolation) is design-blocked: after pass 1, `$${env:X_{{p}}}` and
`${env:X_{{p}}}` are byte-identical, so escape intent is unrecoverable
(e_opus ruling 2026-12-17, four rejected mechanisms — see the mission 734 park).

This change flies the ruling's slice: **reject the unsupported spelling at load
time, scanning the raw template-body text before pass 1**, in the per-format
domain the spec defines (YAML decoded scalars; JSON wire bytes). No
interpolation is added or changed.

bd: rc-iw1eg (p3), re-scoped per the ruling.

## What Changes

- camel-dsl discovery: every yaml/yml/json document loaded at the discovery
  seam is scanned BEFORE pass-1 env interpolation — with no raw-text
  prefilter — in the per-format domain the spec defines:
  - YAML tree-walk band: decoded scalar values, parity-based rule (odd
    `$`-run + env-name grammar + `{{` rejects).
  - YAML tagged/raw-splice fallback band (any tagged scalar in the document):
    parity-FREE rule — any decoded `${env:NAME{{` token rejects, whatever the
    `$`-run length ("tagged scalar: escape parity not evaluated; remove the
    tag or the token"). Sound by literal-token preservation: a contiguous
    literal `${env:NAME{{` in a successfully parsed, located string scalar
    survives decoding, while decoding can introduce additional matches or
    change dollar parity — so no wire-authored token escapes the scan; the
    over-rejection of even-escaped tokens in tagged documents is
    owner-accepted and stated in the spec.
  - JSON: raw source bytes of structurally located string values. Spliceable
    fragments (the pass-1 grammar, matched never resolved) are skipped at any
    structural position; at the FIRST non-spliceable unquoted fragment the
    scanner stops (one `debug!`) and only strings before the stop are
    guaranteed. Strings after it are a stated miss class — that document's
    load result depends on its env values. No load-failure claim is made for
    such documents.- The rejection surfaces through the existing materialization aggregate
  (`DiscoveryError::MaterializationFailures`, nested `TemplateError::InvalidBody`
  variant), one failure per offending string, naming the template id and the
  file. It is NOT top-level `DiscoveryError::Env`.
- Even `$` runs (outside the YAML tagged band), plain `${env:X}` without `{{`,
  a minijinja `source` value in its own expression mapping (siblings of that
  mapping are scanned), mapping keys, and tokens outside template bodies keep
  today's behavior.
- Explicitly out of scope (stated in the spec): tokens created by parameter
  values (e.g. `dollar: "$"`), resolving templated env names, and the
  origin-aware post-materialization interpolation (p4, rc-o8vsu, needs an ADR).

## Acceptance criteria

- `${env:X_{{p}}}` in a raw template body fails discovery with an aggregate
  error naming the template id and the file.
- `$${env:X_{{p}}}` and `$$$${env:X_{{p}}}` load unchanged (no rejection) in
  untagged documents.
- `${env:X}` (no mustache) keeps current behavior.
- A `!custom`-tagged `\u0024${env:X_{{p}}}` fixture (wire-odd, decoded-even)
  is rejected by the parity-free band rule.
- The JSON miss class after the first non-spliceable fragment is stated and
  test-demonstrated without asserting a load failure.
- A minijinja-source body in a template is exempt; a sibling in the same
  mapping is not.
- The error variant is the materialization aggregate, never top-level
  `DiscoveryError::Env`.
- Existing discovery and template tests stay green.

## Risk budget

- Acceptable: one extra structure scan (JSON) or tree parse (YAML) per
  discovered document (no prefilter — decoded/escaped spellings make no
  cheap raw-text superset exist); owner-accepted over-rejection in the YAML
  tagged band; owner-accepted fail-open miss class in JSON after the first
  non-spliceable fragment.
- Out of bounds: any new interpolation pass, any change to pass-1 or
  materialization behavior, span/origin tracking across passes, edits to
  error classes beyond reusing the existing aggregate, byte-level YAML
  scanning, per-fragment JSON attribution (both rejected by owner ruling
  2026-12-17).

## Affected crates

- camel-dsl: raw-body scan, discovery seam, tests.
