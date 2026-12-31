# Design: route-trace-attributes

## Probes (main `adefcec76`)

- `RouteDslRoute` (`crates/camel-dsl/src/route_ast.rs:214`) has no `trace`
  field; `#[serde(deny_unknown_fields)]` rejects the block at deserialization.
- `RouteDefinition` (`crates/camel-core/src/lifecycle/application/route_definition.rs:806`)
  carries route-level config fields with `with_*` setters and accessors; no
  trace field. Routes are staged in `route_controller.rs::build_managed_route`
  before insertion (`add_route`), so a staging rejection installs nothing.
- `DeclarativeRoute` (`crates/camel-dsl/src/model.rs:272`) is the intermediate
  route model between DSL parse and compile; it needs the validated trace
  attributes to reach `RouteDefinition`. Literal sites are camel-dsl (in
  scope) plus six test literals in
  `crates/camel-test/tests/bean_integration_test.rs` (mechanical collateral
  from the precedent `http_error_mapping` addition, c0eb7053c).
- Loader order: `parse_routes_with_env` interpolates `${env:}` first
  (`env_interpolation.rs`, tree walk keeps substituted leaves as STRING),
  then deserializes and calls `route_dsl_to_declarative_route` (`yaml.rs:645`);
  JSON shares the same `route_dsl_to_declarative_route` seam. `compile_*`
  validates `DeclarativeRoute` (`compile.rs:2731`) and builds
  `RouteDefinition`. `parse_yaml_to_declarative` is public (camel-config
  re-exports it), so the validated attributes must live on `DeclarativeRoute`
  (a side pipeline would drop them on that surface).
- Shape errors use `CamelError::RouteError`; typed load failures follow
  `CamelError::UserMetric(#[from] MetricStepError)` /
  `ConfigInstrument(#[from] ConfigInstrumentError)` pattern (`error.rs`).
  `CamelError::clone`, `classify`, `variant_name` are exhaustive and must be
  updated.
- `schemas/dsl/route-schema.json` is GENERATED from the AST derives
  (`scripts/xtask/src/main.rs::generate_dsl_schema` -> `schemars::schema_for!`),
  as are `schemas/ts/**` and the camel-lint copy
  (`crates/camel-lint/schema/route-schema.json`). The true source of truth is
  the `RouteDslRoute` AST (`schemars` derive under feature `schema`). The
  workflow is: edit the AST, run `cargo xtask schema`, commit the
  regenerated schema + TS + lint copy, and `cargo xtask schema --check` exits 0.
  `export_ts_types` in xtask is out of scope, so the `trace` field must use
  an inline `ts(type = ...)` — no new TS-exported type is added.
- `trace.attributes` has zero hits in `crates/`; the only existing mentions
  are the canonical spec and docs prose (no syntax section).

## Size check / split decision

The change implements one canonical requirement (already in
`openspec/specs/trace-model/spec.md`, "Route-level trace attributes enrich the
root span") and one declaration surface: DSL parse + load-time validation.
It does not exceed the split threshold (one requirement, <=5 new error
variants inside one rejection surface, one feature slice; camel-lint only
receives a generated schema copy). Single phase.

## Spec decision (skip_specs)

The canonical requirement and its scenarios already exist verbatim in
`openspec/specs/trace-model/spec.md` (ADDED from the archived
`2026-12-27-user-telemetry-contract`), including the duration scenario and
all load-time clauses. No canonical text changes here; `.openspec.yaml` sets
`skip_specs: true` with the citation.

## Design

### camel-api (new module `trace_attributes`)

- Constants: `MAX_TRACE_ATTRIBUTES = 16`, `MAX_TRACE_ATTRIBUTE_KEY_LEN = 64`,
  `MAX_TRACE_ATTRIBUTE_VALUE_LEN = 256`.
- `TraceAttributeValue` (enum, `#[non_exhaustive]`, Debug/Clone/PartialEq/Eq,
  `cfg(feature = "schema")` `schemars::JsonSchema` with `schemars(untagged)`,
  no serde derive):
  `String(String)`, `Bool(bool)`, `Number(serde_json::Number)`.
  Shape conversion from `serde_json::Value` (via `from_json`) rejects
  arrays/maps/null.
- `TraceAttributeError` (`#[non_exhaustive]`, `thiserror::Error`, Clone,
  PartialEq, Eq): `InvalidKey { route_id, key }`,
  `ReservedKey { route_id, key }`, `ExpressionValue { route_id, key }`,
  `ValueTooLong { route_id, key, len, max }`,
  `TooManyAttributes { route_id, count, max }`.
  Display names the route and the path: entry errors include
  `trace.attributes.<key>`; `TooManyAttributes` includes `trace.attributes`
  only.
- `pub fn validate_trace_attributes(route_id: &str,
  attributes: &BTreeMap<String, TraceAttributeValue>) ->
  Result<(), TraceAttributeError>` is the single grammar enforcement point.
  Order: (1) count > 16 -> `TooManyAttributes`; (2) entries in `BTreeMap`
  order: reserved key check FIRST
  (`messaging.system`, `route_id`, `correlation_id`, `step_index`,
  `duration_ms`, `camel.expression.class`, `camel.expression.position`,
  prefix `exception.`), then key grammar (>=2 dot-separated lowercase ASCII
  segments matching `[a-z][a-z0-9_-]*`, total <=64 characters), then for
  strings residual `${` / `#{` -> `ExpressionValue`, then chars > 256 ->
  `ValueTooLong`. Booleans/numbers always pass.
- Helper predicates `is_reserved_trace_attribute_key`,
  `is_valid_trace_attribute_key` public for tests.
- `CamelError::TraceAttribute(#[from] TraceAttributeError)`; update `clone`,
  `classify` (config), `variant_name` ("TraceAttribute").

### camel-dsl

- `RouteDslRoute` gains `#[serde(default, deserialize_with =
  "deserialize_present_trace")]` field `trace: Option<RouteDslRawValue>`
  (raw capture preserving malformed map keys and duplicate entries so shape
  errors can name the route id and path and validation runs on the effective
  map), with `schemars(with = "RouteDslTrace")` and optional non-null TS
  (`#[cfg_attr(feature = "schema", ts(type = "{ attributes?: { [key in string]:
  string | number | boolean } }", optional))]` — bare `optional` is the only
  valid ts-rs 12 spelling; emits `trace?: ...` with no `| null`) under the
  `schema` feature. The schema property is omitted from
  `required` (because of `#[serde(default)]`) and admits only the non-null
  object shape: omission is legal, explicit `trace: null` is rejected by the
  loader and by the JSON Schema. `RouteDslTrace` is a schema-only struct:
  `#[serde(deny_unknown_fields)]` + `attributes: BTreeMap<String,
  TraceAttributeValue>` (default).
- `route_dsl_to_declarative_route` calls `parse_trace_block`, which
  validates the raw block (shape stage): trace must be a map (`trace`;
  explicit null is a non-map shape error), non-string map keys ->
  `trace` / `trace.attributes`, unknown keys -> `trace.<key>` (only
  `attributes` accepted), non-map attributes -> `trace.attributes`,
  non-scalar entry -> `trace.attributes.<key>`; each error is a
  `CamelError::RouteError` naming the route and path. Raw entries convert
  directly to `TraceAttributeValue` with loader last-wins duplicate
  handling, so validation runs on the effective map. Then semantic
  validation via `validate_trace_attributes` (mapped to
  `CamelError::TraceAttribute`) before constructing `DeclarativeRoute`. An
  empty `trace` block (`trace: {}`) or an empty `attributes` map
  (`trace: {attributes: {}}`) normalizes to `trace_attributes: None` ("no
  declaration"), so the canonical path accepts it without loss.
- `DeclarativeRoute` gains `trace_attributes: Option<BTreeMap<String,
  TraceAttributeValue>>`; `validate_route` re-runs the grammar for
  programmatic callers; `compile_declarative_route_body` passes
  `with_trace_attributes` to `RouteDefinition`.
- Canonical path (`compile_declarative_route_to_canonical`): a non-empty
  trace declaration is rejected unless `allow_loss`, mirroring
  `error_handler`/`unit_of_work` (no silent loss); when allowed it is listed
  in `dropped_fields` as `"trace"`. (Route trace is not in CanonicalRouteSpec
  v2.)
- Update `RouteDslRoute`/`DeclarativeRoute` literals (mcp.rs, rest.rs, yaml
  tests, compile.rs tests, transacted_validation.rs, dsl integration tests,
  `step_diagnostics_matrix.rs` Debug baselines). Mission 862 Amendment 1
  (2026-12-31) explicitly authorizes both generated/mechanical collateral
  paths: `schemas/ts/RouteDslRoute.ts` (generated by the same `cargo xtask
  schema` command as the allowed `schemas/dsl/route-schema.json`; TS drift is
  checked by `schema --check`) and ONLY the six `trace_attributes: None`
  struct-literal lines in `crates/camel-test/tests/bean_integration_test.rs`
  (precedent: commit c0eb7053c added `http_error_mapping` to
  `DeclarativeRoute` and edited these same six literals). No other crate or
  file is touched.

### camel-core

- `RouteDefinition` gains `trace_attributes: Option<BTreeMap<String,
  TraceAttributeValue>>`, `with_trace_attributes`, and
  `trace_attributes() -> Option<&BTreeMap<String, TraceAttributeValue>>`.
  `RouteDefinition::new` initializes `None`.
- `build_managed_route` (registration staging, before any insertion) re-runs
  `validate_trace_attributes(&route_id, map)` and propagates
  `CamelError::TraceAttribute`.
- `route_compiler_ext.rs::compile_route_impl` (hot-reload swap path used by
  `execute_reload_actions` / `watch_and_reload`, next to the existing
  `validate_route_admission` check) also validates the route's
  `trace_attributes`, so an invalid programmatic `RouteDefinition` is never
  installed through either the register or the swap path.
- Typed error preservation to the context surface: today `RuntimeExecutionAdapter::to_domain`
  (`lifecycle/adapters/runtime_execution.rs`) and `RuntimeBus::register_route`
  (`lifecycle/application/runtime_bus.rs`) flatten every non-HostCapability
  error into `RouteError("invalid state: ...")`. Add
  `DomainError::TraceAttribute(TraceAttributeError)` to
  `lifecycle/domain/error.rs` (Display delegates to the inner error), map
  `CamelError::TraceAttribute` in `to_domain`, preserve it through the
  `RuntimeBus::register_route` match arms, and convert `DomainError::TraceAttribute`
  back to `CamelError::TraceAttribute` at the `commands.rs` registration
  boundary (mirroring the `Transaction`/`HostCapability` arms). Then
  `CamelContext::add_route_definition` returns the typed variant, and the
  staging test asserts it directly.

### Docs / schema

- Regenerate with `cargo xtask schema` (AST is the source; updates
  `schemas/dsl/route-schema.json`, `schemas/ts/**`, and
  `crates/camel-lint/schema/route-schema.json`).
- Add a minimal `## Trace config` section to
  `docs/src/yaml-dsl/route-level-config.md` (fields, grammar, caps, reserved
  keys, error surfaces, `${env:}` resolution). No CONTEXT.md change needed;
  Follow-up D owns the broader telemetry docs.

## Tests (red first)

### camel-api (`crates/camel-api/src/trace_attributes.rs` unit tests)

Command `cargo test -p camel-api --lib trace_attributes` (all expected to
fail/compile-fail before the module exists):

- `key_grammar_accepts_lowercase_dotted_segments` — setup none; action calls
  `is_valid_trace_attribute_key` on `app.tier`, `a.b-c.d_e`, a 64-char
  valid key; assert true; action on `tenant`, `App.Tenant`, `a..b`, `.a.b`,
  `a.b.`, a 65-char key; assert false.
- `reserved_key_detection_precedes_grammar` — setup map `{duration_ms:
  Bool(true)}`; action `validate_trace_attributes("r", &map)`; assert
  `Err(ReservedKey { route_id: "r", key: "duration_ms" })`; repeat for
  `route_id`, `correlation_id`, `step_index`, `messaging.system`,
  `camel.expression.class`, `camel.expression.position`, `exception.note`;
  assert `exception` (no dot) yields `InvalidKey`.
- `too_many_attributes_reports_count_cap_and_path` — setup 17 valid entries;
  action validate("r"); assert `Err(TooManyAttributes { route_id: "r", count:
  17, max: 16 })`, `to_string()` contains `trace.attributes` and does not
  contain `trace.attributes.`.
- `value_too_long_reports_len_and_path` — setup entry `app.tier` = 257 `'a'`
  chars; action validate("r"); assert `Err(ValueTooLong { route_id: "r",
  key: "app.tier", len: 257, max: 256 })`, message contains
  `trace.attributes.app.tier`.
- `residual_expression_value_rejected` — two separate fixtures: fixture A
  map `{app.tier: "#{header.tier}"}`; action validate("r2"); assert
  `Err(ExpressionValue { route_id: "r2", key: "app.tier" })`, message contains
  `trace.attributes.app.tier`. Fixture B map `{app.other: "x${env:Y}"}`;
  action validate("r2"); assert `Err(ExpressionValue { route_id: "r2", key:
  "app.other" })`, message contains `trace.attributes.app.other`.
- `bool_and_number_values_pass` — setup valid map with `String`, `Bool`,
  `Number`; action validate("r"); assert `Ok(())`.

### camel-dsl (`crates/camel-dsl/tests/trace_attributes_test.rs`, new)

Command `cargo test -p camel-dsl --test trace_attributes_test`:

- `valid_trace_attributes_load_with_exact_values` — YAML/JSON route `r` with
  `trace.attributes` `app.tier: gold`, `app.enabled: true`, `app.tier_count:
  3`; action `parse_yaml` / `parse_json`; assert one `RouteDefinition` whose
  `trace_attributes()` is `Some` map with `String("gold")`, `Bool(true)`,
  `Number(3)`; route without `trace`, with `trace: {}`, and with `trace:
  {attributes: {}}` all return `None`.
- `reserved_key_precedes_grammar_reports_typed_error` — YAML route `r`
  `trace.attributes.duration_ms: true`; action `parse_yaml`; assert
  `Err(CamelError::TraceAttribute(TraceAttributeError::ReservedKey { route_id:
  "r", key: "duration_ms" }))`.
- `expression_value_reports_typed_error_and_path` — YAML route `r2`
  `trace.attributes.app.tier: "#{header.tier}"`; action `parse_yaml`; assert
  `Err(CamelError::TraceAttribute(TraceAttributeError::ExpressionValue {
  route_id: "r2", key: "app.tier" }))`; `to_string()` contains
  `trace.attributes.app.tier`; `parse_yaml` returns `Err` (no route list).
- `invalid_keys_report_typed_error` — table over keys `tenant`,
  `App.Tenant`, 65-char key (all `InvalidKey { route_id: "r", key }`) and
  engine keys `route_id`, `camel.expression.class`,
  `camel.expression.position`, `exception.note` (all `ReservedKey { route_id:
  "r", key }`); action `parse_yaml` and `parse_json` twins; assert exact
  variant/fields.
- `seventeen_attributes_returns_too_many` — YAML/JSON route `r` with 17 valid
  dotted keys; assert `Err(TraceAttribute(TooManyAttributes { route_id: "r",
  count: 17, max: 16 }))`, message contains `trace.attributes` only.
- `string_value_over_256_returns_value_too_long` — YAML route `r`
  `trace.attributes.app.tier` = 257 `'a'`; assert `Err(TraceAttribute(
  ValueTooLong { route_id: "r", key: "app.tier", len: 257, max: 256 }))`;
  message contains `trace.attributes.app.tier`.
- `shape_errors_name_route_and_path` — YAML and JSON cases for route `r`:
  `trace: {name: x}`, `trace: {scope: x}`, `trace: {events: x}` ->
  `Err(CamelError::RouteError(msg))` with msg containing `r` and
  `trace.name` / `trace.scope` / `trace.events`; `trace: {attributes: scalar}`
  -> msg contains `r` and `trace.attributes`; `trace: {attributes: {app.tier:
  [a, b]}}` -> msg contains `r` and `trace.attributes.app.tier`; `trace:
  null` -> msg contains `r` and `trace`; each returns `Err` (nothing loaded).
- `env_placeholder_resolves_before_typed_validation` — temp file (tempfile)
  route with `trace.attributes.app.tier: "${env:APP_TIER}"`; action
  `load_from_file_with_env(&path, &|n| (n == "APP_TIER").then(|| "gold".into()))`;
  assert `trace_attributes()["app.tier"] == String("gold")`; also
  `parse_routes_with_env` same lookup returns same; lookup `|_| None` returns
  `RoutesEnvError::Unresolved("APP_TIER")`. No span/export assertion.
- `invalid_trace_in_multi_route_document_installs_nothing` — document with
  valid route `a` and invalid route `b` (`trace.attributes.bad`); assert
  `parse_yaml` returns `Err(TraceAttribute(InvalidKey { route_id: "b", .. }))`
  (API returns no `Vec<RouteDefinition>`).
- `canonical_path_rejects_nonempty_trace_and_reports_loss_when_allowed` —
  `parse_yaml_to_declarative` route with valid trace; `clone`;
  `compile_declarative_route_to_canonical(route, false)` -> `Err(RouteError)`
  naming `trace`; second with `allow_loss=true` -> `Ok((spec, Some(report)))`
  where `report.dropped_fields` contains `field == "trace"`.
- `schema_accepts_omitted_and_rejects_null_trace` — load
  `schemas/dsl/route-schema.json` as `jsonschema::Validator`; validate JSON
  documents: route without `trace` valid; `"trace": null` invalid;
  `"trace": {"attributes": {"app.tier": "gold"}}` valid; `"trace":
  {"name": "x"}` invalid. (Commands: the test command above.)

### camel-core (`crates/camel-core/tests/trace_attributes_staging_test.rs`, new)

Command `cargo test -p camel-core --test trace_attributes_staging_test`:

- `route_definition_trace_attributes_roundtrip` — `RouteDefinition::new(
  "direct:x", vec![])` has `trace_attributes() == None`; `.with_trace_attributes(
  map)` returns `Some(&map)` with the exact entry.
- `staging_rejects_invalid_trace_attribute_and_installs_nothing` — build
  `CamelContext`, add a definition with reserved key `route_id` via
  `add_route_definition`; assert `Err(CamelError::TraceAttribute(
  TraceAttributeError::ReservedKey { route_id: "bad-route", key: "route_id" }))`
  and `ctx.runtime_execution_handle().controller_route_count_for_test().await
  == 0`; then add a valid definition with `app.tier: gold`; assert `Ok(())`
  and count 1, accessor preserved.

Deterministic: no sleeps, no free ports, no exported-span assertions.

## Phases

Single phase: one `## Phase 1: Load-time trace block and validation` group in
`tasks.md` containing the camel-api, camel-core, camel-dsl, and
schema/docs tasks in that dependency order.

## Acceptance / gates

Ticket gate list from the worktree; N/A enumeration if any; schema check;
`openspec validate --strict` (skip_specs); `scripts/gates-local.sh` with
touched lanes (`camel-api`, `camel-dsl`, `camel-core`, `camel-lint`,
`camel-test` compile lane).
