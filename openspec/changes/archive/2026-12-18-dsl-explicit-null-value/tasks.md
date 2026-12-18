# Tasks: dsl-explicit-null-value

<!--
Single-phase change (design.md has no `## Phases` section). Spec disposition:
skip_specs — coverage walks design.md `## Approach` invariants (lines 83-96)
instead of delta scenarios, per the blessed spec (`.bless.json` round 1
note). Test commands run from the worktree root with the mission target dir:
CARGO_TARGET_DIR=/home/shared/tmp/dsl-explicit-null-value/target.

ORDER IS LOAD-BEARING (test-first): Task 1.1 authors the suite and observes
the named RED/guard outcomes against the UNMODIFIED sources; Task 1.2 then
applies the production fix and turns the suite GREEN. No stash/revert
choreography anywhere.
-->

## camel-dsl

### Task 1.1: Author the explicit-null value-source test suite (RED observation)

**Files:**
- `crates/camel-dsl/tests/explicit_null_value_test.rs` (new)

**Steps:**
1. Create the file with a header comment naming the change and bd id
   (rc-4dh4c) and these local helpers, mirroring the working shapes in
   `crates/camel-dsl/tests/value_source_map_rejection_test.rs:20-25,39-55`
   (inline them here; do not import from that test binary):
   - `fn yaml_doc(steps: &str) -> String` building
     `routes:\n  - id: "r"\n    from: "direct:start"\n    steps:\n{steps}`;
     callers pass step lines that already carry the six leading spaces, e.g.
     `yaml_doc(&format!("      - set_body: {yaml_cfg}\n"))`.
   - `fn json_doc(steps: &str) -> String` building
     `{"routes":[{"id":"r","from":"direct:start","steps":[{steps}]}]}`;
     callers pass e.g.
     `json_doc(&format!("{{\"set_body\":{json_cfg}}}"))`.
   - `fn body_cells(yaml_cfg: &str, json_cfg: &str) -> Vec<(&'static str, String, bool)>`
     producing the four-cell matrix (YAML/JSON × `set_body`/`transform`),
     following `cells()` in the existing test (YAML cell shows the verb with
     the config inline after `- set_body: `, JSON cell embeds
     `{"set_body":{...}}`).
   - `fn parse_first_step(doc: &str, is_json: bool) -> DeclarativeStep` —
     parse via `parse_json_to_declarative` / `parse_yaml_to_declarative`,
     assert exactly one route, remove it, return `route.steps[0].clone()`.
   - `fn rendered_err(doc: &str, is_json: bool) -> String` —
     `expect_err("route must be rejected").to_string()`.
2. Imports at top:
   `use camel_dsl::{parse_json_to_declarative, parse_yaml_to_declarative,
   DeclarativeStep, LanguageExpressionDef, ValueSourceDef};` plus
   `use serde_json::json;` and `use std::fs;`.
3. Write the nine tests below. The two `source_file` tests each start with
   `let dir = tempfile::tempdir().expect("tempdir");` (tempfile is already a
   camel-dsl dev-dependency) and pass ABSOLUTE paths in the fixture
   (`ScriptLoadContext::resolve` returns absolute paths untouched —
   yaml.rs:2533-2545).
4. Run `cargo test -p camel-dsl --test explicit_null_value_test` (with
   `CARGO_TARGET_DIR=/home/shared/tmp/dsl-explicit-null-value/target`) and
   record the outcome of every test. The route_ast.rs sources are untouched
   at this point (HEAD), so the outcomes below are the REQUIRED observation.

**Tests:** (executable specs — the contract; write exactly these, do not
invent additional test design)

1. `set_body_and_transform_value_null_is_json_null_literal`
   - setup: none.
   - action: for each of the 4 body cells with config `{value: null}` (JSON
     `{"value":null}`), parse and match `DeclarativeStep::SetBody(step)` →
     `step.value`.
   - assert: equals `ValueSourceDef::Literal(json!(null))` in all 4 cells.
   - command: `cargo test -p camel-dsl --test explicit_null_value_test`
   - expected at HEAD (pre-fix): FAIL — the load is rejected, so the parse
     helper's expect panics with a message containing
     `exactly one value source`.

2. `set_header_and_set_property_value_null_is_json_null_literal`
   - setup: none.
   - action: parse YAML `- set_header: {key: k, value: null}` →
     `DeclarativeStep::SetHeader(step)`; JSON
     `{"set_header":{"key":"k","value":null}}`; YAML
     `- set_property: {name: n, value: null}` →
     `DeclarativeStep::SetProperty(step)`; JSON
     `{"set_property":{"name":"n","value":null}}` (4 assertions).
   - assert: each lowers to `ValueSourceDef::Literal(json!(null))`.
   - command: same as test 1.
   - expected at HEAD: FAIL — same `exactly one value source` rejection.

3. `absent_value_with_simple_unchanged`
   - setup: none.
   - action: for each of the 4 body cells with config `{simple: "${body}"}`
     (JSON `{"simple":"${body}"}`), parse and extract the `SetBody` value;
     also parse `- set_header: {key: k, simple: "${body}"}` (both formats).
   - assert: body cells lower to
     `ValueSourceDef::Expression(LanguageExpressionDef { language: "simple",
     source: "${body}" })`; header lowers likewise.
   - command: same as test 1.
   - expected at HEAD: PASS — regression guard pinning unchanged
     absent-value behavior.

4. `value_null_with_valid_selector_is_exactly_one_error`
   - setup: none.
   - action: for each of the 4 body cells, loop over four VALID selectors
     combined with `value: null` and expect load failure for every
     combination: `{value: null, simple: "x"}` / `{value: null, rhai: "1 + 1"}`
     / `{value: null, jsonpath: "$.a"}` / `{value: null, xpath: "/a"}`
     (JSON renderings analogous, e.g. `{"value":null,"jsonpath":"$.a"}`),
     then render each error.
   - assert: every rendered error contains `exactly one value source`
     (16 combinations total).
   - command: same as test 1.
   - expected at HEAD: FAIL — each valid selector alone yields exactly one
     source, so the route loads and `expect_err` panics.

5. `value_null_with_language_source_pair_is_exactly_one_error`
   - setup: none.
   - action: for each of the 4 body cells with config
     `{value: null, language: "rhai", source: "1 + 1"}` (JSON
     `{"value":null,"language":"rhai","source":"1 + 1"}`), expect load
     failure.
   - assert: rendered error contains `exactly one value source`.
   - command: same as test 1.
   - expected at HEAD: FAIL — the valid pair alone loads; `expect_err`
     panics.

6. `value_null_with_language_only_keeps_pair_error`
   - setup: none.
   - action: for one YAML and one JSON body cell with config
     `{value: null, language: "rhai"}` (JSON
     `{"value":null,"language":"rhai"}`), expect load failure.
   - assert: rendered error contains `` `language` and `source` must be set
     together `` and does NOT contain `exactly one value source` (pair error
     precedence, checked before counting — design.md invariant).
   - command: same as test 1.
   - expected at HEAD: PASS — regression guard pinning error precedence.

7. `no_source_configs_are_exactly_one_error`
   - setup: none.
   - action: (a) for each of the 4 body cells with config `{}` (JSON `{}`),
     expect load failure; (b) for one YAML and one JSON cell with
     `- set_header: {key: k}` (JSON `{"set_header":{"key":"k"}}`) and one
     YAML and one JSON cell with `- set_property: {name: n}`
     (JSON `{"set_property":{"name":"n"}}`), expect load failure.
   - assert: every rendered error contains `exactly one value source` (the
     header/property no-source case requires their serde-required `key`/
     `name` to be present first — design.md invariant; `{}` on
     header/property without them is a serde missing-field error, out of
     scope).
   - command: same as test 1.
   - expected at HEAD: PASS — regression guard (no-source configs already
     error).

8. `value_null_with_missing_source_file_fails_with_file_error_first`
   - setup: `let dir = tempfile::tempdir().expect("tempdir");` — no file is
     created; the referenced name must not exist.
   - action: for one YAML and one JSON body cell with config
     `{value: null, source_file: "<abs>/missing-rc-4dh4c.rhai"}` (JSON
     `{"value":null,"source_file":"<abs>/missing-rc-4dh4c.rhai"}`), where
     `<abs>` is `dir.path().join("missing-rc-4dh4c.rhai")` rendered with
     `.display()`, expect load failure.
   - assert: rendered error contains `cannot read script file` AND the
     missing file name `missing-rc-4dh4c.rhai` (camel-api
     `read_script_source`, script_source.rs:59), and does NOT contain
     `exactly one value source` (`source_file` resolution and read run
     before the literal-conflict count — design.md invariant).
   - command: same as test 1.
   - expected at HEAD: PASS — regression guard pinning precedence.

9. `source_file_valid_file_lowers_and_conflicts_with_value_null`
   - setup: `let dir = tempfile::tempdir().expect("tempdir");` and
     `let script = dir.path().join("ok.rhai"); fs::write(&script,
     "1 + 1").expect("write fixture");` (no trailing newline; the lowered
     source must be exactly `1 + 1`).
   - action: (a) for one YAML and one JSON body cell with config
     `{source_file: "<abs ok.rhai>"}` and NO `value` (JSON
     `{"source_file":"<abs>"}`), parse and extract the `SetBody` value;
     (b) for one YAML and one JSON body cell with config
     `{value: null, source_file: "<abs ok.rhai>"}` (JSON
     `{"value":null,"source_file":"<abs>"}`), expect load failure.
   - assert: (a) lowers to `ValueSourceDef::Expression(LanguageExpressionDef
     { language: "rhai", source: "1 + 1" })` in both formats; (b) rendered
     error contains `exactly one value source` (the `source_file` + literal
     conflict branch, yaml.rs:2699-2704).
   - command: same as test 1.
   - expected at HEAD: (a) PASS; (b) FAIL — pre-fix the null collapses to
     absent, so the route loads as the rhai expression and `expect_err`
     panics. After Task 1.2: (b) passes.

**Acceptance:**
- The observed run at HEAD matches, test-by-test: 1, 2, 4, 5, 9(b) FAIL with
  the expected failure reasons above; 3, 6, 7, 8, 9(a) PASS. Record the
  observed per-test list in the task report; any deviation is a
  `test-design-gap: <what>` stop-and-report.
- `cargo fmt --check --all` exits 0;
  `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0 (test
  code only — no production file changed in this task).
- No `unwrap()` outside tests; no new lint suppressions; only this new test
  file added (git status shows exactly one new path).

- [x] 1.1

### Task 1.2: Apply the deserialize_present_value fix (GREEN + gates)

**Files:**
- `crates/camel-dsl/src/route_ast.rs` (modified)

**Steps:**
1. Add this helper near the value-source config structs (above
   `SetHeaderData`, `route_ast.rs:744`), with the doc comment stating its
   purpose (rc-4dh4c) and the absent-vs-null contract:
   ```rust
   /// Deserialize a value-source `value` field, preserving an explicit JSON
   /// `null` as a provided literal distinct from an absent field (rc-4dh4c).
   ///
   /// serde calls this hook only when the key is present; an absent key takes
   /// `#[serde(default)]` and stays `None`. A present `null` therefore yields
   /// `Some(Value::Null)` and counts as one value source, while absence
   /// counts as none.
   fn deserialize_present_value<'de, D>(
       deserializer: D,
   ) -> Result<Option<serde_json::Value>, D::Error>
   where
       D: serde::Deserializer<'de>,
   {
       serde_json::Value::deserialize(deserializer).map(Some)
   }
   ```
2. Change `SetBodyConfig.value` (`route_ast.rs:848`) from
   `#[serde(default)]` to
   `#[serde(default, deserialize_with = "deserialize_present_value")]`.
   Do not change the field type (`Option<serde_json::Value>` stays).
3. Apply the identical attribute change to `SetHeaderData.value`
   (`route_ast.rs:749`) and `SetPropertyData.value` (`route_ast.rs:774`).
4. Run the Task 1.1 suite and then the whole crate:
   `cargo test -p camel-dsl --test explicit_null_value_test` and
   `cargo test -p camel-dsl` (with the mission `CARGO_TARGET_DIR`); both
   must be green, including the previously red tests 1, 2, 4, 5, 9(b).
5. Run the remaining gates: `cargo fmt --check --all`,
   `cargo clippy -p camel-dsl --all-targets -- -D warnings`,
   `cargo xtask schema --check`; fix anything they flag.

**Tests:** (verification — the suite was authored in Task 1.1; this task
turns it green and keeps the crate green)
- `cargo test -p camel-dsl --test explicit_null_value_test`: 9/9 pass
  (expected: the red list from Task 1.1 flips to green; guards stay green).
- `cargo test -p camel-dsl`: no existing test regresses; in particular
  `value_source_map_rejection_test` (bare `set_body: null` literal,
  wrapped-object literal, rejection messages) passes unchanged.

**Acceptance:**
- The three `value` fields carry
  `#[serde(default, deserialize_with = "deserialize_present_value")]`; no
  other struct or field is touched; field types unchanged everywhere (no
  `Option<Option<...>>` anywhere).
- `cargo test -p camel-dsl --test explicit_null_value_test` exits 0 with all
  9 tests; `cargo test -p camel-dsl` exits 0.
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo xtask schema --check` exits 0 (generated schema semantically
  unchanged — proposal acceptance criterion; schemars ignores
  `deserialize_with`, so expect zero schema diff; additional ts-rs
  deserialize_with warnings are nonfatal, see design.md).

- [x] 1.2
