# Design: dsl-language-shorthands

## Probe findings (mission-order obligations)

### The one shorthand parser

The DSL has ONE shorthand parser: `resolve_script_expression` (`crates/camel-dsl/src/yaml.rs`, ~:2626) with the named-fields parameter struct `ExprSourceArgs` (~:2583). Shorthand "keys" are serde struct fields, not string prefixes: `simple`, `rhai`, `jsonpath`, `xpath` (+ `language`+`source`, `source_file`). `#[serde(deny_unknown_fields)]` on the parse-tree structs rejects any other key at deserialization — **this is why `js:`/`minijinja:` are rejected today** (unknown field `js`); there is no later language-vocabulary gate. The languages themselves are fully supported otherwise: `language: js`+`source:` works, and `source_file` extension inference already maps `.js` → `js`, `.jinja`/`.jinja2` → `minijinja`.

Vocabulary is enumerated in: `VALUE_SOURCE_ALTERNATIVES` (~2411), `VALUE_SOURCE_CONFIG_KEYS` (~2416), `VALUE_SOURCE_FIELD_ORDER` (~2429), `exactly_one_source_error` (~2598), `value_source_exactly_one_error` (~2606), the resolver doc comment (~2616), the `source_file` conflict check (~2654), and the count in `parse_value_source` (~2725).

### Every position using the resolver (all 13 production sites)

`log.message`, `set_header`, `set_header_if_absent`, `set_property`, `set_body`, `transform`, `script`, `split.expression`, `filter`/`when` predicates (`parse_predicate_block`), `loop.while` (`parse_loop_while_expr`), `dynamic_router`, `routing_slip`, `recipient_list`. The JSON entry point (`json.rs`) deserializes into the same `RouteDslRoutes` AST, so both formats are covered by the struct change.

### Parse-tree structs (route_ast.rs, all `deny_unknown_fields`)

Eleven AST structs carry source-form fields:

- Full shorthand vocabulary today (`simple`/`rhai`/`jsonpath`/`xpath`): `LoopWhileExpr`, `SetHeaderData`, `SetPropertyData`, `SetBodyConfig`, `LogMessageExpr`, `PredicateBlock`, `SplitExpressionConfig`. These gain `js` + `minijinja`.
- URI-producing subset with `simple`/`rhai` only: `DynamicRouterData`, `RoutingSlipData`, `RecipientListData`. These gain `js` + `minijinja` and keep their existing subset.
- `ScriptData` has NO shorthand fields today (`language`+`source`, `source_file` only; the `script` arm passes `None` for all four shorthands). It gains exactly the two new keys — `script` accepts `js:`/`minijinja:`; the mission does not add the four legacy shorthands to `script`.

In-crate struct-literal construction sites must gain the new fields or the crate will not compile: `SetHeaderData` literals in `rest.rs` (~591, ~612, ~1017) and `mcp.rs` (~1658), plus the destructured rebuild literals inside the resolver call-site arms (`yaml.rs` ~1244/1273 `SetBodyConfig`, ~1428 `SplitExpressionConfig`, ~1656 `DynamicRouterData`, ~1728 `RoutingSlipData`, ~1761 `RecipientListData`).

### Shorthand ≠ runtime capability (glossary)

Adding the shorthand keys changes ONLY parsing and lowering: a shorthand lowers to `LanguageExpressionDef { language, source }`; evaluation still happens later through the language registry, per position's step semantics. `minijinja` rejects predicates (`create_predicate` → `NotSupported`, `camel-language-minijinja/src/lib.rs:55`) and cannot execute `script` steps (which require a mutating expression, `camel-core` step compiler ~752–776), so a `minijinja:` predicate or `script:` lowers at parse but fails at step compile time — same as authoring `language: minijinja` + `source:` today. The working MiniJinja example surface is `transform`/`set_body` (value-producing positions). `js` supports predicates and script steps. Examples in tests reflect this: `script`/predicate cases are parse-and-lower assertions, execution assertions use `transform`/`set_body` or `js`.

### Canonical log language constraint (probed)

- The canonical boundary is `compile_log_message` (`compile.rs` ~2444–2465), called only from `compile_declarative_step_to_canonical` (~2284). Non-`simple` expressions hard-fail the canonical conversion; the v1 path (`BuilderStep::DeclarativeLog` at ~1603) evaluates ANY registered language via `compile_value_source`.
- Runtime semantics probed exhaustively: every lowering of `CanonicalStepSpec::Log { message: String }` produces `BuilderStep::Log` (`compile.rs` ~650; camel-core `commands.rs` ~1123) → `LogProcessor` (`camel-processor/src/log.rs`) which logs the string **verbatim, no evaluation** — even `simple` expressions are not interpolated on the canonical path today.
- `CanonicalStepSpec` is `#[non_exhaustive]` in camel-api; making `Log` carry an expression would change camel-api + camel-core.

### Decision: canonical `log.message` accepted set stays `{simple}`

The mission delegates the shape; the probe fixes it. Widening to `rhai`/`js`/`minijinja` would lower routes that log raw source text verbatim (silent semantic break, worse than today's honest rejection), and the proper widening needs a camel-api wire-contract change — outside this single-crate change. A full-vocabulary accept-all would also remove the rejection boundary the mission requires ("rejecting an unknown language with the allowed-set error"). What changes: the rejection **error names the allowed set** (`log.message: canonical v2 log messages only support the simple language (allowed languages: simple); got `{language}``), and a spec ADD requirement codifies the boundary (currently undocumented in canon). The bare-string default (`simple`) is unchanged.

### Language names verified

`camel-language-js` → `js` (`src/language.rs:117`); `camel-language-minijinja` → `minijinja` (`src/lib.rs:52`). Existing: `simple`, `rhai`, `jsonpath`, `xpath`.

## Approach

1. **route_ast.rs**: add `pub js: Option<String>` and `pub minijinja: Option<String>` (`#[serde(default)]`, doc-commented like the other shorthands) to the 11 structs (`ScriptData` gains only these two; the other ten per the struct section below). Update the in-crate struct-literal construction sites (`rest.rs` ×3, `mcp.rs` ×1) and the destructured rebuild literals in `yaml.rs`.
2. **yaml.rs**: extend `ExprSourceArgs` with `js`/`minijinja`; resolver arms map them to `"js"`/`"minijinja"`; extend the three vocabulary constants, both exactly-one error texts, the resolver doc comment, the `source_file` conflict check, and the `parse_value_source` count; thread the new fields through all 13 production sites + the test helper. `script` wires `js`/`minijinja` (its legacy-shorthand arguments stay `None`).
3. **compile.rs**: rewrite the `compile_log_message` rejection to name the allowed set. Add unit tests for the boundary.
4. **Schema**: `cargo xtask schema` regenerates `schemas/dsl/route-schema.json`, `schemas/ts/`, and syncs `crates/camel-lint/schema/route-schema.json`.
5. **Tests** (camel-dsl): parse+lower tests for `js:`/`minijinja:` in representative positions (transform/set_body, set_header, predicate, log.message, script) — predicate and `script` cases assert parse+lowering only (minijinja cannot execute predicates or scripts; js can, and its execution path is unchanged); exactly-one conflict tests (`js`+`minijinja`, `js`+`source_file`); canonical log boundary tests (parse accepts, canonical rejects with allowed-set error including an unregistered `language` name, simple passes, bare-string default unchanged).

## Affected crates

- `camel-dsl`: implementation + tests (yaml.rs, route_ast.rs, compile.rs).
- Schema artifacts (`schemas/dsl/route-schema.json`, `schemas/ts/`, `crates/camel-lint/schema/route-schema.json`): regenerated, no hand edits.

## Architecture boundaries

DSL-layer only. The resolver stays the single source-form authority; languages are still resolved by name through the shared language registry at runtime (no parse-time registry lookups added). No camel-api/camel-core contract changes; the canonical log boundary is codified in spec instead of widened in code.

## Spec disposition

- MODIFIED: "Script file source on expression objects" (shorthand set enumeration + scenario given-lists extended, all existing scenario headers preserved); "log.message wrapped explicit null is rejected at load" (valid-forms scenario extended with the new keys, header preserved).
- ADD: canonical `log.message` language boundary requirement (the `compile_log_message` gate, accepted set `{simple}`, allowed-set error).
- `skip_specs` NOT used — the canon enumerates the shorthand set.
