# Tasks: route-trace-attributes

## Phase 1: Load-time trace block and validation

### Task 1.1 — camel-api trace attribute grammar, value type, and typed error

- Files:
  - `crates/camel-api/src/trace_attributes.rs` (new)
  - `crates/camel-api/src/lib.rs` (modified)
  - `crates/camel-api/src/error.rs` (modified)
- Steps:
  1. Create `crates/camel-api/src/trace_attributes.rs` with `///` docs on every public item (module, consts, enum variants and fields, fns) and:
     - `pub const MAX_TRACE_ATTRIBUTES: usize = 16;`
     - `pub const MAX_TRACE_ATTRIBUTE_KEY_LEN: usize = 64;`
     - `pub const MAX_TRACE_ATTRIBUTE_VALUE_LEN: usize = 256;`
     - `#[non_exhaustive] #[derive(Debug, Clone, PartialEq, Eq)] pub enum TraceAttributeValue { String(String), Bool(bool), Number(serde_json::Number) }` with `#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]` and `#[cfg_attr(feature = "schema", schemars(untagged))]`, plus `pub fn from_json(value: &serde_json::Value) -> Option<Self>` accepting only `Value::String`, `Value::Bool`, `Value::Number` (`None` for null/array/object).
     - `#[non_exhaustive] #[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)] pub enum TraceAttributeError` with exact variants/fields: `InvalidKey { route_id: String, key: String }`, `ReservedKey { route_id: String, key: String }`, `ExpressionValue { route_id: String, key: String }`, `ValueTooLong { route_id: String, key: String, len: usize, max: usize }`, `TooManyAttributes { route_id: String, count: usize, max: usize }`. Every entry-variant Display includes `trace.attributes.{key}`; `TooManyAttributes` Display includes `trace.attributes` and NOT `trace.attributes.`; all include `route_id`.
     - `pub fn is_reserved_trace_attribute_key(key: &str) -> bool`: true for `messaging.system`, `route_id`, `correlation_id`, `step_index`, `duration_ms`, `camel.expression.class`, `camel.expression.position`, and any key with `key.starts_with("exception.")`.
     - `pub fn is_valid_trace_attribute_key(key: &str) -> bool`: key length in `chars()` <= 64, split on `.`, at least 2 segments, every segment non-empty, first char lowercase ASCII `a-z`, rest `a-z0-9_-`.
     - `pub fn validate_trace_attributes(route_id: &str, attributes: &BTreeMap<String, TraceAttributeValue>) -> Result<(), TraceAttributeError>` in this order: (a) `attributes.len() > 16` -> `TooManyAttributes { route_id, count, max: 16 }`; (b) iterate entries in `BTreeMap` order: reserved key first -> `ReservedKey`; then `!is_valid_trace_attribute_key` -> `InvalidKey`; then for `TraceAttributeValue::String(s)`: if `s.contains("${") || s.contains("#{")` -> `ExpressionValue`; else if `s.chars().count() > 256` -> `ValueTooLong { route_id, key, len: chars().count(), max: 256 }`; bool/number pass.
  2. Add `pub mod trace_attributes;` and re-export `TraceAttributeError`, `TraceAttributeValue`, `MAX_TRACE_ATTRIBUTES`, `MAX_TRACE_ATTRIBUTE_KEY_LEN`, `MAX_TRACE_ATTRIBUTE_VALUE_LEN`, `is_reserved_trace_attribute_key`, `is_valid_trace_attribute_key`, `validate_trace_attributes` in `crates/camel-api/src/lib.rs`.
  3. Add `CamelError::TraceAttribute(#[from] crate::trace_attributes::TraceAttributeError)` in `error.rs` with `#[error(transparent)]`; add arms in `Clone` (`Self::TraceAttribute(e) => Self::TraceAttribute(e.clone())`), `classify()` -> `"config"`, and `variant_name()` -> `"TraceAttribute"`.
  4. Register the new variant in `error.rs` test `variant_name_covers_all_variants`: add case `(CamelError::TraceAttribute(TraceAttributeError::ReservedKey { route_id: "r".into(), key: "duration_ms".into() }), "TraceAttribute")` and change `cases.len()` assert from `33` to `34`.
- Tests (write first, verify RED before steps 1-4):
  - `key_grammar_accepts_lowercase_dotted_segments` — `is_valid_trace_attribute_key` true for `app.tier`, `a.b-c.d_e`, and a 64-char valid key (`a.` + 62 lowercase chars); false for `tenant`, `App.Tenant`, `a..b`, `.a.b`, `a.b.`, and a 65-char key. `command`: `cargo test -p camel-api --lib trace_attributes`.
  - `reserved_key_detection_precedes_grammar` — map `{duration_ms: Bool(true)}` gives `Err(ReservedKey { route_id: "r", key: "duration_ms" })`; same for each reserved key including `messaging.system`, `camel.expression.class`, `camel.expression.position`, `exception.note`; `exception` (no dot) gives `Err(InvalidKey { route_id: "r", key: "exception" })`.
  - `too_many_attributes_reports_count_cap_and_path` — 17 valid entries with route id `count-route` -> `Err(TooManyAttributes { route_id: "count-route", count: 17, max: 16 })`; `to_string()` contains `count-route` and `trace.attributes` and not `trace.attributes.`.
  - `value_too_long_reports_len_and_path` — 257-char string value on `app.tier` with route id `len-route` -> `Err(ValueTooLong { route_id: "len-route", key: "app.tier", len: 257, max: 256 })`; message contains `len-route` and `trace.attributes.app.tier`.
  - `residual_expression_value_rejected` — fixture A `{app.tier: "#{header.tier}"}` route `expr-route` -> `Err(ExpressionValue { route_id: "expr-route", key: "app.tier" })`; fixture B `{app.other: "x${env:Y}"}` route `expr-route` -> `Err(ExpressionValue { route_id: "expr-route", key: "app.other" })`; messages contain `expr-route` and `trace.attributes.app.tier` / `trace.attributes.app.other`.
  - `bool_and_number_values_pass` — valid `String`, `Bool`, `Number` entries -> `Ok(())`.
  - `expected`: all RED before implementation, GREEN after.
- Acceptance: `cargo test -p camel-api` exits 0; `cargo clippy -p camel-api --all-targets -- -D warnings` exits 0; `cargo fmt --check --all` exits 0; `cargo xtask lint-non-exhaustive` exits 0; `cargo xtask lint-missing-docs-ratchet` exits 0.
- [x] 1.1

### Task 1.2 — camel-core RouteDefinition trace field and staging typed rejection

- Files:
  - `crates/camel-core/src/lifecycle/application/route_definition.rs` (modified)
  - `crates/camel-core/src/lifecycle/domain/error.rs` (modified)
  - `crates/camel-core/src/lib.rs` (modified)
  - `crates/camel-core/src/lifecycle/adapters/runtime_execution.rs` (modified)
  - `crates/camel-core/src/lifecycle/application/runtime_bus.rs` (modified)
  - `crates/camel-core/src/lifecycle/application/commands.rs` (modified)
  - `crates/camel-core/src/lifecycle/adapters/route_controller.rs` (modified)
  - `crates/camel-core/src/lifecycle/adapters/route_compiler_ext.rs` (modified)
  - `crates/camel-core/src/lifecycle/adapters/route_compiler_ext_tests.rs` (modified)
  - `crates/camel-core/tests/trace_attributes_staging_test.rs` (new)
- Steps:
  1. Add `pub(crate) trace_attributes: Option<BTreeMap<String, camel_api::TraceAttributeValue>>` as the LAST field of `RouteDefinition` (init `None` in `RouteDefinition::new`), add documented `pub fn with_trace_attributes(mut self, attributes: BTreeMap<String, camel_api::TraceAttributeValue>) -> Self` (sets `Some(attributes)`) and documented `pub fn trace_attributes(&self) -> Option<&BTreeMap<String, camel_api::TraceAttributeValue>>`.
  2. In `route_controller.rs::build_managed_route`, immediately after `let route_id = definition.route_id().to_string();` (currently line 696, before host admission and before any destructure), when `let Some(ref map) = definition.trace_attributes`, call `camel_api::validate_trace_attributes(&route_id, map).map_err(CamelError::TraceAttribute)?`. The existing `let RouteDefinition { ... } = definition;` destructure already ends with `..`; no change needed there.
  2a. In `route_compiler_ext.rs::compile_route_impl`, next to the existing `validate_route_admission` check (around line 773, the hot-reload swap path used by `execute_reload_actions` and `watch_and_reload`), add: `if let Some(map) = def.trace_attributes.as_ref() { camel_api::validate_trace_attributes(def.route_id(), map).map_err(CamelError::TraceAttribute)?; }`.
  3. Preserve the typed error through the context registration path:
     - `lifecycle/domain/error.rs`: add documented `DomainError::TraceAttribute(camel_api::TraceAttributeError)`; Display delegates `write!(f, "{err}")`.
     - `lib.rs` `impl From<lifecycle::domain::DomainError> for CamelError`: add arm `lifecycle::domain::DomainError::TraceAttribute(err) => CamelError::TraceAttribute(err)`.
     - `runtime_execution.rs::to_domain`: add arm `CamelError::TraceAttribute(err) => DomainError::TraceAttribute(err)`.
     - `runtime_bus.rs::register_route`: add arm `Err(CamelError::TraceAttribute(err)) => Err(CamelError::TraceAttribute(err))` before the catch-all `Err(other)`.
     - `commands.rs` at both `DomainError::HostCapability` boundary matches (lines ~255 and ~319): add `DomainError::TraceAttribute(err) => CamelError::TraceAttribute(err)`.
- Tests (write first in `trace_attributes_staging_test.rs`, verify compile/behaviour RED before steps 1-3):
  - `route_definition_trace_attributes_roundtrip` — `RouteDefinition::new("direct:x", vec![])` has `trace_attributes() == None`; after `.with_trace_attributes(map)` returns `Some(&map)` with entry `("app.tier", TraceAttributeValue::String("gold".into()))`. `command`: `cargo test -p camel-core --test trace_attributes_staging_test`.
  - `staging_rejects_invalid_trace_attribute_and_installs_nothing` — create `CamelContext`; build definition `RouteDefinition::new("direct:x", vec![]).with_route_id("bad-route").with_trace_attributes(map with key "route_id", Bool(true))`; `let err = ctx.add_route_definition(def).await.expect_err("reserved key must reject"); let CamelError::TraceAttribute(e) = err else { panic!("expected TraceAttribute, got {err:?}"); }; assert_eq!(e, TraceAttributeError::ReservedKey { route_id: "bad-route".into(), key: "route_id".into() });` assert `ctx.runtime_execution_handle().controller_route_count_for_test().await == 0`; then add a valid definition with id `good-route` and `app.tier: gold` -> `Ok(())`, count 1, accessor preserved.
  - `compile_route_definition_rejects_invalid_trace_attributes` — in `route_compiler_ext_tests.rs`: build the controller the way existing tests do (`DefaultRouteController::new`, lines ~446/537), build a `RouteDefinition` with reserved key `route_id`; call `compile_route_definition` (the `compile_route_impl` entry used by the swap path); match with `let Err(CamelError::TraceAttribute(e)) = result else { panic!("expected TraceAttribute, got {result:?}"); }; assert_eq!(e, TraceAttributeError::ReservedKey { route_id, key: "route_id" });` (do not use `expect_err`, `BoxProcessor` may not implement `Debug`). The test module is mounted as `compile_route_security`; `command`: `cargo test -p camel-core --lib compile_route_security::compile_route_definition_rejects_invalid_trace_attributes`.
  - `expected`: RED before implementation, GREEN after.
- Acceptance: `cargo test -p camel-core --test trace_attributes_staging_test` exits 0; `cargo test -p camel-core --lib` exits 0; `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0; `cargo fmt --check --all` exits 0; `cargo xtask lint-missing-docs-ratchet` exits 0.
- [x] 1.2

### Task 1.3 — camel-dsl trace block, validation, declarative/RouteDefinition threading, literals

- Files:
  - `crates/camel-dsl/src/route_ast.rs` (modified)
  - `crates/camel-dsl/src/model.rs` (modified)
  - `crates/camel-dsl/src/yaml.rs` (modified — validation helper and its `DeclarativeRoute` literal)
  - `crates/camel-dsl/src/compile.rs` (modified — threading, canonical guard, variant registration guards, literal sites)
  - `crates/camel-dsl/src/mcp.rs` (modified)
  - `crates/camel-dsl/src/rest.rs` (modified)
  - `crates/camel-dsl/src/transacted_validation.rs` (modified — 1 literal)
  - `crates/camel-dsl/tests/convert_body_integration.rs` (modified — 2 literals)
  - `crates/camel-dsl/tests/declarative_compile_test.rs` (modified — 3 literals)
  - `crates/camel-dsl/tests/rest_error_mapping_tests.rs` (modified — 1 literal)
  - `crates/camel-dsl/tests/step_diagnostics_matrix.rs` (modified — 10 Debug baseline strings only)
  - `crates/camel-test/tests/bean_integration_test.rs` (modified — ONLY the six `trace_attributes: None` lines in the six existing `DeclarativeRoute` literals)
  - `crates/camel-dsl/tests/trace_attributes_test.rs` (new)
- Steps:
  1. `RouteDslRoute` (`route_ast.rs`): add documented field `#[serde(default, deserialize_with = "deserialize_present_trace")]` `pub trace: Option<RouteDslRawValue>` (raw capture preserving malformed map keys and duplicate entries) with `#[cfg_attr(feature = "schema", schemars(with = "RouteDslTrace", skip_serializing_if = "Option::is_none"))]` (removes the `"default": null` annotation while keeping a non-required, non-null `$ref`) and `#[cfg_attr(feature = "schema", ts(type = "{ attributes?: { [key in string]: string | number | boolean } }", optional))]`. Define `RouteDslRawValue` with a custom `Deserialize` (`deserialize_any`) preserving entry order, duplicates, and raw map keys. Define `#[cfg(feature = "schema")] #[allow(dead_code)] // read by schemars schema generation only` `#[derive(schemars::JsonSchema)]` `#[serde(deny_unknown_fields)] struct RouteDslTrace { #[serde(default)] attributes: BTreeMap<String, camel_api::TraceAttributeValue> }` (schema-only; do not export to TS).
  2. `DeclarativeRoute` (`model.rs`): add documented `pub trace_attributes: Option<BTreeMap<String, camel_api::TraceAttributeValue>>` as its LAST field.
  3. `yaml.rs` `route_dsl_to_declarative_route`: add documented `fn parse_trace_block(route_id: &str, raw: Option<RouteDslRawValue>) -> Result<Option<BTreeMap<String, TraceAttributeValue>>, CamelError>`:
     - `None` -> `Ok(None)`.
     - non-map (including `RawValue::Null`) -> `Err(CamelError::RouteError(format!("route `{route_id}`: `trace` must be a map at `trace`")))`.
     - non-string map key -> `Err(RouteError)` naming the route id and path `trace` (`trace.attributes` for the attributes map).
     - any top-level key other than `attributes` -> `Err(RouteError)` naming the route id and path `trace.{key}` (e.g. for route `r` and key `name` the message contains `r` and `trace.name`; only `attributes` is accepted).
     - duplicate entries follow loader last-wins semantics; `attributes` absent -> `Ok(None)`; `attributes` non-map -> `Err(RouteError)` naming route and `trace.attributes`; empty map -> `Ok(None)`.
     - per effective entry convert directly to `TraceAttributeValue`; non-scalar (null/array/object/non-finite) -> `Err(RouteError)` naming route and `trace.attributes.<key>`.
     - build sorted `BTreeMap` (effective map); call `camel_api::validate_trace_attributes(route_id, &map).map_err(CamelError::TraceAttribute)?`; return `Ok(Some(map))`.
     Call it and set `trace_attributes` in the `DeclarativeRoute` literal (yaml.rs:932); both YAML and JSON paths go through this function.
  4. `compile.rs`:
     - `validate_route`: when `route.trace_attributes` is `Some(map)`, call `camel_api::validate_trace_attributes(&route.route_id, map).map_err(CamelError::TraceAttribute)?`.
     - `compile_declarative_route_body`: after route id/startup setters, if `let Some(attrs) = route.trace_attributes` call `definition = definition.with_trace_attributes(attrs)`.
     - `compile_declarative_route_to_canonical`: if `route.trace_attributes.as_ref().is_some_and(|m| !m.is_empty())` and `!allow_loss` return `Err(CamelError::RouteError("routes with trace cannot use the canonical/hot-reload path (not yet supported)".into()))`; under the same non-empty condition with `allow_loss` push `CanonicalFieldLoss { field: "trace", reason: "not supported by CanonicalRouteSpec v2".to_string(), target_version: camel_api::CANONICAL_CONTRACT_VERSION }` to `report.dropped_fields`. A programmatic `Some(BTreeMap::new())` is accepted with no loss entry (escalation ruling round 7(c)).
     - Variant registration guards: add `"TraceAttribute"` to `ALL_CAMEL_ERROR_VARIANTS` (alphabetical position after `"TemplateReload"`, before `"TypeConversionFailed"`); change both `33` assertions to `34` (lines ~3618/3626); add `"TraceAttribute"` to `STARTUP_UNMATCHABLE_VARIANTS` after `"TemplateReload"`, before `"UserMetric"`.
  5. Update every `RouteDslRoute {` literal (`mcp.rs` two, `rest.rs` one, `yaml.rs` test one) with `trace: None`; update every real `DeclarativeRoute {` literal (`compile.rs` 17, `transacted_validation.rs` 1, `convert_body_integration.rs` 2, `declarative_compile_test.rs` 3, `rest_error_mapping_tests.rs` 1, and the production literal in `yaml.rs`) with `trace_attributes: None` placed LAST (after `http_error_mapping`); update the 10 Debug snapshot strings in `step_diagnostics_matrix.rs` to append `, trace_attributes: None` after `http_error_mapping: None` and before ` }`; add ONLY six `trace_attributes: None,` lines in `crates/camel-test/tests/bean_integration_test.rs` at the six existing literals and nothing else. (`bare_string_interpolation.rs` and `mime_split_yaml.rs` contain only function signatures, no edits.)
- Tests (write `trace_attributes_test.rs` first, verify RED before steps 1-5; use `parse_yaml`, `parse_json`, `parse_yaml_to_declarative`, `compile_declarative_route_to_canonical`, `parse_routes_with_env`, `load_from_file_with_env`, `tempfile`; for typed assertions use `let CamelError::TraceAttribute(e) = err else { panic!("expected TraceAttribute, got {err:?}"); }; assert_eq!(e, ...)`):
  - `valid_trace_attributes_load_with_exact_values` — YAML and JSON route `r` with `trace.attributes` `app.tier: gold`, `app.enabled: true`, `app.tier_count: 3` -> one RouteDefinition, `trace_attributes()` `Some` map with `String("gold")`, `Bool(true)`, `Number(3)`; routes without `trace`, with `trace: {}`, and with `trace: {attributes: {}}` -> `None`.
  - `reserved_key_precedes_grammar_reports_typed_error` — route `r` key `duration_ms` -> `TraceAttribute(ReservedKey { route_id: "r", key: "duration_ms" })`.
  - `expression_value_reports_typed_error_and_path` — route `r2` `app.tier: "#{header.tier}"` -> `TraceAttribute(ExpressionValue { route_id: "r2", key: "app.tier" })`, message contains `r2` and `trace.attributes.app.tier`, `parse_yaml` returns Err.
  - `invalid_keys_report_typed_error` — table keys `tenant`, `App.Tenant`, 65-char key -> `InvalidKey { route_id: "r", key }`; engine keys `route_id`, `camel.expression.class`, `camel.expression.position`, `exception.note` -> `ReservedKey { route_id: "r", key }`; YAML and JSON twins.
  - `seventeen_attributes_returns_too_many` — 17 valid keys route `r` -> `TooManyAttributes { route_id: "r", count: 17, max: 16 }`, message contains `r` and `trace.attributes` only.
  - `string_value_over_256_returns_value_too_long` — 257 `'a'` on `app.tier` route `r` -> `ValueTooLong { route_id: "r", key: "app.tier", len: 257, max: 256 }`, message contains `r` and `trace.attributes.app.tier`.
  - `shape_errors_name_route_and_path` — distinctive route ids: route `trace-shape-name` with `trace: {name: x}` -> RouteError message contains `trace-shape-name` and `trace.name`; route `trace-shape-scope` `scope`; route `trace-shape-events` `events`; route `trace-shape-attrs` `trace: {attributes: not-a-map}` -> contains `trace-shape-attrs` and `trace.attributes`; route `trace-shape-list` `trace: {attributes: {app.tier: [a, b]}}` -> contains `trace-shape-list` and `trace.attributes.app.tier`; route `trace-shape-null` `trace: null` -> contains `trace-shape-null` and `trace`; YAML and JSON twins; every case returns Err.
  - `env_placeholder_resolves_before_typed_validation` — tempdir YAML file with route `r` and `app.tier: "${env:APP_TIER}"`; `load_from_file_with_env` lookup `APP_TIER -> gold` returns Ok route with `trace_attributes()["app.tier"] == String("gold")`; `parse_routes_with_env` same lookup same result; `parse_routes_with_env` with lookup returning `None` -> `RoutesEnvError::Unresolved("APP_TIER")`; `load_from_file_with_env` with lookup returning `None` -> `CamelError::RouteError` naming `APP_TIER` (it returns `CamelError`, not `RoutesEnvError`). No exported-span assertion.
  - `invalid_trace_in_multi_route_document_installs_nothing` — doc with valid route `a` and invalid route `bad-multi` (`tenant`) -> `parse_yaml` Err `TraceAttribute(InvalidKey { route_id: "bad-multi", key: "tenant" })`.
  - `canonical_path_rejects_nonempty_trace_and_reports_loss_when_allowed` — `parse_yaml_to_declarative` route with `app.tier: gold`; `compile_declarative_route_to_canonical(route.clone(), false)` -> Err RouteError containing `trace`; `(route, true)` -> Ok((_, Some(report))) with `report.dropped_fields` containing `field == "trace"`; empty trace route `trace: {}` converts with allow_loss=false Ok. Also `canonical_path_accepts_empty_programmatic_trace_attributes`: clone a trace-less route, set `trace_attributes = Some(BTreeMap::new())`, `compile_declarative_route_to_canonical(route, false)` -> Ok with no `trace` loss entry.
- Acceptance: `cargo test -p camel-dsl --test trace_attributes_test` exits 0; `cargo test -p camel-dsl` exits 0; `cargo test -p camel-test --features integration-tests --no-run` exits 0; `cargo clippy -p camel-dsl --all-features --all-targets -- -D warnings` exits 0; `cargo clippy -p camel-test --all-targets -- -D warnings` exits 0; `cargo fmt --check --all` exits 0; `cargo xtask lint-missing-docs-ratchet` exits 0.
- [x] 1.3

### Task 1.4 — regenerate schema + TS, add schema parity test, document route-level trace config

- Files:
  - `crates/camel-dsl/tests/trace_attributes_test.rs` (modified — append parity test)
  - `schemas/dsl/route-schema.json` (modified — regenerated)
  - `crates/camel-lint/schema/route-schema.json` (modified — regenerated sync)
  - `schemas/ts/RouteDslRoute.ts` (modified — regenerated)
  - `docs/src/yaml-dsl/route-level-config.md` (modified)
- Steps:
  1. Append to `trace_attributes_test.rs` test `schema_accepts_omitted_and_rejects_null_trace`: compile `jsonschema::Validator` for `schemas/dsl/route-schema.json`; validate documents of the envelope shape `{"routes":[{"id":"r","from":"direct:a","steps":[{"to":"log:x"}],"trace": ...}]}`: valid when `trace` key is omitted and when `trace` is `{"attributes":{"app.tier":"gold"}}`; invalid when `trace` is `null` and when `trace` is `{"name":"x"}`. Run it first and confirm RED (valid trace case fails because RouteDslRoute has `additionalProperties: false` until regeneration).
  2. Run `cargo xtask schema` from the worktree; verify it updates `schemas/dsl/route-schema.json` (optional `trace` `$ref` to `RouteDslTrace`, absent from `required`, no `"default": null` annotation; `RouteDslTrace` has `additionalProperties: false` and `attributes` object whose `additionalProperties` admits string, boolean, and number), `schemas/ts/RouteDslRoute.ts` (`trace?: { attributes?: { [key in string]: string | number | boolean } }`, no `| null`; generated doc comment on trace allowed), and syncs `crates/camel-lint/schema/route-schema.json` byte-identical to the DSL schema. Reject any unexpected generated file diff outside these three (report instead of committing).
  3. Document in `docs/src/yaml-dsl/route-level-config.md` a `## Trace config` section: `trace.attributes` map of static operator config, dotted lowercase key grammar `[a-z][a-z0-9_-]*` with >=2 segments and <=64 chars, scalar string/bool/number values (string <=256 chars), <=16 entries, reserved keys (`messaging.system`, `route_id`, `correlation_id`, `step_index`, `duration_ms`, `camel.expression.class`, `camel.expression.position`, `exception.*`), `${env:}` expanded before validation and residual `${`/`#{` rejected, shape (CamelError::RouteError naming route and path) vs semantic (CamelError::TraceAttribute) error surfaces, and that only `attributes` is accepted (no `name`, `scope`, `events`). Keep prose English and concise.
  4. Confirm `cargo xtask schema --check` exits 0; `cargo test -p camel-dsl --test trace_attributes_test` exits 0; `cargo test -p camel-lint` exits 0; `cargo xtask lint-doc-links` exits 0; `cargo xtask lint-metric-labels` exits 0.
- Tests:
  - `schema_accepts_omitted_and_rejects_null_trace` — `command`: `cargo test -p camel-dsl --test trace_attributes_test schema_accepts_omitted_and_rejects_null_trace`; `expected`: RED before regeneration, GREEN after.
- Acceptance: `cargo xtask schema --check` exits 0; `cargo test -p camel-dsl --test trace_attributes_test` exits 0; `cargo test -p camel-lint` exits 0; `cargo xtask lint-doc-links` exits 0; `cargo xtask lint-metric-labels` exits 0; `cargo clippy -p camel-dsl --all-features --all-targets -- -D warnings` exits 0; `cargo fmt --check --all` exits 0; `git diff --name-only` for this task contains only the five listed files.
- [x] 1.4

### Task 1.5 — Final gate sweep and cross-crate verification

- Files: none (verification only; any failure loops back to the owning task's files).
- Steps:
  1. From the worktree, with `CARGO_TARGET_DIR=/home/shared/tmp/route-trace-attributes/target TMPDIR=/home/shared/tmp` (wrap in `nix develop -c` when `$IN_NIX_SHELL` is unset), run each gate separately and record its exit code:
     - `cargo test -p camel-api -p camel-dsl -p camel-core -p camel-lint`
     - `cargo clippy -p camel-api -p camel-dsl -p camel-core -p camel-lint --all-targets -- -D warnings`
     - `cargo clippy -p camel-dsl --all-features --all-targets -- -D warnings`
     - `cargo fmt --check --all`
     - `cargo build --workspace`
     - `cargo test --workspace --lib`
     - `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`
     - `cargo xtask lint-metric-labels`
     - `cargo xtask lint-missing-docs-ratchet`
     - `cargo xtask schema --check`
     - `cargo xtask lint-doc-links`
     - `openspec validate route-trace-attributes --type change --strict --json`
     - `bash scripts/gates-local.sh` (foreground or transient `systemd-run --user --unit=gates-route-trace-attributes --collect ...` polled in-turn; exit 0; enumerate skipped/N/A rows; touched lanes `camel-api`, `camel-dsl`, `camel-core`, `camel-lint` and `camel-test` compile lane must pass)
  2. Enumerate N/A gates explicitly (expected: none are N/A because Rust and docs changed; `cargo-audit`/doc-guide-test skipped by gates-local default as CI-owned must be listed as skipped, not N/A).
  3. Attach the exit-code table to the task result; a non-zero exit loops back to the owning task, never waived.
- Tests: no new test; the gate commands above are the executable verification.
- Acceptance: every command above exits 0; `scripts/gates-local.sh` exits 0 with touched lanes passing; no uncommitted target artifacts.
- [x] 1.5
