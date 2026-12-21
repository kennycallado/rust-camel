# Proposal: segment-anchor-oneof

## Why

`crates/camel-lint/src/rules/rschema/permission.rs` matches the exactly-one
`oneOf` failure of `RouteDslPermissionValueSource` with a schema-path
SUBSTRING check (`PERMISSION_VALUE_SOURCE_ONEOF_MARKER =
"RouteDslPermissionValueSource/oneOf"`, `.contains(...)` at the
`collect_permission_oneof_paths` `OneOfNotValid` arm). A probe against the
workspace's jsonschema 0.60.2 confirmed a concrete false-match class today:
any def whose NAME ENDS WITH `RouteDslPermissionValueSource` (e.g.
`LegacyRouteDslPermissionValueSource`) produces the schema path
`/$defs/LegacyRouteDslPermissionValueSource/oneOf`, which CONTAINS the
marker substring — a future such def carrying its own failing `oneOf`
would be misclassified as a permission value-source failure and could
suppress or misrender its diagnostics. (bd rc-bu7gt named
`RouteDslPermissionValueSourceExtended` as the false-matching shape; the
probe DISPROVED that specific name — `...Extended/oneOf` does not contain
the marker — and located the real false-match class: suffix-named defs.
See design.md ## Probe evidence.)

The check is double-guarded today (instance-path tail `resource`/`action`
via `permission_value_source_field` plus the single ref-site of the def),
so the defect is latent, not live — but the marker is the load-bearing
scoping guard and must be shape-exact, not substring.

## What Changes

- Replace the substring constant + `.contains()` in
  `crates/camel-lint/src/rules/rschema/permission.rs` with a
  segment-anchored match: the ADJACENT pointer segments
  `RouteDslPermissionValueSource` then `oneOf` (raw `split('/')` on `/`
  KEEPING empty pointer tokens, adjacent pair equality).
- Keep the doc comment explaining the injected oneOf shape and why
  segment-anchor, not substring (updated with the probe evidence).
- Both existing double guards stay intact; no diagnostic text change; no
  behavior change for real permission schemas (all 15 existing targeted
  permission tests stay green unchanged).
- Add unit tests in a `#[cfg(test)]` module in permission.rs: positive
  control (real def still matches), negative control pinning the
  suffix-named def false-match (fails under the old substring, passes
  under the segment anchor), and the `Extended` def negative
  (passes under both — pins the corrected bd claim).
- No spec delta: canon `openspec/specs/route-lint/spec.md` states the
  targeted-diagnostic behavior abstractly and names no substring
  mechanism (`skip_specs: true`, rationale in design.md).
- No docs changes: no doc/CONTEXT cites the marker or the substring
  mechanism.

## Acceptance criteria

- `collect_permission_oneof_paths` matches the oneOf failure ONLY when the
  error's schema path carries the adjacent RAW segment pair
  `["RouteDslPermissionValueSource", "oneOf"]` (empty pointer tokens
  preserved — a `.../RouteDslPermissionValueSource//oneOf` path does NOT
  match) — proven by unit tests covering the real def (match), the
  suffix-named def `LegacyRouteDslPermissionValueSource`
  (no match; false-matched before the fix), the `Extended` def (no
  match), the empty-token path (no match), and branch `Required` noise
  (no match).
- All 15 existing permission value-source tests in
  `crates/camel-lint/src/rules/rschema/tests.rs` pass unchanged
  (regression proof, positive control through the full pipeline).
- `cargo clippy -p camel-lint --all-targets -- -D warnings`,
  `cargo fmt --check --all`, `cargo test -p camel-lint` all exit 0.
- Single crate touched: `camel-lint` (only
  `src/rules/rschema/permission.rs`).

## Risk budget

- In bounds: rewriting the match predicate inside permission.rs; adding
  `#[cfg(test)]` unit tests in the same file.
- Out of bounds: any diagnostic wording change, any other crate, any
  change to the double guards, schema regeneration, spec canon edits.
