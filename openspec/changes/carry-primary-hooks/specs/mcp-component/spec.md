## MODIFIED Requirements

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
