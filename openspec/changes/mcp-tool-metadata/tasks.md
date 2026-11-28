# Tasks: mcp-tool-metadata

Single-phase change (design.md has no `## Phases` section). Groups are
crates, not delivery phases. Order: DSL → schema → endpoint → registry →
adapter → e2e, so every task builds on the previous task's compiling,
tested state.

## camel-dsl

### Task 1.1: DSL tool metadata fields, strict annotations struct, lowering

**Files:**
- `crates/camel-dsl/src/mcp.rs` (modified)

**Steps:**
1. Add `RouteDslMcpToolAnnotations` in `crates/camel-dsl/src/mcp.rs`
   next to `RouteDslMcpTool`: `#[cfg_attr(feature = "schema",
   derive(schemars::JsonSchema, ts_rs::TS))]`, `#[derive(Deserialize,
   Serialize, Default, Debug, Clone, PartialEq)]`
   (`Default` is required — the container-level
   `#[serde(default)]` needs `Self: Default`), `#[serde(deny_unknown_fields,
   rename_all = "camelCase", default)]`, five `Option` fields —
   `title: Option<String>`, `read_only_hint: Option<bool>`,
   `destructive_hint: Option<bool>`, `idempotent_hint: Option<bool>`,
   `open_world_hint: Option<bool>` — each
   `#[serde(default, skip_serializing_if = "Option::is_none")]` (an
   undeclared hint must NOT serialize as `null` — Task 1.1's step-3
   JSON emission and the "exactly keys" assertions depend on it), with
   doc comments carrying the MCP hint semantics (title = human-readable
   title; readOnlyHint default false; destructiveHint meaningful only
   when readOnlyHint is false; idempotentHint meaningful only when
   readOnlyHint is false; openWorldHint default true). NO snake_case
   alias: `read_only_hint` as a config key must fail as unknown.
2. Extend `RouteDslMcpTool` with `#[serde(default)] pub description:
   Option<String>` and `#[serde(default)] pub annotations:
   Option<RouteDslMcpToolAnnotations>`; keep `#[serde(deny_unknown_fields)]`
   on the struct. Doc-comment both fields (operator-facing tool metadata
   for `tools/list`).
3. In `lower_all_mcp_to_routes`, after the `schema` param and before the
   `declared` params, append presence-based params: when
   `tool.description` is `Some`, emit
   `&description={utf8_percent_encode(description, NON_ALPHANUMERIC)}`;
   when `tool.annotations` is `Some`, emit
   `&annotations={utf8_percent_encode(&serde_json::to_string(annotations)?, NON_ALPHANUMERIC)}`
   (serialization failure → `CamelError::RouteError` naming the tool).
   Absent fields emit nothing — the existing URI shape is unchanged for
   metadata-less tools.
4. Update every `RouteDslMcpTool { .. }` struct literal in the
   `#[cfg(test)] mod tests` of `mcp.rs` — there are 15 enumerating
   literals (no `..Default::default()` anywhere in the module;
   compiler-enumerated, first anchors 628, 673, 764, 788, 813, 868,
   1069, then 1102–1386) — add `description: None, annotations: None`
   to each.
5. Keep the public lowering signature `lower_all_mcp_to_routes` and
   `expand_mcp_into` unchanged.

**Tests:**
- `unknown_annotation_key_is_rejected_at_load`: setup — a YAML `mcp:`
  block whose tool declares `annotations: { readOnlyHint: true,
  retriableHint: true }` → action — `serde_yml::from_str::<
  RouteDslRoutes >` (the same parse entry the existing tests use) →
  assert — the result is an error whose message contains
  `retriableHint` (serde `deny_unknown_fields` names the key); command —
  `cargo test -p camel-dsl unknown_annotation_key_is_rejected_at_load`;
  expected — RED until step 1–2 (unknown-key rejection is pre-existing
  deny_unknown_fields behaviour at the tool level, but the nested
  annotations object must reject too).
- `lowering_emits_declared_description_and_annotations`: setup — the
  existing YAML fixture shape with a tool carrying `description: "Lookup
  a customer"` and `annotations: { title: "Lookup", readOnlyHint: true }`
  → action — parse + `expand_mcp_into` → assert — the lowered
  `mcp:crm/tool/lookup` `from` URI contains a `description` param that
  percent-decodes to `Lookup a customer` and an `annotations` param that
  percent-decodes to JSON with exactly keys `title` and `readOnlyHint`;
  command — `cargo test -p camel-dsl lowering_emits_declared`; expected
  — RED until step 3.
- `lowering_omits_params_when_metadata_absent`: setup — the existing
  metadata-less tool fixture → action — parse + lower → assert — the
  lowered URI contains no `description=` and no `annotations=` substring;
  command — `cargo test -p camel-dsl lowering_omits_params`; expected —
  GREEN immediately (regression guard for the default shape).
- `lowered_metadata_survives_the_percent_encoding_round_trip` (D5
  encoding probe): setup — a description containing `& = + # % space
  newline é` and annotations JSON with the same → action — lower, then
  percent-decode both params with
  `percent_encoding::percent_decode_str(..).decode_utf8()` → assert —
  both decode verbatim (byte-identical); command —
  `cargo test -p camel-dsl lowered_metadata_survives`; expected — RED
  until step 3.
- `all_five_annotation_keys_serialize_to_the_lowered_param`: setup — a
  tool declaring all five keys with explicit values → action — parse +
  lower → assert — the decoded `annotations` param JSON has exactly the
  five camelCase keys `title, readOnlyHint, destructiveHint,
  idempotentHint, openWorldHint` with the declared values; command —
  `cargo test -p camel-dsl all_five_annotation_keys`; expected — RED
  until step 3.
- `declared_empty_annotations_are_emitted_verbatim`: setup — a tool
  declaring `annotations: {}` → action — parse + lower → assert — the
  decoded `annotations` param is the empty JSON object `{}` (not absent,
  not `null` — pins design.md's declared-empty-is-verbatim decision);
  command — `cargo test -p camel-dsl declared_empty_annotations`;
  expected — RED until steps 1 and 3.

**Acceptance:**
- `cargo test -p camel-dsl` exits 0 with the six new tests passing.
- `cargo fmt --check --all` and
  `cargo clippy -p camel-dsl --all-targets -- -D warnings` exit 0.
- `grep -c "deny_unknown_fields" crates/camel-dsl/src/mcp.rs` shows the
  annotations struct carries it.

- [x] 1.1

### Task 1.2: Regenerate DSL schema + schema publication test

**Files:**
- `scripts/xtask/src/main.rs` (modified — one ts_export line)
- `schemas/dsl/route-schema.json` (modified — generated)
- `schemas/ts/RouteDslMcpTool.ts` (modified — generated, flat ts_dir)
- `schemas/ts/RouteDslMcpToolAnnotations.ts` (new — generated, flat
  ts_dir)
- `crates/camel-lint/schema/route-schema.json` (modified — generated,
  synced by xtask)
- `crates/camel-dsl/tests/schema_validation.rs` (modified)

**Steps:**
1. In `scripts/xtask/src/main.rs`, extend `export_ts_types` — add
   `ts_export!(ts_config, camel_dsl::mcp::RouteDslMcpToolAnnotations);`
   directly after the `RouteDslMcpTool` export line — ts-rs 12.0.1
   `TS::export` writes no dependencies, so without this
   `RouteDslMcpTool.ts` imports a module that is never generated while
   `--check` stays green.
2. `export CARGO_TARGET_DIR=/home/shared/tmp/mcp-tool-metadata/target`,
   then run `cargo xtask schema` (mutating mode) in the worktree root —
   it regenerates `schemas/dsl/route-schema.json`, the TS files, and
   syncs `crates/camel-lint/schema/route-schema.json`. Never hand-edit.
3. In `crates/camel-dsl/tests/schema_validation.rs`, add a test that
   reads `schemas/dsl/route-schema.json` (reuse the file's existing
   `workspace_root()` + `schema_path()` helpers), navigates to the
   `RouteDslMcpTool` definition (the
   `$defs` object), and asserts the `properties` map has `description`
   and `annotations`, that neither is in `required`, that
   `annotations.properties` has exactly the five honoured keys
   (`title`, `readOnlyHint`, `destructiveHint`, `idempotentHint`,
   `openWorldHint`), and that `annotations.additionalProperties` is
   `false` (schemars emits it from `deny_unknown_fields`).
4. Run `cargo test -p camel-lint` (the lane) — rschema fixtures are
   additive-field-safe; if any assertion enumerates tool properties
   exactly, update that fixture per the new schema (do not weaken the
   assertion).

**Tests:**
- `dsl_schema_publishes_description_and_annotations`: setup — the
  regenerated `schemas/dsl/route-schema.json` on disk → action — parse
  the JSON, walk to the `$defs.RouteDslMcpTool` definition → assert —
  `description` and `annotations` are defined optional properties,
  `annotations` admits exactly the five honoured keys with
  `additionalProperties: false`, and both
  `schemas/ts/RouteDslMcpTool.ts` and
  `schemas/ts/RouteDslMcpToolAnnotations.ts` exist on disk; command —
  `cargo test -p camel-dsl dsl_schema_publishes`; expected — RED until
  steps 1–2.

**Acceptance:**
- `cargo xtask schema --check` exits 0.
- `cargo test -p camel-dsl`, `cargo test -p camel-lint`, and
  `cargo test -p xtask` exit 0.

- [x] 1.2

## camel-component-mcp

### Task 2.1: Endpoint parse of description/annotations + metadata parity

**Files:**
- `crates/components/camel-component-mcp/src/endpoint.rs` (modified)
- `crates/components/camel-component-mcp/src/metadata.rs` (modified)
- `crates/components/camel-component-mcp/src/types.rs` (modified)

**Steps:**
1. In `types.rs`, add the rmcp-free strict spec type:
   `#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
   #[serde(deny_unknown_fields, rename_all = "camelCase")] pub struct
   McpToolAnnotationsSpec` with the same five `Option` fields as the DSL
   struct (title/read_only_hint/destructive_hint/idempotent_hint/
   open_world_hint, each `Option`, `#[serde(default)]`) — every new
   `pub` type and field gets a doc comment (`lint-missing-docs-ratchet`
   is a CI gate and mission 631 owns the ratchet files, so undocumented
   items cannot be exempted here). Also add
   `#[derive(Debug, Clone, PartialEq, Default)] pub struct
   ToolMetadata { pub description: Option<String>, pub annotations:
   Option<McpToolAnnotationsSpec> }` (no serde needed — assembled from
   parsed fields), documented likewise.
2. In `endpoint.rs`, extend `McpEndpointUri::Tool` with `description:
   Option<String>` and `annotations: Option<McpToolAnnotationsSpec>`.
   In `parse_consumer`'s `"tool"` arm: read optional param
   `description` verbatim; read optional param `annotations` and
   deserialize with `serde_json::from_str::<McpToolAnnotationsSpec>` —
   a JSON parse failure or an unknown key is an `McpError::Endpoint`
   naming the URI (masked) and the offending key. Absent params →
   `None` fields.
3. In `metadata.rs`, extend `McpMetadataDescriptor` with
   `#[uri_param(name = "description", desc = "Tool description emitted
   in tools/list (DSL lowering channel)")] pub _description:
   Option<String>` and the `annotations` counterpart, and extend the
   `mcp_metadata_uri_options_parity` test's `expected` vector with
   `"annotations"` and `"description"`.
4. Fix every exhaustive `McpEndpointUri::Tool { .. }` destructure that
   names fields (consumer.rs:303 destructures `name, input_schema` with
   `..` — extend it in Task 2.2, not here; endpoint.rs:204/214 use `..`
   and compile unchanged).

**Tests:**
- `endpoint_parses_declared_description_and_annotations`: setup — the
  lowered URI shape `mcp:crm/tool/lookup?schema=<enc>&description=<enc
  "Lookup a customer">&annotations=<enc {"title":"Lookup",
  "readOnlyHint":true}>` → action — `McpEndpointUri::parse` → assert —
  the `Tool` variant carries `description == Some("Lookup a customer")`
  and `annotations == Some(spec with title+readOnlyHint)`; command —
  `cargo test -p camel-component-mcp endpoint_parses_declared`; expected
  — RED until steps 1–2.
- `endpoint_rejects_unknown_annotation_key_in_uri`: setup — the same
  URI but `annotations` JSON carries `{"retriableHint":true}` → action —
  `McpEndpointUri::parse` → assert — `Err` whose message contains both
  `retriableHint` and the masked URI form
  `mcp:crm/tool/lookup?[redacted]` (the string-layer redactor truncates
  query material behind a sentinel); command —
  `cargo test -p camel-component-mcp endpoint_rejects_unknown`; expected
  — RED until step 2.
- `endpoint_treats_absent_metadata_as_none`: setup — today's
  metadata-less lowered URI (only `schema`) → action — parse → assert —
  `description == None && annotations == None`; command —
  `cargo test -p camel-component-mcp endpoint_treats_absent`; expected —
  GREEN immediately (regression guard).
- `mcp_metadata_uri_options_parity` (existing): extended expected list
  per step 3; command — `cargo test -p camel-component-mcp
  mcp_metadata_uri_options_parity`; expected — RED until step 3.

**Acceptance:**
- `cargo test -p camel-component-mcp --lib` exits 0.
- `cargo clippy -p camel-component-mcp --all-targets -- -D warnings`
  exits 0.
- `grep -c "rmcp::" crates/components/camel-component-mcp/src/types.rs`
  is 0 (rmcp stays confined to `src/adapter/`).

- [x] 2.1

### Task 2.2: Registry metadata plumbing + consumer wiring

**Files:**
- `crates/components/camel-component-mcp/src/registry.rs` (modified)
- `crates/components/camel-component-mcp/src/consumer.rs` (modified)
- `crates/components/camel-component-mcp/tests/server_tool_dispatch_test.rs` (modified)

**Steps:**
1. `ToolEntry` gains `pub metadata: ToolMetadata` (import from
   `crate::types`); update the `Clone` impl to clone it. `ReadyTool`
   gains `pub metadata: ToolMetadata`.
2. `register_with_plan` gains a final `metadata: ToolMetadata`
   parameter; both internal entry-construction sites (registry.rs ≈1103,
   ≈1126) store it; `ready_tools()` projects it into `ReadyTool`; the
   in-file test call site (`ready_snapshot_carries_route_id_and_plan`,
   registry.rs ≈1728) passes `ToolMetadata::default()`.
   `register()` keeps its exact signature and delegates to
   `register_with_plan(.., ToolMetadata::default())` — `register()`-based
   call sites compile untouched. `list_ready()` keeps its public
   `(name, input_schema)` shape. The resource registry
   (`ResourceRegistry::register_with_plan`) is NOT touched.
3. In `consumer.rs` (the `McpEndpointUri::Tool` match arm ≈303),
   destructure `description` and `annotations` too, assemble
   `ToolMetadata { description, annotations }`, and pass it to
   `register_with_plan`.
4. In `tests/server_tool_dispatch_test.rs`, extend the shared
   `register_tool` helper (≈880) — its `register_with_plan` call gains
   `ToolMetadata::default()` as the final argument; all its callers
   compile unchanged (the metadata-specific tests in Task 2.3 assemble
   their own metadata inline).

**Tests:** (both live in the in-file `#[cfg(test)] mod tests` of
`src/registry.rs` — `ready_tools()` is `pub(crate)`, invisible to
`tests/`)
- `reregistration_replaces_tool_metadata` (D5 re-registration probe):
  setup — a registry (mirror the existing in-file test harness) with a
  registered tool carrying `description == Some("v1")`; DROP the first
  registration's `Arc<()>` owner so the entry is dead (lazy-prune
  replaces dead entries) → action — re-register the same name via
  `register_with_plan` with `description == Some("v2")`, mark ready →
  assert — `ready_tools()` exposes `v2`, not `v1`; command —
  `cargo test -p camel-component-mcp --lib
  reregistration_replaces_tool_metadata`; expected — RED until steps
  1–2 (compile error counts as red).
- `ready_tools_project_metadata`: setup — a registered+ready tool with
  full annotations → action — `ready_tools()` → assert — the snapshot's
  `metadata` equals what was registered, and a metadata-less
  registration yields `ToolMetadata::default()`; command —
  `cargo test -p camel-component-mcp --lib ready_tools_project_metadata`;
  expected — RED until steps 1–2.

**Acceptance:**
- `cargo test -p camel-component-mcp --lib` exits 0.
- `cargo test -p camel-component-mcp` (full lane, includes tests/) exits 0
  — existing `register()`-based tests compile unchanged.

- [x] 2.2

### Task 2.3: Adapter `tools/list` emission (reproduce-first)

**Files:**
- `crates/components/camel-component-mcp/src/adapter/server.rs` (modified)
- `crates/components/camel-component-mcp/tests/server_tool_dispatch_test.rs` (modified)

**Steps:**
1. AUTHOR ALL FOUR TESTS FIRST (mission order: reproduce-first; A8: all
   four are authored before any implementation so the red run is
   observable) in `tests/server_tool_dispatch_test.rs`, using the
   existing harness (`spawn_server` + `rmcp_client` + direct registry
   registration), registering through `register_with_plan(.., metadata)`
   — the `register_tool` helper there passes `ToolMetadata::default()`
   after Task 2.2, so assemble metadata inline. PIN ONE UNUSED LOOPBACK
   IP PER TEST (A4: same-bind tests share one global registry and a live
   duplicate is rejected): `127.0.0.33:0` for the description test,
   `127.0.0.34:0` annotations, `127.0.0.35:0` default shape,
   `127.0.0.36:0` five keys.
2. Run `tool_description_appears_in_list_tools` — it must FAIL on the
   unmodified adapter (the adapter drops the entry's description).
   Record the red run.
3. Implement (step 4 below), then verify all four green.
4. In `adapter/server.rs` `list_tools` (≈196): after setting
   `tool.input_schema`, set `tool.description = Some(Cow::Owned(s))`
   when `entry.metadata.description` is `Some`, and set
   `tool.annotations = Some(ToolAnnotations::from_raw(title,
   read_only_hint, destructive_hint, idempotent_hint, open_world_hint))`
   built from `entry.metadata.annotations` when `Some` — `ToolAnnotations`
   is `#[non_exhaustive]` in rmcp 3.9.0, so a bare struct literal does
   NOT compile from outside the rmcp crate; `from_raw` takes exactly the
   five fields 1:1. Nothing else on `Tool` is touched — absent metadata
   leaves `Tool::default()`'s `None`s, and rmcp's
   `skip_serializing_if = "Option::is_none"` keeps the wire shape.

**Tests:**
- `tool_description_appears_in_list_tools`: setup — real listener
  (`spawn_server("127.0.0.33:0")`), tool registered via
  `register_with_plan` with `description == Some("Lookup a customer")`,
  `mark_ready` → action — rmcp client `list_tools(None)` → assert — the
  listed `lookup` tool's `description` == `Some("Lookup a customer")`;
  command — `cargo test -p camel-component-mcp --test
  server_tool_dispatch_test tool_description_appears_in_list_tools`;
  expected — RED on unmodified adapter (step 2), GREEN after step 4.
- `tool_annotations_appear_in_list_tools`: same setup on
  `127.0.0.34:0` with `annotations { readOnlyHint: true }` → assert —
  serialized tool JSON `annotations.readOnlyHint == true`; command —
  `cargo test -p camel-component-mcp --test server_tool_dispatch_test
  tool_annotations_appear_in_list_tools`; expected — RED until step 4.
- `tool_without_metadata_keeps_the_default_shape`: register on
  `127.0.0.35:0` with `ToolMetadata::default()` → assert —
  `serde_json::to_value(&tool)` object keys == exactly
  `["inputSchema", "name"]` (sorted); command — `cargo test -p
  camel-component-mcp --test server_tool_dispatch_test
  tool_without_metadata_keeps_the_default_shape`; expected — GREEN
  immediately on unmodified adapter (this is the regression guard — if
  it is red before step 4, an existing behaviour broke; stop and
  investigate).
- `annotations_are_honoured_only_for_listed_keys`: register on
  `127.0.0.36:0` with all five keys (`title: "Lookup", readOnlyHint:
  false, destructiveHint: true, idempotentHint: true, openWorldHint:
  false`) → assert — serialized `annotations` object keys == exactly the
  five camelCase keys with those values; command — `cargo test -p
  camel-component-mcp --test server_tool_dispatch_test
  annotations_are_honoured_only_for_listed_keys`; expected — RED until
  step 4.

**Acceptance:**
- All four prescribed tests pass; the red run of step 2 is recorded in
  the task report.
- `cargo test -p camel-component-mcp --test rmcp_boundary_test` exits 0.
- `cargo clippy -p camel-component-mcp --all-targets -- -D warnings`
  exits 0.

- [x] 2.3

## Integration

### Task 3.1: DSL→tools/list end-to-end + full local gates

**Files:**
- `crates/components/camel-component-mcp/tests/dsl_e2e_test.rs` (modified)

**Steps:**
1. Extend `dsl_e2e_test.rs` (mirror its existing mcp fixtures): parse a
   YAML/JSON route definition whose `mcp:` block declares a tool with
   `description` and `annotations`, start the consumer against a real
   listener, connect an rmcp client, issue `tools/list`, and assert the
   metadata arrives on the wire. Reuse the file's existing helpers.
2. Run the full local gate set for the touched crates (Acceptance
   below) and fix anything they surface.

**Tests:**
- `dsl_declared_metadata_reaches_list_tools`: setup — YAML with
  `mcp:` block (server `crm`, tool `lookup` carrying
  `description: "Lookup a customer & = + # % é"` — the reserved and
  non-ASCII characters exercise the consumer's own percent-decode path —
  and `annotations: { title: "Lookup", readOnlyHint: true }`), consumer
  started on `127.0.0.43:0` → action — parse, start the consumer on the
  loopback bind, rmcp `tools/list` → assert — the entry carries the
  description verbatim (all special characters intact) and
  `annotations.readOnlyHint == true`; command — `cargo test -p
  camel-component-mcp --test dsl_e2e_test
  dsl_declared_metadata_reaches_list_tools`; expected — RED until
  Tasks 1.1–2.3 are in place.

**Acceptance:**
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` and
  `cargo clippy -p camel-component-mcp --all-targets -- -D warnings`
  exit 0.
- `cargo test -p camel-dsl` and `cargo test -p camel-component-mcp`
  exit 0.
- `cargo xtask schema --check` exits 0.
- No file outside `crates/camel-dsl/**`,
  `crates/components/camel-component-mcp/**`, `schemas/**`,
  `crates/camel-lint/schema/**`, `scripts/xtask/src/main.rs` (the
  Task 1.2 ts_export line),
  `openspec/changes/mcp-tool-metadata/**` is modified (mission 631 owns
  `crates/camel-processor/**`, `crates/camel-test/src/harness.rs`, and
  the ratchet files).

- [x] 3.1
