## MODIFIED Requirements

### Requirement: Route-declared credential sources

The route `security_policy` block SHALL accept an optional
`credential_sources` list. Each entry SHALL name one extraction source:
`authorization_header`, a query parameter, a cookie, or a custom header.
When the key is absent, the effective list SHALL be
`[authorization_header]` only (ADR-0033 fail-closed default). Unknown or
malformed source forms SHALL be rejected at route load time, not at request
time. Every transport consumer (HTTP, WS, MCP, gRPC) SHALL extract tokens
according to this declaration via the shared extraction helper. Sources the
transport cannot carry SHALL be rejected at route load time with an error
naming the source and the transport. Non-carryable sources by transport:
`ws:` and `mcp:` cannot carry `query_param`; `grpc:` cannot carry
`query_param` or `cookie` (`authorization_header` maps to the
`authorization` metadata key and `{header: {name}}` to the same-named
metadata key); `http:` and a `wasm:` source route with an http-listener
carry all four sources.

#### Scenario: default is header-only when key absent

- **GIVEN** a `from: http://` route with `security_policy: {roles: [...]}`
  and no `credential_sources` key
- **WHEN** the route is loaded and a request arrives with a valid Bearer
  token in the `Authorization` header
- **THEN** authentication succeeds exactly as before the change

#### Scenario: absent key rejects cookie-transported token

- **GIVEN** the same route without `credential_sources`
- **WHEN** a request arrives with no `Authorization` header and a valid token
  in a cookie
- **THEN** authentication fails with `Unauthenticated` (HTTP 401)

#### Scenario: malformed source form rejected at load

- **GIVEN** a route declaring `credential_sources: [{cookie: {}}]` (missing
  `name`)
- **WHEN** the route is loaded
- **THEN** loading fails with a parse error naming the field

#### Scenario: empty list and empty names rejected at load

- **GIVEN** routes declaring `credential_sources: []`, or
  `[{query_param: {param: ""}}]`, or `[{cookie: {name: ""}}]`
- **WHEN** each route is loaded
- **THEN** loading fails with an error naming the invalid entry

#### Scenario: invalid custom-header name rejected at load

- **GIVEN** a route declaring `credential_sources: [{header: {name:
  "Bad Header:"}}]` (not a valid HTTP header token)
- **WHEN** the route is loaded
- **THEN** loading fails with an error naming the header source

#### Scenario: sources on non-authenticating policy variant rejected at load

- **GIVEN** a route whose `security_policy` block declares only `ref`, only
  `wasm`, or only `permission` — no `roles` and no `scopes` — with a
  `credential_sources` key present
- **WHEN** the route is loaded
- **THEN** loading fails with an error naming the policy block, because
  `credential_sources` is supported only on the authenticating variants
  (`roles`, `scopes`)

#### Scenario: custom header source authenticates API key

- **GIVEN** a route declaring `credential_sources:
  [{header: {name: X-API-Key}}]` with the native credential store holding the
  key
- **WHEN** a request arrives with `X-API-Key: <valid key>` and no
  `Authorization` header
- **THEN** authentication succeeds and maps the stored principal

#### Scenario: gRPC honors declared custom-header source

- **GIVEN** a `from: grpc://` route declaring
  `credential_sources: [{header: {name: X-API-Key}}]` with the native
  credential store holding the key
- **WHEN** a gRPC request carries the token in the `x-api-key` metadata key
- **THEN** the request authenticates against the configured provider,
  matching HTTP behavior for the same declaration

#### Scenario: gRPC default remains authorization bearer

- **GIVEN** a `from: grpc://` route with no declared `credential_sources`
- **WHEN** a request presents `authorization: Bearer <token>` metadata
- **THEN** the request authenticates (existing default preserved)

#### Scenario: uncarryable source on gRPC rejected at load

- **GIVEN** a `from: grpc://` route declaring
  `credential_sources: [{query_param: {param: ticket}}]` or
  `[{cookie: {name: session}}]`
- **WHEN** the route is loaded
- **THEN** loading fails with an error naming the source and the transport,
  because gRPC metadata cannot carry query parameters or cookies

#### Scenario: uncarryable source on WS rejected at load

- **GIVEN** a `from: ws://` route declaring
  `credential_sources: [{query_param: {param: ticket}}]`
- **WHEN** the route is loaded
- **THEN** loading fails with an error naming the source and the transport,
  because a WebSocket route cannot carry a query-parameter credential source

#### Scenario: uncarryable source on MCP rejected at load

- **GIVEN** a `from: mcp://` route declaring
  `credential_sources: [{query_param: {param: ticket}}]`
- **WHEN** the route is loaded
- **THEN** loading fails with an error naming the source and the transport,
  because an MCP route cannot carry a query-parameter credential source
