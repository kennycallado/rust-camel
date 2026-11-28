# Proposal: mcp-tool-metadata

## Why

An MCP host cannot show what a served tool does, nor gate on "safe to call
without asking". `tools/list` today returns only `name` and `inputSchema`:
the adapter builds every `Tool` from `Tool::default()` and sets those two
fields, and the DSL's `RouteDslMcpTool` has no field that could carry a
description or annotations (bd rc-9vdsr, observer finding 9b, 2026-11-26).
Tool metadata exists in the MCP protocol — `Tool.description` and
`Tool.annotations` (`title`, `readOnlyHint`, `destructiveHint`,
`idempotentHint`, `openWorldHint`) — and the server SDK (rmcp 3.9.0)
already models both. The missing piece is operator config: a way to declare
the metadata in the `mcp:` DSL block and carry it to `tools/list`.

## What Changes

- `RouteDslMcpTool` (camel-dsl) gains optional `description` (string) and
  optional `annotations` (an object with exactly the five MCP keys).
  `serde(deny_unknown_fields)` stays: an unknown annotation key is a
  load-time error, never a silent drop.
- The lowering emits `description` / `annotations` as presence-based,
  percent-encoded query parameters on the lowered
  `mcp:<server>/tool/<name>` route (same channel as `schema`).
- camel-component-mcp parses the parameters strictly (unknown annotation
  key in a URI fails consumer start), carries the metadata through the
  tool registry, and `tools/list` emits it. A tool declared without
  metadata keeps today's exact `tools/list` entry shape.
- `schemas/dsl/route-schema.json` (+ TS) is regenerated with
  `cargo xtask schema`, not hand-edited.

Out of scope: resource metadata, `Tool.title` (the top-level rmcp field
distinct from `annotations.title`), `output_schema`, `icons`, `_meta`,
RMCP-facing defaults for absent hints.

## Acceptance criteria

- A tool declaring `description` and/or `annotations` surfaces both in
  `tools/list` for every ready tool.
- A tool declaring neither produces a `tools/list` entry byte-shape-
  identical to today's (only `name` + `inputSchema`).
- An unknown annotation key fails at load with an error naming the key.
- Only `title`, `readOnlyHint`, `destructiveHint`, `idempotentHint`,
  `openWorldHint` are honoured and mapped 1:1 onto rmcp
  `ToolAnnotations`.
- `cargo xtask schema --check` passes after regeneration.
- The v1 protocol surface requirement in `mcp-component` states the
  honoured keys and the load-time rejection.

## Risk budget

- Wire-shape risk is the main hazard: an accidental default (empty
  string, defaulted hint) would change every existing deployment's
  `tools/list`. Mitigated by `skip_serializing_if = "Option::is_none"`
  semantics — fields stay `None` unless declared — and a dedicated
  default-shape test.
- The registry/registration signature churn is contained in
  camel-component-mcp; `register()` keeps its signature (tests
  unaffected), only `register_with_plan` grows a metadata parameter.

Bd: rc-9vdsr
