# Proposal: split-element-typing

## Why

The eip-splitter requirement "Fragment body typing is element-driven"
(`openspec/specs/eip-splitter/spec.md:86`) normatively couples two
hand-maintained copies of the same element-to-body match in
`crates/camel-api/src/splitter.rs`:

1. `derive_fragments`, `Value::Array` branch (`splitter.rs:84-87`) —
   declarative language split arrays;
2. `split_body_json_array` (`splitter.rs:609-612`) — the programmatic
   `body_json_array` splitter.

Both encode: string element → `Body::Text` (raw, unquoted); every other JSON
element → `Body::Json`. `camel_api::Value` is `serde_json::Value`
(`crates/camel-api/src/value.rs`), so the two matches are literally the same
contract on the same type. A future edit to one arm that misses the other
silently breaks the cross-path parity the requirement mandates (this is
exactly the defect class rc-etf0q / rc-fflhv fixed in mission 263).

Second half (bd acceptance criteria): the YAML `body_json_array` surface —
`camel-dsl/src/yaml.rs:1579` (`SplitExpressionDef::BodyJsonArray`) →
`camel-dsl/src/compile.rs:2551` (`compile_split_step`) — has no string-element
test above the camel-api unit seam. The canonical-command arm
(`camel-core/src/lifecycle/application/commands.rs:1213`) is an independent
consumer of the same constructor (`SplitterConfig::new(split_body_json_array())`),
not a downstream stage of the declarative compile. Cross-path parity is pinned
only at the unit level today.

bd: **rc-xj1b1** (r_glm review minors from mission 263).

## What Changes

- **Included**: one canonical, **private** element-driven typing helper beside
  `fragment_exchange` in `camel-api/src/splitter.rs`; both hand-maintained
  matches removed and replaced by calls to it; a unit test for both helper
  arms; ONE string-element parity test at the YAML `body_json_array` seam
  (`camel-dsl/tests/body_json_array_parity.rs`) that parses a YAML route and
  compiles it through the declarative compile path
  (`compile_split_step`), then executes the compiled splitter, asserting a
  string element yields `Body::Text` with the raw string. The canonical-command
  arm (`commands.rs:1213`) is an independent consumer of the same constructor
  and is not exercised by this test.
- **Explicitly excluded**: `camel-processor/src/stream_codec/ndjson.rs:44-47`
  (`flush_batch!` single-record arm) implements the same two-arm contract —
  audited and documented in design.md, left unchanged (mission constraint:
  camel-api + parity-test crate only). No behavior change, no renames beyond
  the new helper, no signature changes, no spec-delta edits (`skip_specs:
  true`), no doc edits (docs cite the behavior and the public splitter name,
  both unchanged).

## Acceptance criteria

- One canonical element-driven typing helper lives beside `fragment_exchange`
  in `camel-api/src/splitter.rs`; both hand-maintained copies are removed and
  call it (bd AC 1; the camel-core copy moved into `derive_fragments` in an
  earlier refactor — verified in the audit).
- A string-element test above the camel-api unit seam pins cross-path parity
  for the YAML `body_json_array` surface: YAML parse → `compile_split_step` →
  compiled `SplitterConfig` → executed fragments, asserting `Body::Text` with
  the raw string (bd AC 2).
- Negative-control evidence: with the element rule inverted (temporary local
  flip, not committed), the new parity test fails.
- All existing typing tests stay green; `cargo test -p camel-api`,
  `cargo test -p camel-dsl`, and the mission gate table pass.

## Risk budget

Behavior-neutral refactor: risk is limited to call-site wiring (two sites) and
test-placement choices, both verified in design.md. Out of bounds: touching
`camel-processor` production code, changing public signatures other than
adding the helper, editing `openspec/specs/**`, `.opencode/*`, `.github/*`,
`flake.nix`, or ADRs.
