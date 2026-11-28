# Proposal: mcp-cache-hint-wire

## Why

Protocol revision `2026-07-28` marks SEP-2549 cache metadata (`ttlMs`,
`cacheScope`) required on every complete `resources/read` result, and strict
peers reject read payloads that omit them. The component's canonical
`mcp-component` spec pins that shape for `tools/list` and `resources/list`
("List-result cache metadata") and for skill-file reads ("MCP Skills file
reads and path safety"), but has **no scenario for a route-resource read**
(`crm://customers`-style URIs registered by `mcp:<server>/resource/<name>`
routes). The route-resource read path itself builds its result without the
metadata; rmcp 3.9.0 fills `ttlMs: 0` / `cacheScope: "private"` on the wire
for `2026-07-28` peers (`ServerResult::fill_missing_cache_hints`), so there
is no wire gap — what is missing is the canonical scenario and the wire test
proving it (bd rc-xp5da). rmcp's fill only fires when the request names
`2026-07-28` in `_meta`; a stateless request without the version falls back
to `2025-03-26` semantics and the hints are not filled at all, so the test
must pin the version explicitly and a second test must prove the no-version
fallback does not gain the hints (otherwise the positive test could pass for
the wrong reason).

## What Changes

- A wire-level test: a `resources/read` over Streamable-HTTP carrying the
  `2026-07-28` `_meta` protocol version against a ready route resource
  returns a complete result with `ttlMs: 0` and `cacheScope: "private"`
  alongside the route's content.
- A second wire test: the same read without a `_meta` protocol version still
  succeeds and returns the route's content, and the result carries neither
  field — pinning the legacy-fallback trap so the first test cannot pass
  for the wrong reason.
- The `mcp-component` canonical spec gains an ADDED requirement with those
  two scenarios; existing scenarios are preserved verbatim.
- No production code change: the probe (design.md) shows the filled shape
  already exists on the wire. If either test exposes a real gap, the mission
  stops and parks with `blocked: gap` and the failing wire payload.

Out of scope: list-result metadata (already specced), skills reads (already
specced), a caching design (ttl values stay the conservative 0/private), any
`camel-sql`, `camel-core`, or `scripts/xtask` file.

## Acceptance criteria

- `route_resource_read_carries_cache_hints_for_2026_07_28` passes against the
  real listener and asserts `ttlMs == 0` and `cacheScope == "private"` on the
  raw JSON-RPC result.
- `route_resource_read_without_version_meta_has_no_hints` passes and asserts
  the same read succeeds without either field.
- `openspec validate mcp-cache-hint-wire --type change` is clean; the delta
  adds exactly one requirement with exactly those two scenarios.
- All quality gates pass with no production-code diff.

## Risk budget

Test-only change on an existing, already-covered listener surface. Risks:
rmcp upgrade changing the fill behavior (pinned by the test), and wire-shape
assumptions (mitigated by driving a raw JSON-RPC POST, not the component's
decoding client, which drops protocol metadata).

Bd: rc-xp5da
