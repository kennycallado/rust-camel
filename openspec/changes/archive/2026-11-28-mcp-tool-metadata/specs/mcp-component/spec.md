## MODIFIED Requirements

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
