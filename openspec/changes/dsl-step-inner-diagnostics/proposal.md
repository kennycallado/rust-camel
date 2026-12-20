# Proposal: dsl-step-inner-diagnostics

## Why

`RouteDslStep` (`crates/camel-dsl/src/route_ast.rs`) is a `#[serde(untagged)]`
enum of every authorable route step. When a step mapping is malformed — a
typo'd field inside a `script:` block, a string where a `throttle.max_requests`
number belongs — serde's untagged wrapper discards each variant's precise
`unknown field` / `invalid type` diagnostic and reports only the opaque
`data did not match any variant of untagged enum RouteDslStep`. Users cannot
see WHICH key was wrong. Two ad-hoc raw pre-scans (`transacted:`,
route_ast.rs:1327; value-source mappings, yaml.rs:2517) already work around
this per-key, proving the need. bd: `rc-tyv0r` (p3).

## What Changes

- **Post-rejection diagnostic pass** (v2, narrowed per e_opus ruling
  2026-12-20): the `#[serde(untagged)]` derive on `RouteDslStep` and every
  payload enum stays COMPLETELY untouched — it remains the sole acceptance
  authority, so acceptance is byte-identical by construction. When the
  typed parse fails with the opaque untagged error, an explicit
  crate-private `KeyProvenance { SourceAuthored, Substituted }` seam
  parameter controls what may be rendered, decided by the explicit seam
  table in design.md (## Hook points): the direct uninterpolated string
  parsers and file loaders (incl. both `parse_*_to_canonical` and
  `load_json_from_file`) pass `SourceAuthored` (may name the field);
  interpolated loaders (`load_from_file*`), env paths, discovery, and
  template materialization pass
  `Substituted` (name-free, pathless cause: step kind + shape
  category, never input-derived keys or paths). A shared `route_ast.rs` helper
  walks a 19-typed-path step-array inventory (detection only), replays
  candidate steps, and appends a fixed-form cause ONLY for top-level
  `routes[].steps[i]` failures meeting the strict v1 attribution rule; any
  nested-array failure, unverifiable top-level position, or lossy class
  (duplicate key anywhere in the document, or all-PASS replay) BLOCKS the
  suffix and keeps the original message verbatim. The JSON hook is an
  explicit non-probe adapter outside `parse_json_to_declarative_inner`;
  env pass-1 callers bypass it and only their saved first error is
  augmented, after repair fails.
- Appended text is fixed-form and VALUE-FREE (never copies serde/Noyalib
  message text; recognizes both replay grammars; renders type descriptors,
  not values), and FIELD NAMES render only on non-interpolated paths
  (env-substituted keys carry no provenance). The YAML seam logs parse
  errors (yaml.rs:193): sentinel tests (string, 16-digit number,
  env-substituted key) pin that no sentinel reaches the returned error or
  the log.
- Mission-364 lowering/capability policy untouched: the accepted step set,
  what compiles, and which documents are accepted/rejected do not change.
  Only the message text of rejections improves.
- No serde attributes change on any type → JSON schema and TS surface
  byte-identical; `cargo xtask schema --check` must stay green, plus a
  default-feature build.
- Existing specialized pre-scans stay (their messages already name keys).
- Affected crate: **camel-dsl only**. bd: rc-tyv0r.

## Acceptance criteria

- Malformed `script:` / typed-step configs produce errors naming the step
  kind and the inner field problem (e.g. unknown field `lang`), through both
  `parse_yaml` and `parse_json` public seams — top-level `routes[].steps[i]`
  only, per the v1 attribution rule.
- Acceptance invariant: ZERO diff to the `Deserialize`/`untagged` derives in
  route_ast.rs (snapshot test); a corpus table test shows the accepted and
  rejected sets identical before/after, covering duplicate JSON keys,
  positional seq→struct steps, `LoopData` untagged payloads, and the quiet
  twin path.
- Provenance: a sentinel key/value sent through env, discovery, and template
  paths must be absent from discovery's returned error AND the captured YAML
  log; a `SourceAuthored` direct parse may name the field (pinned both
  directions).
- Matrix (each × YAML, JSON, discovery, quiet/probe — probe message
  unchanged): `script: {lang: rhai}` (unknown-field cause), `script: [{}]`
  (invalid list), required-field missing in another step (e.g. `throttle:`
  without `max_requests`), typed-step bad field (`throttle.max_requests`
  string), nested failure (BLOCKED), a candidate `filter` with an unknown
  field and a non-empty `filter.steps` (BLOCKED — no suffix, original error
  byte-identical; control: same candidate without nested steps is eligible
  and gets the suffix), invalid parent field after a bad child (BLOCKED),
  lossy duplicate-key case (BLOCKED), unknown step key (BLOCKED), authored
  `response_marshal` (BLOCKED), mixed positional/mapping routes (BLOCKED),
  one-bad-one-good sibling (cause). A `source`-without-`language` script
  fails at LOWERING — its message is pinned unchanged. Assertions per class
  are exact: ELIGIBLE final returns and applicable YAML logs carry the
  literal per-provenance suffix + sentinel absence; BLOCKED cases carry NO
  suffix and the original error byte-identical; quiet/probe paths return
  the exact original errors.
- Every currently-accepted document still parses to the same value; every
  currently-rejected one still fails.
- Containment: camel-dsl only; no new dependencies; `KeyProvenance` is
  crate-private; no public API break.
- Gates: `cargo test -p camel-dsl`, `cargo xtask schema --check` (schema/TS
  byte-identical), fmt, clippy `-D warnings`, `bash scripts/gates-local.sh`
  exit 0 (transient unit polled in-turn), `openspec validate` valid.

## Risk budget

Acceptable: error-message churn in rejections (tests pinning messages get
updated deliberately). Out of bounds: any acceptance flip, schema change,
capability change, edits outside camel-dsl, new step kinds.
