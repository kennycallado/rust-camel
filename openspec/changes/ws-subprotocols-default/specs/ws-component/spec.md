## ADDED Requirements

### Requirement: subprotocols URI option is optional

The `subprotocols` URI option SHALL be declared optional in the ws/wss
component's `ComponentMetadata` (no `required` flag, empty-string default),
so a `ws://`/`wss://` URI without the parameter raises no
missing-required-option lint finding. Parsing SHALL keep the runtime
behavior: absent parameter → empty subprotocol list; present parameter →
comma-split, whitespace-trimmed list with empty segments filtered.

#### Scenario: plain ws URI lints without missing-required-option

- **GIVEN** the lint catalog built from ws component metadata
- **WHEN** a route endpoint URI is `ws://localhost:8080/path` with no `subprotocols` parameter
- **THEN** URI-known linting raises no missing-required-option finding for `subprotocols`

#### Scenario: absent option parses to an empty list

- **GIVEN** a URI `ws://localhost:8080/path` with no `subprotocols` parameter
- **WHEN** the endpoint config is parsed from the URI
- **THEN** the parsed subprotocol list is empty

#### Scenario: present option parses to the split list

- **GIVEN** a URI with `subprotocols=json,,protobuf,`
- **WHEN** the endpoint config is parsed from the URI
- **THEN** the parsed subprotocol list is `["json", "protobuf"]` (empty segments filtered)
