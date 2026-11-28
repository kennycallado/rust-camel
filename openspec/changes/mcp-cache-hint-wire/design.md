# Design: mcp-cache-hint-wire

## Approach

Two wire tests in the existing raw-HTTP harness, one ADDED spec requirement.
No production code.

```
raw_json_rpc_post (tests/common + server_protocol_test.rs harness)
  ├─ resources/read + _meta{protocolVersion: 2026-07-28, clientCapabilities}
  │    → rmcp fills ttlMs:0 / cacheScope:"private"  → assert both + contents
  └─ resources/read + params{uri} only (no _meta version)
       → rmcp legacy fallback (2025-03-26 semantics) → assert contents,
         assert neither field present
```

Both tests drive the real listener (`McpServerRegistry::get_or_spawn`) and a
hand-owned route channel: the test registers `crm://customers` in
`handle.resource_registry`, marks it ready, holds the `mpsc::Receiver<McpResourceRead>`,
and answers each read by sending an `McpResource` through
`read.reply` (the same pattern `server_resource_dispatch_test.rs` uses).

## Probe conclusions (rmcp 3.9.0, installed source)

Probed once, in design, against
`~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/rmcp-3.9.0/`:

1. **Where the fill happens.** `handler/server.rs::handle_request` computes
   `is_2026_07_28_or_later` from `context.protocol_version()` — the request
   `_meta` version, falling back to the stateless `peer_info` when `_meta`
   names no version (`service.rs::RequestContext::protocol_version`). For a
   stateless request rmcp builds that `peer_info` from the
   `MCP-Protocol-Version` header, defaulting to `2025-03-26` when the header
   is absent (`transport/streamable_http_server/tower.rs`,
   `peer_info_for_stateless_request`) — so a version-less request resolves
   to `2025-03-26`, never `None`. The component's
   `StreamableHttpServerConfig` leaves `stateless_protocol_metadata_required`
   at its default `false`, so the stateless metadata checks do not reject
   the version-less read up front. On every handler result:
   `is_2026_07_28_or_later ⇒ result.fill_missing_cache_hints()`, else
   `strip_result_type_for_legacy_peer()`.
2. **What gets filled.** `model.rs::fill_missing_cache_hints` covers
   `ReadResourceResult` among others: complete results missing the fields
   get `ttlMs: 0` and `cacheScope: Private`; handler-set values are kept.
3. **The route-resource read builds an unfilled result.** The component's
   `adapter/server.rs::read_resource` route path (after the skills branch)
   returns `ReadResourceResult::new(vec![resource_contents(resource)])` with
   no explicit ttl/cacheScope — only the skill-file branch sets them
   explicitly. So for route resources the rmcp fill is the only wire source,
   and the filled shape is observable exactly when the request names
   `2026-07-28`.
4. **The trap.** The inline-negotiation `-32022` rejection fires only when
   `_meta` names a version that is *present* and unsupported. A request with
   *no* `_meta` version skips that branch, `is_2026_07_28_or_later` is
   `false`, and the read is served through the legacy path — success, route
   content, no hints. This is rmcp-internal peer semantics, not a component
   compatibility path; the canonical `-32022` rejection for explicit
   unsupported versions is unchanged.
5. **SEP-2243 header validation layer.** For stateless POSTs whose
   `MCP-Protocol-Version` header is ≥ `2026-07-28`, rmcp's
   `validate_standard_headers` requires an `Mcp-Name` header equal to
   `params.uri` for name-bearing methods (`NAME_FROM_URI` lists
   `resources/read`; `tools/list` and `resources/list` carry no name). The
   component's `stateless_protocol_metadata_required` default does not
   affect this check. Wire-verified payloads (temporary probe binary,
   deleted after the run):
   - no `Mcp-Name` → `400` / `{"error":{"code":-32020,"message":"missing
     required Mcp-Name header for \`resources/read\`"}}`
   - full request (both `_meta` keys + all three headers) → `200`
     `{"result":{"resultType":"complete","ttlMs":0,"cacheScope":"private",
     "contents":[{"uri":"crm://customers","mimeType":"text/plain",
     "text":"canned-route-resource-body"}]}}`
   - bare params, no `_meta`, no headers → `200`
     `{"result":{"contents":[{"uri":"crm://customers","mimeType":"text/plain",
     "text":"canned-route-resource-body"}]}}` — no `ttlMs`, no `cacheScope`,
     no `resultType`
   - version-only `_meta` → `400` / `-32602` (missing clientCapabilities)

Conclusion: the wire shape required by the order already exists. Tests only.

## Why the version must be pinned

Without `io.modelcontextprotocol/protocolVersion: "2026-07-28"` in the
request `_meta`, rmcp treats the caller as a pre-2026-07-28 peer and skips
`fill_missing_cache_hints` (probe item 4). A read test that omitted the
version would assert "hints absent", contradicting the requirement it is
meant to prove — and if rmcp's fallback ever changed, the test would break
for the wrong reason. Test 1 sends the full `2026-07-28` `_meta` (both
required keys: `protocolVersion` and `clientCapabilities`, mirroring the
existing `list_request` helper — `missing_required_keys(&V_2026_07_28)`
rejects a version-only `_meta` with `-32602`) plus the `MCP-Protocol-Version`,
`Mcp-Method`, and `Mcp-Name` headers — SEP-2243 requires the method/name
pair at that version and rmcp's `validate_standard_headers` rejects a
name-bearing method whose `Mcp-Name` does not equal `params.uri`
(probe-verified: without `Mcp-Name` the reply is HTTP 400 / JSON-RPC
`-32020` "missing required Mcp-Name header for `resources/read`" and the
handler never runs; `tools/list`/`resources/list` carry no name, which is
why the existing `list_request` helper needs no such header). Test 2 sends
the bare params only.

## Test design

Location: `crates/components/camel-component-mcp/tests/server_protocol_test.rs`
— the file that owns the sibling cache-metadata wire tests and the
`raw_json_rpc_post` harness. New loopback IPs per repo convention: `127.0.0.96`
and `127.0.0.97` (verified unclaimed — `skills_extension_test.rs` owns
`127.0.0.81`–`127.0.0.95`, and `camel-test`'s `mcp_dispatch_timeout_test.rs`
binds `127.0.0.85`).

**Test 1 — `route_resource_read_carries_cache_hints_for_2026_07_28`**
(bind `127.0.0.96:0`)

Request:

```json
{"jsonrpc":"2.0","id":21,"method":"resources/read","params":{
  "uri":"crm://customers",
  "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28",
           "io.modelcontextprotocol/clientCapabilities":{}}}}
```

Headers: `MCP-Protocol-Version: 2026-07-28`, `Mcp-Method: resources/read`,
`Mcp-Name: crm://customers` (probe-verified requirement — see "Why the
version must be pinned").

Assert: `value["result"]["ttlMs"] == 0`, `value["result"]["cacheScope"] ==
"private"`, and `value["result"]["contents"]` carries the route's answered
`McpResource` text (`canned-route-resource-body`) with its URI.

**Test 2 — `route_resource_read_without_version_meta_has_no_hints`**
(bind `127.0.0.97:0`)

Request:

```json
{"jsonrpc":"2.0","id":22,"method":"resources/read","params":{
  "uri":"crm://customers"}}
```

No `_meta`, no protocol headers. Assert: the reply is a success result whose
`contents` carry the same route text, and `value["result"]` has **no**
`ttlMs` and **no** `cacheScope` key (`Value::is_null()` on the indexed
fields — serde skips absent fields, so absence renders as `Null` in the
parsed `Value`).

Both tests need the route to answer: spawn a `tokio::spawn` task owning the
`mpsc::Receiver<McpResourceRead>` that replies with the route's `McpResource`
(`{ uri, content: <bytes>, mime_type: "text/plain" }` — `types.rs`) through
`read.reply` (`dispatch_bound` resolves the oneshot reply into
`resource_contents`).

Gap clause: if either assertion fails on the current code, this is a
production gap — stop, park `blocked: gap`, attach the failing wire payload.
No adapter change is authorized inside this mission.

## Alternatives considered

- **Drive the read through `RmcpClient::read_resource`** — rejected: it
  decodes into `McpResourceRead`/`McpResource` and drops protocol metadata,
  so the asserted fields never surface. The raw JSON-RPC POST is the wire.
- **Extend "List-result cache metadata"** — rejected: that requirement is
  scoped to `tools/list`/`resources/list` results; the read surface is
  distinct, and an ADDED requirement keeps every existing scenario verbatim
  (order constraint).
- **Reuse a shared listener across the two tests** — rejected: each test
  spawns its own bind (repo convention, per-test IP) so the no-version
  request cannot race or share state with the versioned one.

Single-phase change: no `## Phases` section.
