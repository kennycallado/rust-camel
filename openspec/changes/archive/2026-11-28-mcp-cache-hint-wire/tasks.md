# Tasks: mcp-cache-hint-wire

Single-phase change (design.md has no `## Phases` section). Tests-only:
no production code may change. If either test fails on the current code,
STOP and report `blocked: gap` with the failing wire payload — do not
modify `src/` (the adapter gap clause in design.md).

## camel-component-mcp

### Task 1.1: route-resource cache-hint wire tests

**Files:**
- `crates/components/camel-component-mcp/tests/server_protocol_test.rs` (modified)

**Steps:**
1. Extend the existing types import to
   `use camel_component_mcp::types::{McpResource, McpResourceRead, McpToolInvocation};`
   (`McpResource` is new to this file; the other two are already imported).
2. Add near the existing cache-metadata tests (after
   `tools_list_empty_catalog_still_carries_cache_metadata`, before
   `discover_request`):
   - `const CANNED_ROUTE_RESOURCE_BODY: &str = "canned-route-resource-body";`
     (doc comment: the route's canned answer text both wire tests assert on).
   - `fn resources_read_request(id: i64, with_version_meta: bool) -> (serde_json::Value, Vec<(&'static str, &'static str)>)`
     building the envelope with `jsonrpc: "2.0"`, `method: "resources/read"`,
     `id` taken from the `id` argument, and `params` from the branch below.
     `with_version_meta = true` → params carry
     `{"uri":"crm://customers","_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}`
     and the header vector is
     `[("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "resources/read"), ("Mcp-Name", "crm://customers")]`
     (both `_meta` keys are required — rmcp's
     `missing_required_keys(&V_2026_07_28)` rejects a version-only `_meta`
     with `-32602`; the headers are SEP-2243's requirement at that version,
     and the `Mcp-Name` header equal to `params.uri` is mandatory for
     name-bearing methods — rmcp's `validate_standard_headers` answers
     `400` / `-32020` "missing required Mcp-Name header for `resources/read`"
     without it, probe-verified; `list_request` needs no `Mcp-Name` because
     list methods carry no name).
     `with_version_meta = false` → params are `{"uri":"crm://customers"}`
     only, empty header vector (a stateless request with no version and no
     protocol headers).
   - `async fn answer_resource_reads(mut rx: tokio::sync::mpsc::Receiver<McpResourceRead>)`
     that loops `while let Some(read) = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv()).await.expect("route read must arrive within 2s")`
     and answers each read with
     `let _ = read.reply.send(McpResource { uri: read.uri.clone(), content: CANNED_ROUTE_RESOURCE_BODY.as_bytes().to_vec(), mime_type: "text/plain".to_owned() });`
     (doc comment: the test acts as the route's pipeline — the adapter's
     `src/adapter/server.rs::read_resource` dispatches the read and awaits
     the oneshot reply through `dispatch_bound`; the bounded receive follows
     the `next_envelope` precedent in `error_projection_test.rs` and keeps
     `cargo xtask lint-unbounded-wait` green — a bare `rx.recv().await`
     fails that gate).
3. Add test `route_resource_read_carries_cache_hints_for_2026_07_28`
   (bind `127.0.0.96:0`, `#[tokio::test]`):
   - `spawn_server(bind)`, re-fetch the handle with
     `McpServerRegistry::global().get_or_spawn(bind, &server_cfg(bind))`
     (exact pattern of `tools_list_carries_cache_metadata`).
   - Register `crm://customers` with an
     8-slot `mpsc::channel::<McpResourceRead>` via
     `handle.resource_registry.register("crm://customers".to_string(), "cache-hint-wire-route".to_string(), rtx, Arc::downgrade(&owner))`
     (the exact four-argument form the
     existing cache-metadata tests use), `mark_ready("crm://customers")`,
     then `tokio::spawn(answer_resource_reads(rrx))`.
   - `let (request, headers) = resources_read_request(21, true);`
     POST with `raw_json_rpc_post(addr, &request, &headers).await`; parse
     the body as `serde_json::Value`.
   - Assert `value["result"]["ttlMs"] == serde_json::json!(0)` and
     `value["result"]["cacheScope"] == serde_json::json!("private")`
     (assert messages must quote the whole reply on mismatch).
   - Assert the result's `contents` array has one entry whose
     `["text"] == CANNED_ROUTE_RESOURCE_BODY` and `["uri"] == "crm://customers"`
     — the hints ride a complete, successful read, not an error reply.
4. Add test `route_resource_read_without_version_meta_has_no_hints`
   (bind `127.0.0.97:0`, `#[tokio::test]`): identical registration and
   answer loop (route id `cache-hint-fallback-route`), then
   `resources_read_request(22, false)` → `raw_json_rpc_post` → parse.
   - Assert success: `value.get("error").is_none()` (no `error` key in the
     reply) and the `contents` array carries the same
     `CANNED_ROUTE_RESOURCE_BODY` text with `uri == "crm://customers"` —
     the read must be served, not rejected.
   - Assert `value["result"]["ttlMs"].is_null()` and
     `value["result"]["cacheScope"].is_null()` (serde skips absent fields,
     so absence renders as `Null` in the parsed `Value`) — rmcp's legacy
     fallback (`2025-03-26` peer semantics) must not fill the hints.
5. Do NOT touch any file other than the one listed above; do not add
   dependencies; do not modify `spawn_server`, `raw_json_rpc_post`, or the
   existing tests.

**Tests:**
- `route_resource_read_carries_cache_hints_for_2026_07_28`:
  setup — real listener on `127.0.0.96:0` with ready route resource
  `crm://customers` whose answering task returns the canned body →
  action — raw JSON-RPC POST `resources/read` with the full `2026-07-28`
  `_meta` (protocolVersion + clientCapabilities) and the
  `MCP-Protocol-Version`/`Mcp-Method`/`Mcp-Name` headers → assert —
  `result.ttlMs == 0`, `result.cacheScope == "private"`, and
  `result.contents[0].text == "canned-route-resource-body"` with
  `uri == "crm://customers"`.
  command — `cargo test -p camel-component-mcp --test server_protocol_test route_resource_read_carries_cache_hints_for_2026_07_28`
  expected — PASS on the current code (rmcp fills the hints; no production
  change authorized). A failure here is `blocked: gap`.
- `route_resource_read_without_version_meta_has_no_hints`:
  setup — real listener on `127.0.0.97:0` with the same ready route
  resource and answering task → action — the same POST with bare
  `{"uri": "crm://customers"}` params, no `_meta`, no protocol headers →
  assert — no `error` key, `contents[0].text == "canned-route-resource-body"`,
  and both `result.ttlMs` and `result.cacheScope` are `Null` (absent).
  command — `cargo test -p camel-component-mcp --test server_protocol_test route_resource_read_without_version_meta_has_no_hints`
  expected — PASS on the current code. A rejection (`-32022`/`-32602`) or
  filled hints here is `blocked: gap`.

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/mcp-cache-hint-wire/target cargo test -p camel-component-mcp --test server_protocol_test` exits 0 with both new test nodes passing (run from the worktree root).
- `CARGO_TARGET_DIR=/home/shared/tmp/mcp-cache-hint-wire/target cargo fmt --check --all` exits 0.
- `CARGO_TARGET_DIR=/home/shared/tmp/mcp-cache-hint-wire/target cargo clippy -p camel-component-mcp --all-targets -- -D warnings` exits 0.
- `git -C /home/shared/rust-camel-worktrees/mcp-cache-hint-wire diff --stat` shows only `crates/components/camel-component-mcp/tests/server_protocol_test.rs` changed.
- `cargo xtask lint-unbounded-wait` exits 0 (the bounded receive in `answer_resource_reads` is load-bearing for this gate).
- No new `unwrap()` outside the file's existing test style (`cargo xtask lint-unwrap` passes; test-bin `unwrap` in assertions follows the file's current conventions).

- [x] 1.1
