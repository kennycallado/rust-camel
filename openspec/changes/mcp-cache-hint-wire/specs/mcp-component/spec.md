## ADDED Requirements

### Requirement: Route-resource read cache hints

The MCP server SHALL return every complete `resources/read` result for a
route resource with SEP-2549 cache metadata — `ttlMs: 0` and
`cacheScope: "private"` — when the request names protocol version
`2026-07-28` in its `_meta`, because protocol revision `2026-07-28` marks
both fields required on complete read results and strict clients reject
payloads that omit them. The route-resource read path builds its result
without the metadata; the server SDK fills it on the wire for `2026-07-28`
peers, and this requirement pins that filled shape with a canonical
scenario. A `resources/read` request that names no `_meta` protocol version
is served through the SDK's legacy peer semantics: the read still dispatches
to the route and returns the route's content, and the result SHALL NOT gain
the cache metadata. That no-version case is pinned so the `2026-07-28`
scenario cannot pass for the wrong reason; it does not reinstate a
compatibility path — a request naming an explicit unsupported version is
still rejected with `-32022` unchanged.

#### Scenario: route resource read carries cache hints for 2026-07-28

- **GIVEN** a started MCP server with a ready route resource at
  `crm://customers` whose route answers the read
- **WHEN** a host issues `resources/read {uri: "crm://customers"}` over
  Streamable-HTTP with `_meta` naming protocol version `2026-07-28`
- **THEN** the JSON-RPC result object contains `"ttlMs": 0` and
  `"cacheScope": "private"` alongside the resource contents

#### Scenario: route resource read without version meta has no hints

- **GIVEN** the same started server with the ready route resource
- **WHEN** a host issues the same `resources/read` with no `_meta` protocol
  version (a stateless request)
- **THEN** the read still succeeds and returns the route's content
- **AND** the result object contains neither `ttlMs` nor `cacheScope`
