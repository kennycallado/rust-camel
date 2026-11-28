# Design: mcp-tool-metadata

## Approach

A linear config flow, one channel, no new transport surface:

```
RouteDslMcpTool {description?, annotations?}          (camel-dsl)
  → lower_all_mcp_to_routes: presence-based params
      &description=<percent-encoded string>
      &annotations=<percent-encoded strict JSON>
  → McpEndpointUri::Tool {description, annotations}    (endpoint.rs,
      strict parse: unknown annotation key ⇒ error)
  → register_with_plan(+metadata) → ToolEntry          (consumer.rs,
      registry.rs) — component-owned, rmcp-free struct
  → ReadyTool projects metadata                        (registry.rs)
  → list_tools: Tool::default() + fields only when     (adapter/server.rs,
      Some; map spec → rmcp::model::ToolAnnotations)   sole rmcp touchpoint
```

**Field mapping** (probed against the registry source, rmcp 3.9.0 —
`~/.cargo/registry/.../rmcp-3.9.0/src/model/tool.rs`):

| DSL key            | rmcp `ToolAnnotations` field | Type |
|--------------------|------------------------------|------|
| `title`            | `title`                      | `Option<String>` |
| `readOnlyHint`     | `read_only_hint`             | `Option<bool>` |
| `destructiveHint`  | `destructive_hint`           | `Option<bool>` |
| `idempotentHint`   | `idempotent_hint`            | `Option<bool>` |
| `openWorldHint`    | `open_world_hint`            | `Option<bool>` |

rmcp `Tool` carries `description: Option<Cow<'static, str>>` and
`annotations: Option<ToolAnnotations>`; both serde-skip when `None`
(`skip_serializing_if = "Option::is_none"`, camelCase wire names), so
leaving them `None` reproduces today's `tools/list` entry exactly
(`name` + `inputSchema` only) — no empty strings, no defaulted hints.
DSL `annotations.title` maps to `ToolAnnotations.title`, NOT the
separate top-level `Tool.title` field (not in the MCP annotation set
the order prescribes).

**Load-time rejection.** Two strict layers, both fail-closed:
1. DSL: new `RouteDslMcpToolAnnotations` struct with
   `#[serde(deny_unknown_fields)]` + `rename_all = "camelCase"`; the
   outer `RouteDslMcpTool` keeps `deny_unknown_fields`. An unknown key
   under `annotations` (or under the tool) fails YAML/JSON parse —
   the load — with serde's error naming the key.
2. Component: the `annotations` URI parameter deserializes into the
   same-shaped strict struct (`McpToolAnnotationsSpec`), so a
   hand-written URI cannot smuggle an unknown key past the DSL.

**Key casing is deliberately mixed.** The sibling DSL tool keys are
snake_case (`input_schema`, `max_tools` — the tool struct has no
`rename_all`), while the annotation keys use the MCP camelCase wire
names (`readOnlyHint`, …) so operator config reads identically to the
MCP protocol surface. There is no snake_case alias: `read_only_hint` is
an unknown key and fails closed at load, exactly like any other
invented key.

**Declared-empty is verbatim, never collapsed.** `annotations: {}`
deserializes to `Some(ToolAnnotations::default())` (all fields `None`)
and `tools/list` emits `"annotations":{}` — declared is declared, and
the default-shape rule covers only a tool that declares neither field.
Likewise an explicitly empty `description` is emitted as `""`. Omission
(declaring neither) is the only way to keep today's shape.

**Emission is presence-based** (the `declared_params` convention):
parameters are appended only when the block declares the value, keeping
"declared" distinguishable from "defaulted" at the consumer, exactly as
`mcp.declared.*` does. Declared values pass verbatim (an explicitly
empty description is emitted as `""`; omission is how an operator says
nothing).

**rmcp boundary** (enforced by `rmcp_boundary_test`): `rmcp::` appears
only under `src/adapter/`. The registry stores the component-owned
`ToolMetadata { description: Option<String>, annotations:
Option<McpToolAnnotationsSpec> }`; the adapter maps spec →
`rmcp::model::ToolAnnotations`.

**Call-site churn.** `ToolEntry` and `ReadyTool` gain the metadata
(`Clone` impl updated); `register_with_plan` gains a `ToolMetadata`
parameter, `register()` keeps its signature and delegates with
`ToolMetadata::default()`; `list_ready` keeps its public
`(name, input_schema)` shape. `McpEndpointUri::Tool` matches elsewhere
all use `..`, so the new fields are additive.

**Schema**: `cargo xtask schema` regenerates
`schemas/dsl/route-schema.json` + TS from
`schemars::schema_for!` — never hand-edited.

**Reproduce-first**: before implementing, a test registers a tool whose
registry entry carries a declared description and asserts it appears in
`tools/list` — red on `main` (the adapter drops it), green after.

## Affected crates

- `camel-dsl`: `RouteDslMcpTool` + new annotations struct, lowering,
  lowering tests, regenerated schema.
- `camel-component-mcp`: endpoint parse, registry entries, consumer
  registration, adapter `list_tools`, tests.
- `schemas/` + `schemas/ts/`: regenerated artifacts (xtask-owned).

## Architecture boundaries

- **DSL**: pure config AST + lowering; metadata rides the existing
  query-param channel, never Exchange headers or body (spec: operator
  config stays off the wire).
- **Components**: camel-component-mcp owns the strict parse, storage,
  and emission; no other component changes.
- **Runtime/API**: camel-api, camel-core, camel-test untouched
  (mission 631 owns camel-processor/harness — not touched).

Single-phase change: one coherent slice, no phase grouping.
