# Tasks: dsl-language-shorthands

Single-phase change. Deliverable: `js`/`minijinja` inline shorthand keys across the camel-dsl expression surface + canonical `log.message` allowed-set error + schema/docs sync.

## camel-dsl

### Task 1.1: Add `js`/`minijinja` shorthand fields to the parse-tree structs and fix every in-crate construction site

**Files:**
- `crates/camel-dsl/src/route_ast.rs` (modified)
- `crates/camel-dsl/src/rest.rs` (modified)
- `crates/camel-dsl/src/mcp.rs` (modified)
- `crates/camel-dsl/src/yaml.rs` (modified)

**Steps:**
1. In `crates/camel-dsl/src/route_ast.rs`, add two `#[serde(default)]` fields `pub js: Option<String>` and `pub minijinja: Option<String>` to these 11 structs, each with the same doc-comment style as the existing shorthand fields ("Inline JavaScript expression shorthand; lowers to language `js`."): `LoopWhileExpr` (~line 565), `SetHeaderData` (~795), `SetPropertyData` (~805), `SetBodyConfig` (~880), `LogMessageExpr` (~934), `PredicateBlock` (~981), `SplitExpressionConfig` (~1131), `ScriptData` (~1742), `DynamicRouterData` (~2933), `RoutingSlipData` (~2978), `RecipientListData` (~3009). Place them after the existing `xpath`/`rhai` shorthand fields (for `ScriptData`: after `source_file`). Line numbers drift — locate by struct name.
2. In `crates/camel-dsl/src/rest.rs`, update the three `SetHeaderData { .. }` struct literals (~lines 591, 612, 1017) adding `js: None, minijinja: None` in the same field order.
3. In `crates/camel-dsl/src/mcp.rs`, update the `SetHeaderData { .. }` literal (~line 1658) the same way.
4. In `crates/camel-dsl/src/yaml.rs`, update the destructured struct-literal rebuilds that pattern-match or construct these structs: in the `SetBodyData::Config(SetBodyConfig { .. })` destructures in the `set_body` (~1244) and `transform` (~1273) arms, the `SplitExpressionYaml::Config(SplitExpressionConfig { .. })` destructure (~1428), and the `DynamicRouterData { .. }` (~1656), `RoutingSlipData { .. }` (~1728), and `RecipientListData { .. }` (~1761) destructures, bind the new fields as `js: _, minijinja: _` inside the pattern (deterministic neutralization — keeps `cargo clippy -p camel-dsl --all-targets -- -D warnings` green with no unused-variable or let-underscore-drop exposure). Do NOT yet thread them into `ExprSourceArgs` (Task 1.2 owns the resolver).
5. Run `cargo check -p camel-dsl` and fix any remaining construction-site errors the compiler reports (the two new fields break exhaustive struct literals only).

**Tests:**
- No new behavioral tests in this task (serde-level acceptance only). Compile gate is the acceptance.

**Acceptance:**
- `cargo check -p camel-dsl` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0.

- [x] 1.1

### Task 1.2: Wire `js`/`minijinja` through the shared resolver, vocabulary constants, and error texts; parse+lower tests

**Files:**
- `crates/camel-dsl/src/yaml.rs` (modified)
- `crates/camel-dsl/tests/log_message_explicit_null_test.rs` (modified)

**Steps:**
1. Extend `struct ExprSourceArgs` (~yaml.rs:2583) with `js: Option<String>` and `minijinja: Option<String>` fields.
2. In `fn resolve_script_expression` (~yaml.rs:2626): destructure the new fields; extend the `source_file` conflict guard (`simple.is_some() || rhai.is_some() || jsonpath.is_some() || xpath.is_some()`) with `|| js.is_some() || minijinja.is_some()`; add two selected arms mapping `js` → `LanguageExpressionDef { language: "js".to_string(), source }` and `minijinja` → `LanguageExpressionDef { language: "minijinja".to_string(), source }`, placed after the `xpath` arm.
3. Extend `const VALUE_SOURCE_ALTERNATIVES` (~2411) to end with `` `js`, `minijinja` ``; extend `VALUE_SOURCE_CONFIG_KEYS` from `[&str; 8]` to `[&str; 10]` with `"js", "minijinja"`; extend `VALUE_SOURCE_FIELD_ORDER` from `[&str; 7]` to `[&str; 9]` with `"js", "minijinja"`.
4. Extend the error texts: `exactly_one_source_error` (~2598) list gains `` `js`, or `minijinja` ``; `value_source_exactly_one_error` (~2606) list gains `` `js`, or `minijinja` ``. Keep the exact prefix substrings ("must define exactly one source form", "must define exactly one value source") unchanged — tests assert them.
5. In `fn parse_value_source` (~2712), extend the count with `if args.js.is_some() { count += 1; }` and `if args.minijinja.is_some() { count += 1; }`.
6. Update the `resolve_script_expression` doc comment (~2616): the shorthand enumerations gain `js`/`minijinja`.
7. Thread `js`/`minijinja` into all 13 production `ExprSourceArgs` construction sites, swapping the Task 1.1 `js: _, minijinja: _` pattern bindings for named bindings: `log.message` (~1125), `set_header` (~1151), `set_property` (~1224), `set_body` (~1255), `transform` (~1284), `script` (~1303 — pass the `ScriptData`'s new fields here; the legacy four stay `None`), `split.expression` (~1438), `dynamic_router` (~1669), `routing_slip` (~1740), `recipient_list` (~1775), `set_header_if_absent` (~2145), `parse_predicate_block` (~2373), `parse_loop_while_expr` (~2395), plus the test helper at ~4222.
8. Update the `EXACTLY_ONE_ERROR` const in `crates/camel-dsl/tests/log_message_explicit_null_test.rs` (~line 19) — it pins the full payload with exact equality — to the new expected payload constructed by step 4 (`` `value`, `language+source`, `source_file`, `simple`, `rhai`, `jsonpath`, `xpath`, `js`, or `minijinja` ``).
9. Extend the `value: null` selector-combo coverage in `crates/camel-dsl/tests/log_message_explicit_null_test.rs`: the test that iterates selector forms combined with `value: null` gains `js` and `minijinja` combos asserting the same null error, sourced_file-combos excluded (no file IO assertion applies to the string-key combos).

**Tests:**
- `script_js_shorthand_lowers_to_js`: route yaml `- script: { js: "exchange.id" }` → `parse_yaml_to_declarative` → step is `DeclarativeStep::Script` with expression `language == "js"` and `source == "exchange.id"`.
- `script_minijinja_shorthand_lowers_to_minijinja`: `- script: { minijinja: "{{ body }}" }` → language `"minijinja"`, source `"{{ body }}"`.
- `transform_js_and_minijinja_shorthands_lower`: `- transform: { js: "body + '_p'" }` and `- transform: { minijinja: "{{ body }}-out" }` → `SetBodyStepDef.value` is `ValueSourceDef::Expression` with the right language/source.
- `set_header_js_shorthand_lowers`: `set_header: { key: k, js: "exchange.id" }` → expression language `"js"`, source `"exchange.id"`; and `set_header: { key: k, minijinja: "{{ body }}" }` → language `"minijinja"`, source `"{{ body }}"`.
- `set_body_js_shorthand_lowers`: `set_body: { js: "exchange.id" }` → `SetBodyStepDef.value` is `ValueSourceDef::Expression` with language `"js"` and source `"exchange.id"`.
- `predicate_js_shorthand_lowers`: `filter: { js: "exchange.id != null", steps: [{ stop: true }] }` → `FilterStepDef.predicate` language `"js"`, source `"exchange.id != null"`; and `filter: { minijinja: "{{ body == 'x' }}", steps: [{ stop: true }] }` → language `"minijinja"` (parse+lower only — minijinja rejects predicates at runtime).
- `loop_while_minijinja_shorthand_lowers`: `loop: { while: { minijinja: "{{ body }}" }, steps: [{ stop: true }] }` → while-expression language `"minijinja"`, source `"{{ body }}"`.
- `split_expression_js_shorthand_lowers`: `split: { expression: { js: "body.split(',').length" }, aggregation: last_wins, steps: [{ stop: true }] }` → split expression language `"js"`, source `"body.split(',').length"`.
- `log_message_js_shorthand_lowers`: `log: { message: { js: "exchange.id" } }` → message `ValueSourceDef::Expression` language `"js"`, source `"exchange.id"`; `log: { message: { minijinja: "{{ body }}" } }` → language `"minijinja"`, source `"{{ body }}"`.
- `json_entry_point_js_shorthand_lowers`: the same log.message config through `parse_json_to_declarative` (JSON body) → language `"js"` for `js: "exchange.id"` and language `"minijinja"` for `minijinja: "{{ body }}"` (both keys, both entry points).
- `js_and_minijinja_together_rejected`: `set_body: { js: "a", minijinja: "b" }` → error contains "must define exactly one value source".
- `js_with_source_file_rejected`: temp route file on disk with `set_body: { js: "a", source_file: "missing.js" }` where `missing.js` does NOT exist → error contains "set_body must define exactly one source form" (the shared resolver's exactly-one error — the resolver conflict guard runs before the value-source count and before any file IO, so NO file-not-found diagnostic appears).
- `minijinja_with_source_file_rejected`: same temp-route arrangement with `minijinja: "b"` → same "must define exactly one source form" error, no file IO.
- `js_with_source_rejected`: `set_body: { js: "a", source: "b", language: "js" }` → exactly-one value-source error (no `source_file` here, so the value-source count rejects).
- `unknown_language_passes_parse`: `set_body: { language: "no-such-language", source: "x" }` → parse succeeds with the language string carried through verbatim (parse-only assertion; runtime language resolution is unchanged and NOT asserted here — out of crate scope).
- `set_header_if_absent_js_shorthand_lowers`: `set_header_if_absent: { key: k, js: "exchange.id" }` → expression language `"js"`, source `"exchange.id"`.

**Acceptance:**
- `cargo test -p camel-dsl --lib` exits 0 (all new + existing yaml tests).
- `cargo test -p camel-dsl --test log_message_explicit_null_test` exits 0.
- Preserved-spec scenarios ride the existing untouched tests, which must stay green: "source_file alone is accepted", "source and source_file together are rejected", "no source form is rejected", "shorthand field and source_file together are rejected" (rhai), "null with no/with selector" (existing combos), "valid non-null forms are unchanged".
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0.
- Lowering and conflict tests behave as follows across the wiring boundary (verified against yaml.rs:2641-2661,2717-2752): BEFORE Task 1.2, the two missing-file conflict tests fail their assertions with FILE diagnostics (the pre-1.2 resolver conflict guard does not include the new keys, so `source_file` resolution runs and `missing.js` is not found); `js_with_source_rejected` fails its assertion because `js` + `language`+`source` parses successfully (only the resolver arms are missing); `js_and_minijinja_together_rejected` passes in BOTH states (neither key selects a source form before 1.2, so the exactly-one error fires either way). ALL tests in this task pass only after ALL of Task 1.2's steps (guard extension, resolver arms, constants, error texts, count, threading).

- [x] 1.2

### Task 1.3: Canonical log.message allowed-set error

**Files:**
- `crates/camel-dsl/src/compile.rs` (modified)

**Steps:**
1. Rewrite the `compile_log_message` rejection arm (~compile.rs:2444-2465): replace `"canonical v2 only supports log expressions in simple language; got `{language}`"` with `format!("log.message: canonical v2 log messages only support the simple language (allowed languages: simple); got `{language}`")`. Keep the `ValueSourceDef::Literal` and `Expression { language: "simple" }` pass-through branches byte-identical.
2. Update the existing test `compile_log_message_expression_non_simple_rejected` (~compile.rs:5893) to also assert the error message contains "allowed languages: simple", "log.message", and the offending language name.
3. Add the new canonical-boundary tests below.

**Tests:**
- `compile_log_message_expression_non_simple_rejected` (updated): expression `language: "rhai"` → `compile_log_message` errors; message contains "log.message", "allowed languages: simple", "rhai".
- `compile_log_message_unregistered_language_rejected`: expression `language: "no-such-language"` → same error naming "no-such-language" and "allowed languages: simple".
- `compile_log_message_simple_still_passes`: expression `language: "simple", source: "Got ${header.h}"` → Ok with source unchanged.
- `canonical_route_with_js_log_message_fails_conversion`: routes with `log: { message: { js: "exchange.id" } }` parsed through BOTH entry points (YAML via `parse_yaml_to_declarative`, JSON via `parse_json_to_declarative`), then `compile_declarative_route_to_canonical(route, false)` on each → `Err(CamelError::RouteError)` whose message contains "log.message", "js", and "allowed languages: simple".
- `canonical_route_with_minijinja_log_message_fails_conversion`: same arrangement with `log: { message: { minijinja: "{{ body }}" } }`, both entry points → RouteError naming "log.message", "minijinja", "allowed languages: simple".
- `canonical_route_with_rhai_log_message_fails_conversion`: `log: { message: { rhai: "1 + 1" } }` → RouteError naming "log.message", "rhai", "allowed languages: simple".
- `canonical_route_with_unregistered_log_message_language_fails_conversion`: `log: { message: { language: "no-such-language", source: "x" } }` → RouteError naming "log.message", "no-such-language", "allowed languages: simple".
- `canonical_route_with_bare_string_log_converts`: route yaml `log: "Got ${header.h}"` → `compile_declarative_route_to_canonical` Ok; canonical `Log` step message == "Got ${header.h}".
- `canonical_route_with_wrapped_simple_log_converts`: route yaml `log: { message: { simple: "Got ${header.h}" } }` → Ok; canonical `Log` step message == "Got ${header.h}" unchanged.

**Acceptance:**
- `cargo test -p camel-dsl --lib` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0.

- [x] 1.3

### Task 1.4: Schema regeneration, docs enumeration sync, full local gates

**Files:**
- `schemas/dsl/route-schema.json` (modified — regenerated)
- `schemas/ts/` (modified — regenerated)
- `crates/camel-lint/schema/route-schema.json` (modified — regenerated)
- `docs/src/yaml-dsl/step-verbs/index.md` (modified)
- `docs/src/yaml-dsl/step-verbs/basic.md` (modified)
- `docs/src/yaml-dsl/step-verbs/resilience.md` (modified)

**Steps:**
1. Run `cargo xtask schema` from the worktree root (regenerates `schemas/dsl/route-schema.json`, `schemas/ts/`, and syncs `crates/camel-lint/schema/route-schema.json`; no hand edits).
2. `docs/src/yaml-dsl/step-verbs/index.md` ~line 8: change "`simple`, `rhai`, `jsonpath`, `xpath`, `source_file`, or `language` paired with `source`" to "`simple`, `rhai`, `jsonpath`, `xpath`, `js`, `minijinja`, `source_file`, or `language` paired with `source`".
3. `docs/src/yaml-dsl/step-verbs/basic.md` ~line 76 (log `message` field): the expression-object enumeration gains `js`, `minijinja` — "`simple`, `rhai`, `jsonpath`, `xpath`, `js`, `minijinja`, or `language`+`source`".
4. `docs/src/yaml-dsl/step-verbs/basic.md` ~line 149 (set_body config): the expression-field enumeration gains `js`, `minijinja` — "`simple`, `rhai`, `jsonpath`, `xpath`, `js`, `minijinja`, `language`+`source`".
5. `docs/src/yaml-dsl/step-verbs/basic.md` `set_header` field table (~lines 95-103): add two rows after the `xpath` row — `| `js` | string | no | JavaScript expression |` and `| `minijinja` | string | no | MiniJinja template expression |`.
6. `docs/src/yaml-dsl/step-verbs/basic.md` `set_property` field table (~lines 130-137): add the same two rows after the `xpath` row.
7. `docs/src/yaml-dsl/step-verbs/resilience.md` ~line 65-66 (while predicate fields): gains `js`, `minijinja` — "(`simple`, `rhai`, `jsonpath`, `xpath`, `js`, `minijinja`, `language`+`source`)".
8. Do NOT touch `docs/src/yaml-dsl/step-verbs/transformation.md` (its line is a script→transform migration note, not a shorthand-set enumeration).

**Tests:**
- No new tests; gates verify.

**Acceptance:**
- `cargo xtask schema --check` exits 0.
- `bash scripts/gates-local.sh` exits 0 (transient systemd-run unit polled in-turn; `GATES_LANES` default; the camel-dsl lane per AGENTS.md:228 runs `cargo test -p camel-dsl` inside it).
- `openspec validate dsl-language-shorthands --type change --json` reports valid.
- Docs evidence via exact-string grep: `rg -Fc 'js`, `minijinja' docs/src/yaml-dsl/step-verbs/index.md docs/src/yaml-dsl/step-verbs/basic.md docs/src/yaml-dsl/step-verbs/resilience.md` reports the four prose enumerations (index.md:8, basic.md log message, basic.md set_body, resilience.md while fields), and `rg -Fc '| `js` | string | no |' docs/src/yaml-dsl/step-verbs/basic.md` and `rg -Fc '| `minijinja` | string | no |' docs/src/yaml-dsl/step-verbs/basic.md` each report 2 (the `set_header` and `set_property` table rows).

- [x] 1.4
