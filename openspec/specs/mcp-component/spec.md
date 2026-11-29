# mcp-component Specification

## Purpose
The `mcp:` component and its dual client and server roles. It baselines on
protocol revision `2026-07-28`, provides tool-call and resource-read
producers, a shared listener registry with readiness gating, JSON Schema
validation, fail-closed authentication, and catalog cardinality caps.
## Requirements
### Requirement: MCP component scheme and dual roles

The system SHALL register a `camel-component-mcp` crate exposing the `mcp:`
URI scheme. A single `Component` impl SHALL own both the Consumer (MCP server,
inbound) and Producer (MCP client, outbound) roles, disambiguated by whether
an endpoint creates a consumer or a producer — mirroring the `http:` scheme.

#### Scenario: metadata declares both roles

- **GIVEN** the `mcp:` component is registered
- **WHEN** the registry harvests `ComponentMetadata`
- **THEN** `supports_consumer` and `supports_producer` are both `true` and
  `supports_streaming` is `true`

#### Scenario: client producer endpoint resolves a named server

- **GIVEN** a configured MCP server map entry named `crm`
- **WHEN** a producer endpoint is built from `mcp:call?server=crm&tool=lookup`
- **THEN** the endpoint resolves the `crm` entry and construction succeeds

### Requirement: Baseline protocol version `2026-07-28`

The MCP component SHALL baseline exclusively on protocol revision
`2026-07-28`. The server SHALL advertise `2026-07-28` as its only supported
protocol version and SHALL NOT implement any pre-`2026-07-28` compatibility or
fallback path. The client SHALL negotiate using the discover lifecycle with
`2026-07-28` as its only preferred version.

#### Scenario: server advertises only 2026-07-28 via discover

- **GIVEN** a started MCP server
- **WHEN** a host issues `server/discover`
- **THEN** the response lists exactly `["2026-07-28"]` as supported protocol
  versions and includes the server identity and capabilities

#### Scenario: pre-2026-07-28 request is rejected

- **GIVEN** a started MCP server
- **WHEN** a client sends a request whose `_meta` protocol version is
  `2025-11-25` (or any version other than `2026-07-28`)
- **THEN** the server responds with JSON-RPC error `-32022`
  (`UnsupportedProtocolVersionError`) whose `data.supported` lists
  `["2026-07-28"]`
- **AND** the server emits a `warn!` naming the peer and the rejected version

#### Scenario: legacy initialize attempt does not open a session

- **GIVEN** a started MCP server
- **WHEN** a legacy client attempts the `initialize` handshake and then sends a
  follow-up request carrying a pre-`2026-07-28` `_meta` version
- **THEN** no `Mcp-Session-Id` is issued and the follow-up request is rejected
  with `-32022`

#### Scenario: legacy initialize is rejected fail-closed

- **GIVEN** a started MCP server
- **WHEN** a client sends `initialize` offering protocol version
  `2025-11-25` (or any version other than `2026-07-28`)
- **THEN** the server responds with JSON-RPC error `-32022` whose
  `data.supported` lists `["2026-07-28"]`
- **AND** no success response carrying a server-default protocol version is
  returned (no fallback path)

### Requirement: Client producer tool call

The system SHALL provide an `mcp:call?server=<name>&tool=<name>` producer that
issues a JSON-RPC `tools/call` to the resolved MCP server once per Exchange,
carrying the `2026-07-28` protocol version and client capabilities in request
`_meta` (no `initialize` handshake, no session), using the Exchange body as
the arguments object, and SHALL return the tool result as the Exchange output
body.

#### Scenario: tool call returns result

- **GIVEN** a started `mcp:call` producer whose server answers `tools/call`
- **WHEN** an Exchange with a JSON arguments body is sent
- **THEN** the producer issues `tools/call`, receives the result, and sets it
  as the output body

#### Scenario: tool call carries per-request protocol metadata

- **GIVEN** a started `mcp:call` producer
- **WHEN** three Exchanges are sent in sequence
- **THEN** each of the three `tools/call` requests independently carries
  `io.modelcontextprotocol/protocolVersion = 2026-07-28` in `_meta`
- **AND** no `initialize` request and no `Mcp-Session-Id` is ever sent

### Requirement: Client producer resource read

The system SHALL provide an `mcp:read?server=<name>&uri=<resource-uri>`
producer, distinct from `mcp:call`, that issues a JSON-RPC `resources/read`
addressed by URI with no arguments body. The Exchange contract for read SHALL
NOT field-sniff tool-vs-resource on a single operation.

#### Scenario: resource read returns content

- **GIVEN** a started `mcp:read` producer whose server answers
  `resources/read`
- **WHEN** an Exchange is sent with `server=docs` and `uri=file:///a`
- **THEN** the producer issues `resources/read`, receives the content, and sets
  it as the output body

### Requirement: Producer fail-fast on incompatible remote

When a producer resolves and starts a client for a named server whose
`server/discover` does not report `2026-07-28` (or which does not implement
`server/discover`), endpoint start SHALL fail with a `CamelError` naming the
server and the detected or absent version. The producer SHALL NOT fall back to
a legacy lifecycle and SHALL NOT defer the failure to per-Exchange time.

#### Scenario: remote without 2026-07-28 fails endpoint start

- **GIVEN** an `mcp:call` producer configured for server `legacy` whose
  discover reports only `2025-11-25`
- **WHEN** the producer endpoint starts
- **THEN** start fails with a `CamelError` naming `legacy` and `2025-11-25`
- **AND** a `warn!` is emitted before the error is returned

#### Scenario: remote without discover fails endpoint start

- **GIVEN** an `mcp:call` producer configured for a server that returns
  `METHOD_NOT_FOUND` for `server/discover`
- **WHEN** the producer endpoint starts
- **THEN** start fails with a `CamelError` indicating the remote is not a
  `2026-07-28` server, with no legacy fallback attempted

### Requirement: rmcp SDK confinement boundary

The system SHALL confine every `rmcp` import to files under `src/adapter/`
within `camel-component-mcp`. No type originating from `rmcp` SHALL appear in
the component's public surface; only project-owned, Camel-shaped types
(`McpToolInvocation`, `McpToolResult`, `McpResource`) SHALL cross the
boundary. A boundary test SHALL fail if any `rmcp::` path appears outside
`src/adapter/`.

#### Scenario: boundary test passes

- **GIVEN** the built `camel-component-mcp` crate
- **WHEN** the boundary test scans source files for `rmcp::` usage outside
  `src/adapter/`
- **THEN** the scan finds zero violations and the test passes

### Requirement: MCP server shared listener registry

The system SHALL spawn exactly one Streamable-HTTP listener plus one JSON-RPC
dispatch loop per bind address, shared by every tool and resource consumer
route on that server. The first consumer to start on a bind SHALL spawn the
listener; subsequent consumers on the same bind SHALL reuse the existing
handle. A consumer that declares an incompatible configuration (bind conflict,
TLS mode, body caps) for an already-spawned bind SHALL fail to start with a
`CamelError`.

#### Scenario: first consumer spawns the listener

- **GIVEN** no listener exists for bind `127.0.0.1:9100`
- **WHEN** the first `mcp:crm/tool/lookup` consumer starts
- **THEN** a Streamable-HTTP listener is spawned for that bind

#### Scenario: second consumer reuses the listener

- **GIVEN** a listener already exists for bind `127.0.0.1:9100`
- **WHEN** a second `mcp:crm/tool/search` consumer starts on the same bind
- **THEN** no new listener is spawned and the consumer registers into the
  existing per-listener tool registry

#### Scenario: conflicting bind rejected

- **GIVEN** a listener exists for `127.0.0.1:9100` with TLS enabled
- **WHEN** a consumer starts on the same bind declaring TLS disabled
- **THEN** the consumer fails to start with a `CamelError`

### Requirement: Tool and resource route registration

Each `mcp:<server>/tool/<name>` consumer route SHALL register its tool
name and an `mpsc::Sender<McpToolInvocation>` into the per-listener
`McpToolRegistry` at `Consumer::start()`, then mark itself ready. Each
`mcp:<server>/resource/<name>` consumer route SHALL register its declared MCP
resource URI (operator config) into the per-listener `McpResourceRegistry`,
mapping that URI to the route. A consumer that stops SHALL unregister its
entry so that subsequent calls return a clean MCP error, not a panic on a dead
channel.

Registration SHALL be scoped to a live owner. Each registration SHALL carry
an owner-liveness token minted by the registering consumer. `register()`
SHALL reject a name or URI whose entry belongs to a live owner. If the
existing entry's owner is dead, `register()` SHALL replace the entry, and
the replacement SHALL take over the name without operator action or process
restart. Unregistration at `stop()` SHALL remove the entry only when the
stopping consumer still owns it. Resolution and listing SHALL ignore and
reclaim entries whose owner is dead.

#### Scenario: tool call routes to the registered handler

- **GIVEN** a started `mcp:crm/tool/lookup` consumer with a registered handler
- **WHEN** the dispatch loop receives `tools/call {name: "lookup", args}`
- **THEN** the invocation is sent to the route's handler and the route's result
  is returned

#### Scenario: stopped tool is unregistered

- **GIVEN** a started `mcp:crm/tool/lookup` consumer that then stops
- **WHEN** the dispatch loop receives `tools/call {name: "lookup"}`
- **THEN** the call returns a clean MCP method-error and no dead channel is
  awaited

#### Scenario: aborted consumer releases its name

- **GIVEN** a started `mcp:crm/tool/lookup` consumer whose bridge task is
  aborted and whose consumer is dropped without `stop()`
- **WHEN** a new `mcp:crm/tool/lookup` consumer starts on the same bind in
  the same process
- **THEN** registration succeeds and the new consumer owns the entry

#### Scenario: dropped consumer releases its name

- **GIVEN** a started `mcp:crm/tool/lookup` consumer that is dropped without
  `stop()`
- **WHEN** a new `mcp:crm/tool/lookup` consumer starts on the same bind in
  the same process
- **THEN** registration succeeds and the new consumer owns the entry

#### Scenario: live duplicate still rejected

- **GIVEN** two consumers with a started tool registration of the same name
  on the same bind
- **WHEN** the second consumer starts while the first is still live
- **THEN** the second start fails with the "already registered" error

#### Scenario: late stop does not remove the replacement

- **GIVEN** consumer A died without `stop()` and consumer B took over the
  name
- **WHEN** a late `stop()` attributed to consumer A runs
- **THEN** consumer B's entry stays registered and live

### Requirement: Resource URI addressing

A declared resource SHALL carry an MCP resource URI (operator config). The
`McpResourceRegistry` SHALL map that URI to the resource route.
`resources/list` SHALL advertise the registered URIs. `resources/read {uri}`
SHALL resolve the URI through the registry, send an `McpResourceRead` into the
bound route, and return the route's body. A `resources/read` for an unknown
URI or a stopped resource route SHALL return a clean MCP error and SHALL NOT
create an Exchange.

While a skills root is configured, the Skills catalog SHALL own the `skill://`
namespace: manifest URIs SHALL be served from the catalog before registry
resolution, and a resource route declaring a `skill://` URI on that listener
SHALL fail consumer start with a `CamelError`. One URI has exactly one owner.

Resource registration SHALL follow the same owner-liveness scoping as tool
registration. A resource URI whose owner is dead SHALL be replaceable by a
new registration. A late `stop()` SHALL NOT remove a successor's resource
entry. `resources/list` SHALL NOT advertise a URI whose owner is dead.

#### Scenario: resources list advertises URIs

- **GIVEN** a started server with a resource route declaring URI
  `crm://customers`
- **WHEN** a host issues `resources/list`
- **THEN** the response includes `crm://customers`

#### Scenario: resource read by URI dispatches to the route

- **GIVEN** a started resource route for URI `crm://customers`
- **WHEN** a host issues `resources/read {uri: "crm://customers"}`
- **THEN** the read is routed to the bound route and the route's body is
  returned

#### Scenario: unknown resource URI rejected

- **GIVEN** a started server with no resource registered at `crm://unknown`
- **WHEN** a host issues `resources/read {uri: "crm://unknown"}`
- **THEN** the call returns a clean MCP error and no Exchange is created

#### Scenario: stopped resource route rejected

- **GIVEN** a resource route for URI `crm://customers` that has stopped and
  unregistered
- **WHEN** a host issues `resources/read {uri: "crm://customers"}`
- **THEN** the call returns a clean MCP error and no Exchange is created

#### Scenario: dead-owner resource URI is replaced on restart

- **GIVEN** a resource consumer for URI `crm://customers` that was dropped
  without `stop()`
- **WHEN** a new resource consumer for the same URI starts in the same
  process
- **THEN** registration succeeds, and a `resources/read` dispatches to the
  new route

#### Scenario: a skill URI route conflicts with a skills root

- **GIVEN** a live listener with a configured skills root
- **WHEN** a resource consumer declares a `skill://` URI on that bind
- **THEN** consumer start fails with a `CamelError`
- **AND** catalog reads keep serving the skill files

### Requirement: Readiness gating

The MCP server SHALL advertise only ready routes in `tools/list` and
`resources/list`, filtering by the ready flag at list/dispatch time (stateless:
there is no `initialize` handshake to gate on). A tool whose consumer has not
yet marked ready SHALL NOT appear in the catalog. A `tools/call` for a
not-ready tool SHALL be rejected. An entry whose owner is dead SHALL NOT
appear in the catalog even if its ready flag was set before the owner died.

#### Scenario: not-ready tool is hidden from listing

- **GIVEN** a server with one consumer still starting
- **WHEN** a host issues `tools/list`
- **THEN** the not-ready tool is absent from the response

#### Scenario: dead-owner tool is hidden from listing

- **GIVEN** a tool that was marked ready and whose consumer then died
  without `stop()`
- **WHEN** a host issues `tools/list`
- **THEN** the tool is absent from the response

### Requirement: Tool argument JSON Schema validation

The system SHALL validate `tools/call` arguments against the tool's declared
input JSON Schema (operator config, ADR-0032 trusted) before the invocation
reaches the route. An args payload that fails schema validation SHALL be
rejected with a clean MCP error and SHALL NOT produce an Exchange.

#### Scenario: valid args pass validation

- **GIVEN** a tool route with an input schema requiring `{id: string}`
- **WHEN** a host calls the tool with `{"id": "42"}`
- **THEN** validation passes and the invocation reaches the route

#### Scenario: invalid args rejected before dispatch

- **GIVEN** a tool route with an input schema requiring `{id: string}`
- **WHEN** a host calls the tool with `{"id": 7}`
- **THEN** the call is rejected with a schema-validation error and no Exchange
  is created

### Requirement: MCP server fail-closed authentication

The MCP server endpoint SHALL enforce the ADR-0061 per-bind exposure
gate at consumer start. A loopback bind SHALL start without a
`security_policy`. A non-loopback bind SHALL expose its routes only
when a route declares a `security_policy` or the operator acknowledges
public exposure for that bind address (`allow_public_exposure`,
fail-closed when empty). The gate SHALL refuse a non-loopback route
that has neither. The bind SHALL prefer a loopback address. A bind
that exposes routes publicly on a non-loopback interface after an
explicit acknowledgement SHALL emit a `warn!` log, because MCP inputs
are adversary-controlled Exchange data that crosses the ADR-0032 trust
boundary into the data plane.

Enforcement is route-level: the adapter SHALL carry the inbound HTTP request
headers onto the Exchange, and each request SHALL pass through the route's
`SecurityPolicy` before any route step. A denied request SHALL produce a tool
error result or a resource error body, and the route body SHALL NOT run.

Route security plans SHALL be scoped to a live owner. Each plan SHALL
retain the registering consumer's owner token. Registering a plan for a
`route_id` whose incumbent plan belongs to a live owner SHALL NOT remove
or overwrite the incumbent plan. A plan whose owner is dead SHALL be
replaced by a new registration and SHALL be ignored by plan lookup and
the exposure gate. A `stop()` SHALL remove the route's security plan
only when the stopping consumer still owns it. A late `stop()` of a dead
owner SHALL NOT remove a live replacement's plan, because a missing plan
downgrades dispatch to unauthenticated pass-through. A consumer whose
`Consumer::start()` fails after plan registration SHALL NOT remove or
overwrite a plan owned by another live consumer. A consumer that wins
registration of a tool name or resource URI SHALL re-assert its route
security plan after winning; the re-assertion SHALL overwrite a plan
whose owner is another consumer, even a live one, because entry
ownership proves the right to the route identity.

#### Scenario: loopback policy-less bind starts

- **GIVEN** a `mcp:` server declaration with no `security_policy` and a
  loopback bind
- **WHEN** the server consumer starts
- **THEN** the consumer starts successfully; `validate_server_policy`
  returns no refusal for the loopback policy-less config

#### Scenario: non-loopback policy-less bind refused without ack

- **GIVEN** a `mcp:` server declaration with no `security_policy`, bind
  `0.0.0.0:9100`, and an empty `allow_public_exposure` acknowledgement map
- **WHEN** the server consumer starts
- **THEN** the kernel per-bind exposure gate fails the start with a
  `CamelError` and no route is exposed

#### Scenario: acknowledged public non-loopback exposure warns

- **GIVEN** a `mcp:` server declaration with bind `0.0.0.0:9100` and a
  route exposed publicly on that bind under an `allow_public_exposure`
  acknowledgement
- **WHEN** the server consumer starts
- **THEN** the consumer starts successfully and emits a `warn!` about the
  public non-loopback exposure

#### Scenario: request without credentials denied

- **GIVEN** a tool route with a `security_policy` requiring the role
  `mcp-client`
- **WHEN** a host calls the tool without an `Authorization` header
- **THEN** the call returns a tool error result and no Exchange reaches the
  route body

#### Scenario: request with valid credentials granted

- **GIVEN** a tool route with a `security_policy` requiring the role
  `mcp-client`
- **WHEN** a host calls the tool with a valid `Authorization: Bearer <token>`
  whose principal holds `mcp-client`
- **THEN** the call succeeds, the route body runs, and the principal is
  attached to the Exchange

#### Scenario: late stop keeps the replacement's security plan

- **GIVEN** consumer A died without `stop()` and consumer B re-registered
  the same route identity with its own security plan
- **WHEN** a late `stop()` attributed to consumer A runs
- **THEN** the route's dispatch keeps enforcing consumer B's plan and does
  not fall back to unauthenticated pass-through

#### Scenario: failed duplicate start keeps the incumbent's security plan

- **GIVEN** consumer A is live with a security plan and a registered tool
  name
- **WHEN** consumer B starts on the same route identity and fails the
  duplicate-name guard
- **THEN** the route's dispatch keeps enforcing consumer A's plan and no
  failure-path cleanup removed or overwrote it

#### Scenario: concurrent restart loser cannot strip the winner's plan

- **GIVEN** consumer A died without `stop()` leaving its entry and plan
  behind, and consumers B and C start concurrently on the same route
  identity
- **WHEN** C wins the entry registration and B fails the duplicate guard
  and runs its failure cleanup
- **THEN** the route's dispatch enforces C's security plan and does not
  fall back to unauthenticated pass-through

### Requirement: Catalog cardinality cap

The system SHALL bound the number of tools and resources per named server by a
configurable `max_tools` and `max_resources` (default 128 each), declared via
the per-item config channel (ADR-0038, `#[serde(deny_unknown_fields)]`,
hardened-but-raisable, no global disable switch). On breach, the system SHALL
reject the (N+1)th route at `Consumer::start()` with a clean `CamelError` and
SHALL NOT silently truncate the catalog. Cap enforcement SHALL prune
dead-owner entries first, so a dead entry under any name releases its slot.
An entry whose owner is dead SHALL release its cap slot, both on prune and on
replace. A replacement that takes over a dead owner's name SHALL NOT consume
an additional slot.

#### Scenario: 129th tool rejected

- **GIVEN** a server with `max_tools` left at default 128 and 128 tools
  registered
- **WHEN** the 129th tool consumer starts
- **THEN** the consumer fails to start with a `CamelError`

#### Scenario: raised cap allows more tools

- **GIVEN** a server declaring `max_tools: 200`
- **WHEN** 150 tool consumers start
- **THEN** all 150 start successfully

#### Scenario: takeover at full cap does not consume a slot

- **GIVEN** a server with `max_tools` 128 and 128 tools registered, one of
  which belongs to a dead owner
- **WHEN** a new consumer starts and takes over the dead owner's name
- **THEN** the start succeeds and the registry still holds 128 entries

#### Scenario: dead entry under another name releases its slot

- **GIVEN** a server with `max_tools` 128 and 128 tools registered, one of
  which belongs to a dead owner under a different name
- **WHEN** a new consumer starts and registers a new tool name
- **THEN** the start succeeds and the registry still holds 128 entries

### Requirement: MCP DSL block and lowering

The system SHALL provide a declarative `mcp:` DSL block that declares a named
server (bind, TLS, `security_policy`, `max_tools`, `max_resources`) and its
tools and resources, each tool carrying an input JSON Schema. The block SHALL
lower each tool to an `mcp:<server>/tool/<name>` consumer route and each
resource to an `mcp:<server>/resource/<name>` consumer route, injecting the
schema as a validation step — structurally analogous to the `rest:`→`http:`
lowering. The listener bind, TLS, and `security_policy` are properties of the
named server, not per-tool URI options. A tool whose `input_schema` is not a
JSON object SHALL be rejected at lowering with an error naming the tool and
the actual JSON kind of the offending value — the same predicate the
consumer applies to the decoded `schema` endpoint parameter, applied at
parse time instead of consumer start (bd rc-ap58). Load behavior is
unchanged: a non-object `input_schema` deserializes into the AST verbatim;
the rejection is lowering-owned.

A tool or resource declaration MAY additionally carry an opt-in pipeline:
`to` (a single endpoint URI shorthand) or `steps` (the standard
`RouteDslStep` list the route and rest surfaces use). Declaring BOTH on one
declaration SHALL be rejected at lowering with an error naming the
declaration. With neither, the lowered route keeps the identity pipeline
(no steps) — v1 behavior unchanged. The shorthand and the step list lower
through the same construction the rest surface uses; no step translation,
wrapping, or reordering is applied (bd rc-23y2).

#### Scenario: DSL block lowers to consumer routes

- **GIVEN** a `mcp:` block declaring server `crm` with tool `lookup`
- **WHEN** the DSL is parsed and lowered
- **THEN** an `mcp:crm/tool/lookup` consumer route exists carrying the declared
  input schema

#### Scenario: schema lives in operator config not on the wire

- **GIVEN** a lowered `mcp:crm/tool/lookup` route
- **WHEN** an Exchange is processed
- **THEN** the input schema is sourced from the DSL config, not from any
  Exchange header or body

#### Scenario: Non-object tool input schema is rejected at lowering

- **GIVEN** a `mcp:` block whose tool `lookup` declares a non-object
  `input_schema` (a JSON string, number, array, boolean, or null)
- **WHEN** the DSL is parsed and lowered
- **THEN** lowering fails with an error naming the tool `lookup` and the
  JSON kind of the offending value, and no consumer route is produced for
  the block

#### Scenario: tool with steps lowers to a processing pipeline

- **GIVEN** a `mcp:` block whose tool `lookup` declares a `steps` list with
  one `to: log:audit` step
- **WHEN** the DSL is parsed and lowered
- **THEN** the `mcp:crm/tool/lookup` consumer route carries exactly that
  step list, and a `tools/call` executes the steps instead of returning
  the call's own arguments

#### Scenario: resource with to shorthand lowers to a processing pipeline

- **GIVEN** a `mcp:` block whose resource `customers` declares
  `to: direct:mirror`
- **WHEN** the DSL is parsed and lowered
- **THEN** the `mcp:crm/resource/customers` consumer route carries exactly
  one `To` step targeting `direct:mirror`

#### Scenario: declaration without steps or to keeps the identity pipeline

- **GIVEN** a `mcp:` block whose tool `lookup` and resource `customers`
  declare neither `steps` nor `to`
- **WHEN** the DSL is parsed and lowered
- **THEN** both lowered consumer routes carry no steps, byte-identical to
  the v1 catalog-only lowering

#### Scenario: steps and to declared together are rejected at lowering

- **GIVEN** a `mcp:` block whose tool `lookup` (or resource `customers`)
  declares both `to` and `steps`
- **WHEN** the DSL is parsed and lowered
- **THEN** lowering fails with an error naming the tool or resource, and
  no consumer route is produced for the declaration

### Requirement: Route-owned tool dispatch, no auto-loop

The system SHALL NOT provide any automatic loop that dispatches a tool call and
returns its result to an LLM turn without an explicit route step. The MCP
producer SHALL be a dispatch target only; the route SHALL own the decision to
dispatch and the reshaping of the result into an LLM tool message.

#### Scenario: producer does not loop back to LLM

- **GIVEN** a `mcp:call` producer and an LLM route
- **WHEN** the producer returns a tool result
- **THEN** the result is returned to the route as the Exchange output and no
  automatic second LLM call is made by the component

### Requirement: v1 protocol surface

The system SHALL support exactly one transport — Streamable HTTP — and exactly
two base MCP primitives — Tools (full) and Resources (read-on-demand) — plus one
negotiated extension: Skills. The Skills extension SHALL be advertised only when
a skills root is configured; without a root the server advertises no extension
and behaves exactly as before. The system SHALL reject or decline every other
MCP transport and primitive: the stdio transport, the legacy HTTP+SSE
transport, the Prompts primitive, `resources/subscribe`, the `2026-07-28`
`subscriptions/listen` change-feed stream, and the optional
`resources/directory/read` method (`directoryRead` stays `false`).

For each ready tool, `tools/list` SHALL emit the tool's declared
`description` (a free-form string) and `annotations` when the DSL declares
them. The honoured annotation keys are exactly the MCP set — `title`,
`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint` —
mapped 1:1 onto the server SDK's `ToolAnnotations`; no other key is
invented, honoured, or passed through. An annotation key outside that set
SHALL fail the load (the DSL parse rejects it; the endpoint parse rejects
it in a hand-written URI), never silently drop or forward it. A tool that
declares no description and no annotations SHALL keep the exact
`tools/list` entry shape of a metadata-less tool: no empty description
string and no defaulted annotation hints. The DSL JSON schema SHALL
publish the `description` and `annotations` properties of a tool
declaration.

#### Scenario: stdio transport unsupported

- **GIVEN** an `mcp:` endpoint configuration
- **WHEN** a configuration declares a stdio transport
- **THEN** the configuration is rejected with a `CamelError` at construction

#### Scenario: legacy HTTP+SSE transport unsupported

- **GIVEN** an `mcp:` endpoint configuration
- **WHEN** a configuration declares the legacy HTTP+SSE transport
- **THEN** the configuration is rejected with a `CamelError` at construction

#### Scenario: prompts unsupported

- **GIVEN** a started MCP server
- **WHEN** a host issues `prompts/list`
- **THEN** the server responds that the prompts capability is unavailable

#### Scenario: resource subscriptions unsupported

- **GIVEN** a started MCP server
- **WHEN** a host issues `resources/subscribe`
- **THEN** the server responds that the operation is unsupported

#### Scenario: skills extension is absent without a root

- **GIVEN** a started MCP server whose configuration declares no skills root
- **WHEN** a host issues `server/discover` and then `skills/list`
- **THEN** discover advertises no Skills extension
- **AND** `skills/list` answers method not found

#### Scenario: skills extension is present with a root

- **GIVEN** a started MCP server whose configuration declares a skills root
- **WHEN** a host issues `server/discover`
- **THEN** discover advertises Resources and the
  `io.modelcontextprotocol/skills` extension with `directoryRead` false
- **AND** `resources/directory/read` is not advertised or implemented

#### Scenario: tool description appears in tools/list

- **GIVEN** a ready tool whose DSL declaration carries a `description`
- **WHEN** a host issues `tools/list`
- **THEN** the tool's entry carries that description verbatim

#### Scenario: tool annotations appear in tools/list

- **GIVEN** a ready tool whose DSL declaration carries `annotations` with
  `readOnlyHint: true`
- **WHEN** a host issues `tools/list`
- **THEN** the tool's entry carries annotations with `readOnlyHint: true`

#### Scenario: tool without metadata keeps the default shape

- **GIVEN** a ready tool whose DSL declaration carries neither `description`
  nor `annotations`
- **WHEN** a host issues `tools/list`
- **THEN** the tool's entry carries only `name` and `inputSchema` — no
  description key and no annotations key

#### Scenario: unknown annotation key is rejected at load

- **GIVEN** an `mcp:` block whose tool declares `annotations` with a key
  outside the honoured set
- **WHEN** the DSL is parsed
- **THEN** the parse fails naming the unknown key

#### Scenario: unknown annotation key in a hand-written URI is rejected at start

- **GIVEN** a hand-written `mcp:<server>/tool/<name>` consumer URI whose
  `annotations` parameter carries JSON with a key outside the honoured set
- **WHEN** the endpoint URI is parsed
- **THEN** the parse fails with an error naming the unknown key

#### Scenario: annotations are honoured only for listed keys

- **GIVEN** a ready tool whose DSL declaration carries all five honoured
  annotation keys with explicit values
- **WHEN** a host issues `tools/list`
- **THEN** the tool's entry carries annotations with exactly those five
  keys and values

#### Scenario: DSL schema publishes description and annotations

- **GIVEN** the regenerated DSL JSON schema artifact
- **WHEN** the `mcp` tool declaration definition is inspected
- **THEN** it defines the optional `description` and `annotations`
  properties, and `annotations` admits only the five honoured keys

### Requirement: Standard Streamable-HTTP request headers

On the Streamable-HTTP transport the server SHALL accept and the client SHALL
emit the `2026-07-28` standard request headers `Mcp-Method` and `Mcp-Name` on
JSON-RPC POST, and SHALL NOT depend on `Mcp-Session-Id` for request routing.

#### Scenario: session header is not required

- **GIVEN** a started MCP server
- **WHEN** a host issues `tools/call` with no `Mcp-Session-Id` header
- **THEN** the request is dispatched normally on the strength of its `_meta`
  protocol version alone

### Requirement: Component-local MCP types

All MCP-specific request, result, and invocation types
(`McpToolInvocation`, `McpToolResult`, `McpResourceRead`, `McpResource`) SHALL
remain inside `camel-component-mcp`. No MCP type SHALL be added to `camel-api`
or any other crate. Cross-crate Exchange contracts SHALL use the existing
`Body` and header types only (e.g. a `CamelMcpToolCall` header), honoring the
ADR-0045 module-discipline ceiling.

#### Scenario: camel-api gains no MCP type

- **GIVEN** the built workspace
- **WHEN** `camel-api`'s public items are inspected
- **THEN** no type whose name begins with `Mcp` is present

### Requirement: List-result cache metadata

The MCP server SHALL include SEP-2549 cache metadata — `ttlMs` and
`cacheScope` — in every `tools/list` and `resources/list` result, because
protocol revision `2026-07-28` marks both fields required and strict clients
reject result payloads that omit them. Until a caching design exists, list
results SHALL be non-cacheable: `ttlMs: 0` and `cacheScope: "private"`
(the catalog is dynamic under readiness gating, and list results must not be
shared across authorization contexts).

#### Scenario: tools/list carries cache metadata

- **GIVEN** a started MCP server with at least one ready tool route
- **WHEN** a host issues `tools/list` over Streamable-HTTP
- **THEN** the JSON-RPC result object contains `"ttlMs": 0` and
  `"cacheScope": "private"` alongside the `tools` array

#### Scenario: resources/list carries cache metadata

- **GIVEN** a started MCP server with at least one ready resource route
- **WHEN** a host issues `resources/list` over Streamable-HTTP
- **THEN** the JSON-RPC result object contains `"ttlMs": 0` and
  `"cacheScope": "private"` alongside the `resources` array

#### Scenario: empty list still carries cache metadata

- **GIVEN** a started MCP server with no ready tool routes
- **WHEN** a host issues `tools/list`
- **THEN** the result object still contains `"ttlMs": 0` and
  `"cacheScope": "private"` (field presence does not depend on catalog
  cardinality)

### Requirement: Producer request deadline bounds every post-connect request

The Producer role SHALL apply a configurable request deadline to every
post-connect request it issues to a remote MCP server (`tools/call`,
`resources/read`). The deadline SHALL be configured per remote as
`request_timeout_secs` (whole seconds, minimum 1) and SHALL default to 120
seconds when the option is absent. The startup budgets stay unchanged and
stay separate phase limits — 5 s for DNS resolution and 5 s for TCP connect
— and the DNS-resolution and TCP-connect errors SHALL name those 5 s
budgets. DNS pinning SHALL remain unchanged.

#### Scenario: stalled server trips the deadline when it expires

- **GIVEN** a remote configured with `request_timeout_secs = 1` that accepts
  the connection, answers `server/discover`, and never answers a
  `tools/call` request
- **WHEN** the producer dispatches `mcp:call?server=<remote>&tool=slow` and
  the 1 s deadline expires (the test allows a generous scheduler-tolerance
  watchdog rather than asserting an exact duration)
- **THEN** the dispatch fails with an error naming the operation, the tool,
  and the bound that fired:
  `tool call 'slow' exceeded the 1s request deadline`

#### Scenario: stalled resource read trips the deadline when it expires

- **GIVEN** a remote configured with `request_timeout_secs = 1` that accepts
  the connection, answers `server/discover`, and never answers a
  `resources/read` request
- **WHEN** the producer dispatches `mcp:read?server=<remote>&uri=<uri>` and
  the 1 s deadline expires (same watchdog tolerance)
- **THEN** the dispatch fails with an error naming the operation, the
  resource URI, and the bound that fired:
  `resource read '<uri>' exceeded the 1s request deadline`

#### Scenario: a fast call is unaffected by the deadline

- **GIVEN** a remote that answers `tools/call` promptly, configured with an
  explicit `request_timeout_secs`
- **WHEN** the producer dispatches `mcp:call` for a tool
- **THEN** the call succeeds and the reply content reaches the Exchange
  unchanged

#### Scenario: the default applies when the option is absent

- **GIVEN** a remote configuration that omits `request_timeout_secs`
- **WHEN** the remote config is parsed and a client connects to the remote
- **THEN** the parsed effective deadline is 120 seconds and the connected
  adapter client reports `request_deadline()` of 120 seconds — the default
  reaches the adapter, not just the config struct

#### Scenario: zero is rejected at parse time naming the option

- **GIVEN** a remote configuration declaring `request_timeout_secs = 0`
- **WHEN** the remote config is parsed
- **THEN** parsing fails with an error naming the option:
  `request_timeout_secs must be at least 1 (got 0)`

#### Scenario: an empty value is rejected at parse time naming the option

- **GIVEN** a remote configuration declaring `request_timeout_secs: ""`
- **WHEN** the remote config is parsed
- **THEN** parsing fails with an error naming the option:
  `request_timeout_secs must be an integer number of seconds of at least 1`

#### Scenario: DNS resolution timeout names its bound

- **GIVEN** a hostname-based remote whose DNS resolution stalls
- **WHEN** the 5 s DNS resolution budget elapses
- **THEN** the connect error names the host and the 5 s DNS budget:
  `timed out resolving remote host '<host>' after 5s`

#### Scenario: TCP connect timeout names its bound

- **GIVEN** a remote whose TCP connect stalls past the 5 s connect budget
- **WHEN** the producer start runs `RmcpClient::connect` and the connect
  timeout surfaces through rmcp's transport error
- **THEN** the connect error names the remote and the 5 s TCP connect
  limit; other transport errors pass through unchanged rather than being
  mislabeled timeouts

### Requirement: Producer connect deadline bounds the discover handshake

The Producer role SHALL bound `RmcpClient::connect` with a configurable
connect deadline covering the discover lifecycle future (the TCP connect
rmcp's transport performs and the `server/discover` POST), started after
DNS pinning completes. The deadline SHALL be configured per remote as
`connect_timeout_secs` (whole seconds, minimum 1) and SHALL default to 15
seconds when the option is absent. On expiry `connect` SHALL fail with an
error naming the server, the discover handshake, and the bound; route
start SHALL NOT hang past it. The deadline SHALL be scoped to connect: it
SHALL NOT bound post-connect requests, which remain governed exclusively
by `request_timeout_secs`. The DNS-resolution and TCP-connect phase limits
stay unchanged at 5 s each and stay separate phase limits. DNS resolution
precedes the wrapper (its own unchanged 5 s budget, not covered by this
deadline). TCP connect is inner to the wrapper: its 5 s error surfaces
first only when the outer bound leaves more than 5 s of budget when the
connect starts (as the default 15 s does); an outer bound at or below 5 s
MAY fire first, producing the named connect error — the configured
contract, not a regression. The post-connect `request_timeout_secs`
option SHALL remain a separate option with unchanged behaviour.

#### Scenario: a stalled discover POST trips the connect deadline with the named error

- **GIVEN** a remote configured with `connect_timeout_secs = 1` that
  accepts the TCP connection and never answers the `server/discover` POST
- **WHEN** the producer runs `RmcpClient::connect` and the 1 s deadline
  expires (the test allows a generous scheduler-tolerance watchdog rather
  than asserting an exact duration)
- **THEN** connect fails with an error naming the server, the phase, and
  the bound that fired:
  `connect to remote '<server>' did not complete the discover handshake within 1s`
  — and no inner-budget text is present (the mock accepts promptly, so
  neither the 5 s DNS nor the 5 s TCP budget fired)

#### Scenario: a healthy connect is unaffected by the deadline

- **GIVEN** a remote that accepts the connection and answers
  `server/discover` promptly, configured with an explicit
  `connect_timeout_secs`
- **WHEN** the producer runs `RmcpClient::connect` and then dispatches a
  `tools/call`
- **THEN** connect succeeds and the call round-trips unchanged — the
  connect-deadline wrapper does not disturb a healthy handshake

#### Scenario: the connect bound does not become a global request timeout

- **GIVEN** a remote configured with `connect_timeout_secs = 1` and
  `request_timeout_secs = 30` whose `server/discover` answers promptly
  but whose `tools/call` answer is delayed past the connect bound
- **WHEN** the producer connects and dispatches the `tools/call`
- **THEN** connect succeeds and the call succeeds — a request that
  outlasts `connect_timeout_secs` is governed by `request_timeout_secs`
  alone, proving the connect deadline is not leaked into the HTTP client
  as a total request timeout

#### Scenario: the default applies when unconfigured

- **GIVEN** a remote configuration that omits `connect_timeout_secs`
- **WHEN** the remote config is parsed
- **THEN** the parsed effective value is 15 — the default reaches the
  connect path (the same code path the explicit value uses)

#### Scenario: zero is rejected at parse time naming the option

- **GIVEN** a remote configuration declaring `connect_timeout_secs = 0`
- **WHEN** the remote config is parsed
- **THEN** parsing fails with an error naming the option:
  `connect_timeout_secs must be at least 1 (got 0)`

#### Scenario: an empty value is rejected at parse time naming the option

- **GIVEN** a remote configuration declaring `connect_timeout_secs: ""`
- **WHEN** the remote config is parsed
- **THEN** parsing fails with an error naming the option:
  `connect_timeout_secs must be an integer number of seconds of at least 1`

#### Scenario: existing 5 s budgets and post-connect deadline are unchanged

- **GIVEN** the component after this change, with the default
  `connect_timeout_secs = 15` (more than 5 s of outer budget remaining
  when a TCP connect starts)
- **WHEN** a DNS resolution or a TCP connect stalls past 5 s, or a
  post-connect `tools/call` stalls past `request_timeout_secs`
- **THEN** the existing errors fire unchanged:
  `timed out resolving remote host '<host>' after 5s`,
  `connect to remote '<server>' exceeded the 5s TCP connect limit`,
  `tool call '<tool>' exceeded the <n>s request deadline`

### Requirement: MCP server error projection

The MCP server SHALL project every route failure to the client through the
ADR-0097 envelope contract, whether the failure arrives as a failed exchange
or as an error still carried by an `Ok` exchange: a business failure SHALL
produce an error result (`isError: true` for tools, error content for
resources) whose payload is exactly `{"error": <code>, "kind": <kind>}`; a
non-business failure SHALL produce the generic body
`{"error":"Internal Server Error"}` with the failure detail logged at the
adapter boundary. No client-visible MCP failure payload SHALL contain a URL,
a source path, or a Rust type name. The no-internals rule SHALL apply to
projected route and materialization failure bodies only — never to successful
route content, protocol metadata, or unrelated protocol errors. An exchange
whose error was handled and cleared SHALL remain a successful result. The
same projection SHALL apply to the tool path and the resource-read path. The
envelope SHALL be produced by the shared `camel-api` projection helper — no
component-local duplicate. Classification SHALL resolve a cleanup-context
carry (`CamelError::WithCleanup`) through its `primary()` before selecting the
projection: a carry whose primary is a business failure SHALL project to the
business envelope, a carry whose primary is not SHALL project to the generic
body, and the cleanup context SHALL NOT appear in the client-visible payload.

#### Scenario: business failure projects to the envelope

- **GIVEN** a tool route containing a `throw:` step with code `ORDER_NOT_FOUND`
  and kind `not-found`
- **WHEN** a host calls the tool
- **THEN** the result has `isError: true` and its content is exactly
  `{"error":"ORDER_NOT_FOUND","kind":"not-found"}` with no `message` or `data`
  field

#### Scenario: technical failure ships a generic body

- **GIVEN** a tool route backed by an HTTP endpoint whose request fails in a
  way whose reqwest error text contains the target URL
- **WHEN** a host calls the tool
- **THEN** the result has `isError: true` and its content is exactly
  `{"error":"Internal Server Error"}` — containing no `http://` substring, no
  `ssrf` text, and no Rust type name — and the adapter's WARN log line does
  carry the failure detail

#### Scenario: resource-read failure uses the same projection

- **GIVEN** a resource route whose read fails, once with a business error and
  once with a non-business error
- **WHEN** a host reads the resource
- **THEN** the returned content is the same envelope JSON for the business
  failure and the generic body for the non-business failure, with MIME type
  `application/json`, and no raw error string reaches the client

#### Scenario: body materialization failure ships a generic body

- **GIVEN** a tool route whose output body fails to materialize (oversize or
  unreadable stream)
- **WHEN** the bridge serializes the output
- **THEN** the tool result content is the generic body with `isError: true`
  and the failure detail appears only in the log

#### Scenario: carried exchange error projects through the same contract

- **GIVEN** a route that returns `Ok(exchange)` with `exchange.error` still
  set, once with a business error and once with a non-business error
- **WHEN** a host calls the tool (or reads the resource)
- **THEN** the result is projected exactly like the corresponding failed
  exchange, while an exchange whose error was handled and cleared remains a
  successful result

#### Scenario: cleanup-carry failure projects as its primary

- **GIVEN** a tool or resource route whose transacted block fails with a
  `CamelError::Business` wrapped in a cleanup-context carry
  (`CamelError::WithCleanup`)
- **WHEN** a host calls the tool or reads the resource
- **THEN** the tool result has `isError: true` (a resource returns error
  content) and its payload is exactly the business envelope for that
  `code`/`kind` — the same payload as the bare business failure, with no
  cleanup text, `message`, or `data` field; a carry whose primary is not a
  business failure ships the generic body instead

### Requirement: Argument schema violation redaction

The MCP server SHALL build schema-validation violations from the violation's
keyword (via jsonschema's `ValidationErrorKind::keyword()`) and a redacted
instance path only. The instance path SHALL NOT echo caller-supplied object
member names that are not declared by the schema — undeclared segments SHALL
render as a placeholder (`<prop>`); numeric array indices and schema-declared
property names SHALL pass through. The server SHALL cap the violation list at
25 entries and SHALL NOT include any argument text in the `ErrorData` of a
rejected `tools/call` — argument values therefore never reach rmcp's WARN
logging of handler errors.

#### Scenario: oversized argument value is redacted

- **GIVEN** a tool route whose input schema requires `id` to be a string of
  at most 10 characters
- **WHEN** a host calls the tool with a 1 MiB string in `id`
- **THEN** the rejection's `ErrorData` contains no portion of the argument
  value, and each violation names only the keyword and the redacted instance
  path

#### Scenario: caller-invented member names are not echoed

- **GIVEN** a tool route whose input schema declares `properties.id` and
  constrains additional members via `patternProperties`
- **WHEN** a host calls the tool with a payload containing a dynamically
  invented member name that violates the schema
- **THEN** the invented name appears neither in the serialized `ErrorData`
  nor in the WARN log, and the violation path shows the `<prop>` placeholder
  for that segment

#### Scenario: nested boolean subschema reports its keyword

- **GIVEN** a tool route whose input schema contains a nested `false`
  subschema (e.g. `{"properties": {"value": false}}`)
- **WHEN** a host calls the tool with a value at that position
- **THEN** the violation's keyword is the validator's kind keyword
  (`falseSchema`), not a schema-path segment, and no argument text is present

#### Scenario: violation list is capped

- **GIVEN** a tool route whose input schema can produce more than 25 violations
  for one payload
- **WHEN** a host calls the tool with such a payload
- **THEN** the rejection's violation list contains at most 25 entries

### Requirement: MCP catalog visibility follows caller authentication

The MCP server SHALL filter every `tools/list` and `resources/list` reply by
the caller's authentication. The filter SHALL use the same per-route kernel
authentication path the server uses to admit `tools/call` and
`resources/read`: the route's compiled security plan, credential extraction
from the normalized inbound headers, and `kernel_authenticate`. A list path
SHALL NOT read scopes or roles itself, and no second interpretation of the
route's security policy SHALL exist. This discovery rule is separate from the
route-dispatch authentication rule and SHALL NOT reinstate the bind-presence
gate superseded by ADR-0061.

The server SHALL determine readiness and access classification from the
catalog snapshot. An entry registered without a plan is public by
construction. Removal of a plan after the snapshot SHALL NOT change the
captured classification.

A ready entry with no registered security plan, or with a `Public` access
mode, SHALL be listed to every caller. A ready entry whose plan is not
`Public` SHALL be listed only when the request's credential authenticates
against that entry's own plan. When the plan carries an authorization policy,
the entry SHALL be listed only when that same policy grants the authenticated
principal **and** the policy declares itself independent of request content
(`SecurityPolicy::is_request_independent`); the default declaration SHALL be
`false`. A denial, an evaluation error, or a policy that is not
request-independent SHALL omit the entry (fail closed). `RolePolicy` and
`ScopePolicy` SHALL declare request independence; permission, WASM, `Ref`,
and custom policies SHALL remain hidden from discovery until their author
declares otherwise.

An unauthenticated caller on a policy-protected bind SHALL therefore see only
public entries, or an empty list when none is public. A bind with no
registered plans SHALL list every ready entry regardless of credentials.
Filtering SHALL NOT alter readiness gating, cache metadata, or the shape of a
listed entry. Omission from a list SHALL NOT weaken dispatch: `tools/call`
and `resources/read` keep their existing kernel denial and authorization
behavior, and on a request those checks deny, the route SHALL NOT run.

#### Scenario: unauthenticated list shows only public tools

- **GIVEN** a bind whose catalog contains a tool whose route plan is `Public`
  and a tool whose route plan requires authentication, with no credential on
  the request
- **WHEN** a host issues `tools/list`
- **THEN** the result contains the public tool and does not contain the
  protected tool

#### Scenario: scoped tool is hidden from an authenticated caller without the scope

- **GIVEN** a tool whose route plan authorizes a required scope, and a caller
  whose valid credential lacks that scope
- **WHEN** the host issues `tools/list`
- **THEN** the result does not contain the scoped tool

#### Scenario: authorized caller sees the scoped tool

- **GIVEN** a tool whose route plan authorizes a required scope, and a caller
  whose valid credential carries that scope
- **WHEN** the host issues `tools/list`
- **THEN** the result contains the scoped tool

#### Scenario: content-dependent policy is hidden even from an authorized caller

- **GIVEN** a tool whose route plan carries a policy that grants on an empty
  Exchange but denies real dispatch content, and a caller whose credential is
  valid
- **WHEN** the host issues `tools/list`
- **THEN** the result does not contain the tool, and a later `tools/call`
  reaches the unchanged dispatch denial path

#### Scenario: policy-less bind lists everything

- **GIVEN** a bind with no registered route security plans
- **WHEN** a caller with no credential issues `tools/list`
- **THEN** every ready tool is listed, and the same result holds when a
  credential is sent

#### Scenario: list omission does not weaken call denial

- **GIVEN** a protected tool that `tools/list` omitted for an unauthenticated
  caller
- **WHEN** the same caller issues `tools/call` for that tool with schema-valid
  arguments
- **THEN** the call returns the existing kernel denial and the tool's route
  receives no invocation

#### Scenario: resources/list applies the same filter

- **GIVEN** a bind whose catalog contains a public resource and a resource
  whose route plan requires authentication, with no credential on the request
- **WHEN** a host issues `resources/list`
- **THEN** the result contains the public resource and does not contain the
  protected resource

#### Scenario: authorized caller sees the scoped resource

- **GIVEN** a resource whose route plan authorizes a required scope, and a
  caller whose valid credential carries that scope
- **WHEN** the host issues `resources/list`
- **THEN** the result contains the resource; without the scope it does not

#### Scenario: policy-less bind lists every resource

- **GIVEN** a bind with no registered route security plans
- **WHEN** a caller with no credential issues `resources/list`
- **THEN** every ready resource is listed

#### Scenario: resource list omission does not weaken read denial

- **GIVEN** a protected resource that `resources/list` omitted for an
  unauthenticated caller
- **WHEN** the same caller issues `resources/read` for it
- **THEN** the read returns the existing kernel denial and the resource route
  receives no read

### Requirement: MCP Skills extension is an opt-in server capability

The MCP server SHALL accept an optional `skills_root` directory on
`McpServerConfig`. When the field is absent, the server SHALL NOT load skills,
SHALL NOT advertise the extension, and SHALL answer `skills/list` and
`skills/get` as unsupported methods. When the field is present, the listener
SHALL load the skills catalog at spawn, before binding. A missing root, a root
that is not a directory, an unreadable file, or an invalid skill SHALL stop the
start with a typed `McpError` and SHALL NOT bind a listener or serve a partial
catalog. Two named servers that share a bind SHALL declare the same
`skills_root` or the later start SHALL fail with a named conflict.

A skill SHALL be a direct child directory of the root that contains `SKILL.md`.
Other direct children SHALL be ignored.

#### Scenario: no skills root leaves the extension off

- **GIVEN** a started MCP server whose configuration declares no `skills_root`
- **WHEN** a host issues `server/discover`
- **THEN** the capabilities carry Tools and Resources and no
  `io.modelcontextprotocol/skills` extension entry
- **AND** `skills/list` answers method not found

#### Scenario: a skills root advertises the extension

- **GIVEN** a server configuration with a `skills_root` directory
- **WHEN** a host issues `server/discover`
- **THEN** the capabilities carry Resources and
  `extensions["io.modelcontextprotocol/skills"]` with `directoryRead` set to
  `false`

#### Scenario: an invalid root fails listener start

- **GIVEN** a server configuration whose `skills_root` is missing or is not a
  directory
- **WHEN** the consumer starts
- **THEN** start fails with a typed `McpError` naming the root
- **AND** no listener is bound

#### Scenario: a conflicting root on a shared bind is rejected

- **GIVEN** a live listener on a bind with one `skills_root`
- **WHEN** a second named server starts on the same bind with a different
  `skills_root`
- **THEN** the second start fails with a named conflict
- **AND** the first listener keeps serving its own catalog

### Requirement: MCP Skills manifest is complete and immutable

`SKILL.md` SHALL begin with YAML frontmatter that carries string `name` and
`description` fields. The name SHALL be 1 to 64 characters of `[a-z0-9-]`, with
no leading or trailing hyphen and no double hyphen. The description SHALL be 1
to 1024 characters. The skill directory name SHALL equal `name`. A frontmatter
value that cannot render faithfully as JSON SHALL fail the load.

For each served skill, the server SHALL publish a complete manifest of every
regular file under the skill directory. Duplicate frontmatter keys SHALL fail
the load. Each manifest entry SHALL carry the resource URI, the `sha256:`
digest of the bytes the server will return, and the raw byte size. The entry
SHALL also identify the skill's `SKILL.md` URI and its
YAML frontmatter, with every frontmatter field preserved. URIs SHALL follow
`skill://<skill-directory>/<relative-path>` with percent-encoded path segments.
Manifests and skill order SHALL be deterministic. Each skill entry SHALL be
atomic: a paginated `skills/list` SHALL NOT split one skill's manifest across
pages. A skill with more than 512 files or more than 16,777,216 total bytes
SHALL fail the load.

#### Scenario: manifest lists every file with digest and size

- **GIVEN** a skill directory with `SKILL.md` and a supporting file
  `references/checklist.md`
- **WHEN** a host issues `skills/list`
- **THEN** the entry lists both URIs, each with a `sha256:` digest and byte size
  that match the served bytes

#### Scenario: frontmatter is returned unchanged

- **GIVEN** a `SKILL.md` whose frontmatter carries `name`, `description`, and an
  extra field
- **WHEN** a host issues `skills/list`
- **THEN** the entry carries all three fields with their declared values
- **AND** the entry URI names the skill's `SKILL.md`

#### Scenario: an invalid skill fails listener start

- **GIVEN** a `SKILL.md` without frontmatter, without `name` or `description`, a
  name that breaks the naming rule, a directory name that differs from `name`,
  duplicate frontmatter keys, a frontmatter value that cannot render as JSON
  (for example `.inf`), or a skill that exceeds the file or byte limit
- **WHEN** the consumer starts
- **THEN** start fails with a typed `McpError` naming the offending skill
- **AND** no listener is bound

### Requirement: MCP Skills listing and retrieval methods

The server SHALL implement `skills/list` and `skills/get` as MCP requests.
`skills/list` SHALL accept an optional `cursor` and SHALL return
`resultType: "complete"`, the `skills` array, `ttlMs`, `cacheScope`, and a
`nextCursor` when another page exists. A skill is never split across pages.
`skills/get` SHALL accept a skill URI and SHALL return `resultType: "complete"`,
`skill` with the same shape as the list entry, `ttlMs`, and `cacheScope`. The
server SHALL emit `ttlMs: 0` and `cacheScope: "private"` on both methods. A
malformed cursor, an out-of-range cursor, or an unknown skill URI SHALL answer
JSON-RPC `-32602` (Invalid params).

#### Scenario: list carries the required result shape and cache metadata

- **GIVEN** a started server with two skills
- **WHEN** a host issues `skills/list`
- **THEN** the result carries `resultType: "complete"`, two complete skill
  entries, `ttlMs: 0`, and `cacheScope: "private"`

#### Scenario: get by URI matches the list entry

- **GIVEN** a skill entry returned by `skills/list`
- **WHEN** a host issues `skills/get` for that entry's URI
- **THEN** `result.skill` equals the list entry
- **AND** the result carries `resultType: "complete"`, `ttlMs: 0`, and
  `cacheScope: "private"`

#### Scenario: pagination returns every skill exactly once

- **GIVEN** more skills than one page holds
- **WHEN** a host follows `nextCursor` until it is absent
- **THEN** every skill appears exactly once across the pages
- **AND** every entry is complete on the page that carries it

#### Scenario: bad cursor and unknown skill URI are invalid params

- **GIVEN** a started server with a skill root
- **WHEN** a host issues `skills/list` with a malformed or out-of-range cursor,
  or `skills/get` for a URI the server does not serve
- **THEN** the server answers JSON-RPC `-32602`

### Requirement: MCP Skills file reads and path safety

Skill files SHALL be served read-only through `resources/read`. The server
SHALL return the stored bytes, a MIME type derived from the file extension, and
`ttlMs: 0` plus `cacheScope: "private"`. The server SHALL canonicalize every
loaded path against the canonical skills root and SHALL require the canonical
target to be a regular file. A symlink or path whose canonical target lies
outside the root SHALL be rejected with a typed `McpError` and SHALL never be
served. A request URI that contains a `..` path segment, raw or percent-encoded,
SHALL answer JSON-RPC `-32602` and SHALL never reach the filesystem. An unknown
skill file URI SHALL answer `-32602`. `resources/list` SHALL NOT add skill files
to the resource catalog.

#### Scenario: skill files are served through resources/read

- **GIVEN** a started server with a skill root
- **WHEN** a host reads the skill's `SKILL.md` and supporting file URIs
- **THEN** each reply carries the file bytes, `text/markdown` for Markdown
  files, `ttlMs: 0`, and `cacheScope: "private"`

#### Scenario: an escaping symlink is rejected at load

- **GIVEN** a skill directory that contains a symlink whose canonical target is
  outside the skills root
- **WHEN** the consumer starts
- **THEN** start fails with `McpError::SkillPathEscape`
- **AND** no listener is bound

#### Scenario: a dot-dot request URI is rejected

- **GIVEN** a started server with a skill root
- **WHEN** a host issues `resources/read` for a URI with a raw or
  percent-encoded `..` segment that points outside the root
- **THEN** the server answers `-32602` and no file outside the root is returned

#### Scenario: unknown skill file and resource listing stay closed

- **GIVEN** a started server with a skill root and no route-registered resource
- **WHEN** a host reads an unknown `skill://` URI and issues `resources/list`
- **THEN** the read answers `-32602`
- **AND** the list does not carry the skill files

### Requirement: MCP Skills catalog follows caller authentication

The server SHALL apply the same kernel catalog rule to skills that it applies to
`tools/list`: the route plans registered on the bind, credential extraction from
the normalized inbound headers, and `kernel_authenticate`. The bind SHALL record
whether it has ever committed a non-`Public` plan for the process lifetime,
across listener respawns. Until that first commitment, skills SHALL be public.
After it, skills SHALL be listed only when the request's credential is admitted
by at least one live non-`Public` plan, including the request-independent
authorization rule; if no live protected plan remains, the catalog SHALL stay
hidden. A stopped protected route SHALL NOT make the catalog public again. A
hidden skill SHALL be omitted from `skills/list`, and `skills/get` and
`resources/read` SHALL answer `-32602` with the same message as an unknown
skill. A denial, a missing provider snapshot, or an evaluation error SHALL hide
the catalog (fail closed).

#### Scenario: policy-less bind lists every skill

- **GIVEN** a bind that has never committed a non-Public route plan
- **WHEN** a caller with no credential issues `skills/list`
- **THEN** every loaded skill is listed

#### Scenario: unauthenticated caller sees no skills on a protected bind

- **GIVEN** a bind with a non-Public plan and no credential on the request
- **WHEN** the caller issues `skills/list`
- **THEN** the result carries an empty skills array
- **AND** `skills/get` and `resources/read` for a loaded skill answer `-32602`

#### Scenario: authenticated caller sees the catalog

- **GIVEN** a bind whose non-Public plan admits a valid credential
- **WHEN** the caller sends that credential with `skills/list`
- **THEN** every loaded skill is listed

#### Scenario: a stopped protected route does not reopen the catalog

- **GIVEN** a bind that registered a non-Public plan and later lost it with the
  route's stop
- **WHEN** a caller with no credential issues `skills/list`
- **THEN** the result stays empty

### Requirement: Server dispatch timeout bounds and cancels each route dispatch

The MCP server role SHALL bound one route dispatch — a `tools/call` or
`resources/read` sent to its route and the await of its one-shot reply —
by a configurable server dispatch timeout, and SHALL cancel the route
exchange when the bound expires.

The server config SHALL accept `dispatch_timeout_secs`: an integer number
of whole seconds, minimum 1, default 10. The TOML surface is consistent
with the existing server keys. The rationale for the default: 10 seconds
matches the repository's consumer-side await-bound order of magnitude
(the `camel-mqtt` consumer joins its event-loop task with a 10-second
timeout at stop), and
it is deliberately shorter than the `direct:` default dispatch timeout
(30 seconds) because an MCP host polls a tool with its own client-side
timeout and expects a prompt structured answer; a route slower than the
bound is cancelled at its next step boundary instead of answering into a
dropped reply channel.

When the bound expires the server SHALL cancel the route exchange — the
per-dispatch cancellation contract a `direct:` caller timeout follows: the
in-flight step finishes, later steps do not run. A dropped reply alone is
not enough: the route MUST NOT keep working after the caller gave up. The
trigger is the adapter dropping its reply receiver: the bridge cancels
whenever that happens, and the bound expiring is the case this change
wires. A client disconnect alone does not drop the receiver (rmcp 3.9.0
lets an in-flight request handler finish), so a disconnected client's
dispatch is cancelled when the bound expires, not at the disconnect.
Cancellation rides the exchange's existing dispatch-cancellation marker
(`CamelDispatchCancel`); the server introduces no second cancellation
mechanism. The base contract's shutdown rule is unchanged: once the route's
consumer-lifetime token is cancelled, a dropped wait is shutdown-driven and
the ADR-0043 drain grace governs the exchange.

The client SHALL receive the existing structured timeout error (an
`internal_error` naming the route and the dispatch timeout). No new error
code is introduced. A route answering inside the bound SHALL be unaffected:
the reply disarms the cancellation marker and the exchange completes
normally.

#### Scenario: dispatch timeout defaults to ten seconds

- **GIVEN** a server configuration that omits `dispatch_timeout_secs`
- **WHEN** the config deserializes
- **THEN** `dispatch_timeout_secs` is `10`

#### Scenario: dispatch timeout rejects zero and negative

- **GIVEN** a server configuration declaring `dispatch_timeout_secs = 0`
- **WHEN** the config deserializes
- **THEN** the error names `dispatch_timeout_secs` with
  `dispatch_timeout_secs must be at least 1 (got 0)`
- **GIVEN** a server configuration declaring `dispatch_timeout_secs = -1`
- **WHEN** the config deserializes
- **THEN** the error names `dispatch_timeout_secs` with
  `dispatch_timeout_secs must be an integer number of seconds of at least 1`

#### Scenario: expired dispatch cancels the route exchange

- **GIVEN** a server with `dispatch_timeout_secs = 1` whose tool route
  keeps the dispatched exchange busy longer than the bound while a test
  holds a clone of the dispatch-cancellation token taken from the
  dispatched exchange's envelope
- **WHEN** the bound expires and the client receives the timeout error
- **THEN** the dispatch-cancellation token cloned from the dispatched
  exchange's envelope is cancelled

#### Scenario: expired resource dispatch cancels the route exchange

- **GIVEN** a server with `dispatch_timeout_secs = 1` whose resource route
  keeps the dispatched exchange busy longer than the bound while a test
  holds a clone of the dispatch-cancellation token taken from the
  dispatched exchange's envelope
- **WHEN** the bound expires and the client receives the timeout error
  naming the resource
- **THEN** the dispatch-cancellation token cloned from the dispatched
  exchange's envelope is cancelled

#### Scenario: expired dispatch does not run later steps

- **GIVEN** a server with `dispatch_timeout_secs = 1` whose tool route
  runs a real two-step route: a first step gated on a test signal, and a
  counting second step
- **WHEN** the bound expires, the client receives the timeout error, and
  the test then releases the gated first step
- **THEN** the counting second step never ran and the client received the
  timeout error

#### Scenario: route answering inside the bound is unchanged

- **GIVEN** a server with `dispatch_timeout_secs = 5` whose tool route
  answers within the bound
- **WHEN** the client calls the tool
- **THEN** the client receives the route's answer, and the
  dispatch-cancellation token cloned from the dispatched exchange is not
  cancelled after the reply

#### Scenario: dispatch timeout is read from config

- **GIVEN** a server with `dispatch_timeout_secs = 1` whose tool route
  keeps the envelope and never replies
- **WHEN** the client calls the tool
- **THEN** the client receives the timeout error within a `timeout_wait`
  bound below 10 seconds — the configured value, not the 10-second
  default, drove the expiry

#### Scenario: conflicting dispatch timeout on a shared bind is rejected

- **GIVEN** a listener exists for a bind whose config declares
  `dispatch_timeout_secs = 5`
- **WHEN** a second server config targeting the same bind declares
  `dispatch_timeout_secs = 10`
- **THEN** the registration is rejected with
  `conflicting bind '<bind>': dispatch_timeout_secs differs from the existing shared listener`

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

### Requirement: MCP Tasks extension is an opt-in server capability

The MCP server SHALL accept an optional `tasks` block on `McpServerConfig`
carrying a non-empty `tools` allowlist, optional `ttl_ms` (default 300000,
minimum 1), optional `poll_interval_ms` (default 1000, minimum 1), and
optional `max_live_tasks` (default 64, minimum 1). When the block is absent,
the server SHALL NOT advertise the extension, SHALL answer `tasks/get`,
`tasks/update`, and `tasks/cancel` as unsupported methods, and SHALL serve
every `tools/call` synchronously exactly as before. When the block is
present, the server SHALL advertise
`extensions["io.modelcontextprotocol/tasks"]` with an empty settings object
in its `server/discover` capabilities. The server SHALL create a task only
for a `tools/call` naming an allowlisted tool whose caller declared the
extension in the request's per-request capabilities; the server SHALL return
error `-32021` (Missing Required Client Capability) to a non-declaring client
that invokes any `tasks/*` method. When the count of non-terminal tasks has
reached `max_live_tasks`, the server SHALL NOT create a task and SHALL serve
the call synchronously. The cap check and task creation SHALL be atomic, so
that concurrent calls never push the count past the cap. An allowlisted call
whose route bridge is unavailable SHALL be answered synchronously exactly as
today, and SHALL NOT create a task. The server SHALL NOT create a task for a hidden or
unauthorized tool: authentication and authorization gates run before task
creation and a denial is answered exactly as the synchronous path answers
it. The server SHALL NOT create tasks for `resources/read` or any
non-`tools/call` request.

#### Scenario: tasks extension is absent without config

- **GIVEN** a started MCP server whose configuration declares no `tasks`
  block
- **WHEN** a host issues `server/discover` and then `tasks/get` for any task
  id
- **THEN** the capabilities carry Tools and Resources and no
  `io.modelcontextprotocol/tasks` extension entry
- **AND** `tasks/get` answers method not found
- **AND** a `tools/call` to a registered tool returns the final
  `CallToolResult` directly (no `resultType: "task"` handle)

#### Scenario: tasks config advertises the extension

- **GIVEN** a server configuration with a `tasks` block allowlisting one
  registered tool
- **WHEN** a host issues `server/discover`
- **THEN** the capabilities carry
  `extensions["io.modelcontextprotocol/tasks"]` with an empty settings object

#### Scenario: a task is created only for an allowlisted declared call

- **GIVEN** a listener with the `tasks` block allowlisting tool `slow-export`
  but not tool `quick-add`
- **WHEN** a caller that declared the tasks extension calls `slow-export`,
  then calls `quick-add`
- **THEN** the `slow-export` reply is a `CreateTaskResult` with
  `resultType: "task"` and a fresh task id
- **AND** the `quick-add` reply is the final `CallToolResult` with no task id

#### Scenario: a non-declaring caller cannot reach the task surface

- **GIVEN** a listener with the `tasks` block configured
- **WHEN** a caller that did not declare the tasks extension sends
  `tasks/get`, `tasks/update`, or `tasks/cancel`
- **THEN** each request is answered with error code `-32021`

#### Scenario: cap saturation falls back to synchronous execution

- **GIVEN** a listener whose `tasks` block allows one live task and whose one
  in-flight task is still working
- **WHEN** a declaring caller calls the allowlisted tool again
- **THEN** the second call is answered synchronously with the final
  `CallToolResult` and no task id

#### Scenario: a hidden or unauthorized tool never creates a task

- **GIVEN** a listener with the `tasks` block allowlisting a tool whose route
  plan the caller cannot authenticate against
- **WHEN** the caller sends a declaring `tools/call` for that tool
- **THEN** the reply is the denial the synchronous path produces
- **AND** no task exists

#### Scenario: resource reads never create tasks

- **GIVEN** a listener with the `tasks` block configured and a registered
  resource
- **WHEN** a declaring caller sends `resources/read` for that resource
- **THEN** the reply is the resource content with no task id

### Requirement: MCP Tasks lifecycle over the wire

The server SHALL answer `tasks/get` for a known task with the task's current
detailed state: `working` with no payload fields while the dispatch runs,
`completed` with the `result` field carrying what the original
`tools/call` would have returned (including tool results with `isError`
true), `failed` only for protocol-level faults with a JSON-RPC error object
whose message is redacted per ADR-0097, and `cancelled` after a honored
cancellation. A `tasks/get` issued right after a `CreateTaskResult` SHALL
resolve for the returned id (durable creation), and the `tasks/get` and
`tasks/update` results SHALL carry `resultType: "complete"`. The server
SHALL stamp each task with an unguessable id, the
creation-time TTL from `ttl_ms`, and the suggested `poll_interval_ms`. The
server SHALL answer error `-32602` for an unknown task id on `tasks/get`,
and SHOULD answer the same on `tasks/update` and `tasks/cancel`. The server
SHALL answer `tasks/update` for a known task with an empty
acknowledgement (no outstanding input requests exist on this surface). The
server SHALL answer `tasks/cancel` for a known task with an empty
acknowledgement and settle the task `cancelled` once the runner releases the
dispatch, unless the dispatch already reached a terminal state, which is
then kept; `tasks/cancel` on an already-terminal task SHALL acknowledge
empty and leave the status unchanged. After the TTL elapses the server SHALL
mark an unfinished task `failed` with error code `-32603` and a generic
message, and after its retention window — one further `ttl_ms` after the
terminal transition, applied to every terminal task — SHALL discard the task
so `tasks/get` answers `-32602`.

#### Scenario: long-running dispatch reports working then completed

- **GIVEN** a registered allowlisted tool whose route replies only when the
  test releases it
- **WHEN** a declaring caller calls the tool, then polls `tasks/get` before
  and after releasing the route
- **THEN** the create reply is a task handle with status `working`
- **AND** the first poll reports status `working` with no `result` field
- **AND** the second poll reports status `completed` with the route's tool
  result in the `result` field

#### Scenario: a tool-level error completes the task

- **GIVEN** a registered allowlisted tool whose route replies with a
  projected failure (`isError` true)
- **WHEN** a declaring caller calls the tool and polls `tasks/get` after the
  route replies
- **THEN** the task reports status `completed`
- **AND** the `result` field carries the failure content with `isError` true

#### Scenario: a protocol fault fails the task

- **GIVEN** a registered allowlisted tool whose route drops its reply channel
  without answering
- **WHEN** a declaring caller calls the tool and polls `tasks/get` after the
  abandonment
- **THEN** the task reports status `failed`
- **AND** the `error` field carries code `-32603` with a generic message

#### Scenario: unknown task id is invalid params

- **GIVEN** a listener with the `tasks` block configured
- **WHEN** a declaring caller sends `tasks/get` with a never-issued task id
- **THEN** the reply is error code `-32602`

#### Scenario: cancel settles the task cancelled

- **GIVEN** an in-flight task whose route has not replied
- **WHEN** the owning caller sends `tasks/cancel` and then polls `tasks/get`
- **THEN** the cancel acknowledgement is empty
- **AND** the poll reports status `cancelled`

#### Scenario: task expires after the TTL

- **GIVEN** a listener whose `tasks` block sets a minimal `ttl_ms` and an
  allowlisted tool whose route never replies
- **WHEN** a declaring caller creates a task, waits past the TTL, and polls
  `tasks/get` before and after the retention window
- **THEN** the first post-TTL poll reports status `failed`
- **AND** the `error` field carries code `-32603`
- **AND** the route's reply channel is closed (TTL expiry released the
  dispatch through the same reply-receiver seam)
- **AND** the second poll answers error code `-32602`

### Requirement: MCP Tasks cancellation cancels the underlying dispatch

The server SHALL implement `tasks/cancel` by releasing the task's reply
receiver so the tool bridge abandons its in-flight `send_and_wait` future,
which cancels the dispatch's existing cancel token and stops the route at
its next step boundary. TTL expiry SHALL release the dispatch through the
same reply-receiver seam. The server dispatch timeout SHALL NOT bound a
task-mode dispatch — the task TTL replaces it — while the synchronous
fallback (gate off, non-allowlisted tool, undeclaring caller, or cap
saturation) keeps the dispatch timeout. The server SHALL NOT introduce a
second cancellation
mechanism, SHALL NOT use the `notifications/cancelled` notification for task
cancellation, and SHALL NOT push task notifications on this surface.

#### Scenario: cancel abandons the underlying dispatch

- **GIVEN** an in-flight task whose route holds the invocation without
  replying
- **WHEN** the owning caller sends `tasks/cancel`
- **THEN** the acknowledgement is empty
- **AND** the route's reply channel is closed (the dispatch was abandoned)
- **AND** the task settles `cancelled`

### Requirement: MCP Tasks follow caller authentication

The server SHALL bind each task to its creating caller: the route plan id and
the authenticated principal (none for a public route) recorded at creation.
For `tasks/get`, `tasks/update`, and `tasks/cancel`, the server SHALL
re-authenticate the caller against the recorded route plan and SHALL only
answer when the caller's authentication outcome matches the recorded one —
equality of the principal identity the kernel returns, with a public route
matching only a public outcome. If the recorded route plan no longer
resolves, the server SHALL answer `-32602` (fail closed). Any other caller
— including an unauthenticated one on a protected plan and a caller
authenticated as a different principal — SHALL receive the unknown-task
`-32602` error, indistinguishable from a nonexistent task id.

#### Scenario: task creation follows catalog authentication

- **GIVEN** a listener with the `tasks` block allowlisting a tool visible
  only to authenticated callers
- **WHEN** a caller whose credentials the route plan grants sends a declaring
  `tools/call`
- **THEN** the reply is a `CreateTaskResult`
- **AND** the same call without credentials receives the denial and creates
  no task

#### Scenario: a foreign caller cannot read or cancel a task

- **GIVEN** a task created by an authenticated caller on a protected route
- **WHEN** a different caller without valid credentials sends `tasks/get` and
  `tasks/cancel` for that task id
- **THEN** both requests answer error code `-32602`
- **AND** a caller authenticated as a different principal also receives
  `-32602`
- **AND** the task stays readable by its owner

