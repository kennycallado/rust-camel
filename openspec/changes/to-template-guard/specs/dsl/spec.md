## ADDED Requirements

### Requirement: Route-document destination URIs reject runtime template tokens

The route-document loaders (YAML, JSON, canonical JSON, and materialized route
templates) SHALL reject, at load time and fail-closed, a static destination URI
whose **URI location** — the text before the first `?` of the URI, if any —
carries a runtime-namespace template token. Query-parameter values are not
guarded: components own their per-exchange parameter evaluation (e.g. the file
component's `fileName`). The guarded steps are the static-destination set of
each document format, including nested step positions: `to`, `wire_tap`,
`enrich`, `poll_enrich`, the `on_miss` sub-pipeline of `cache`, and the
route-level `circuit_breaker.fallback` steps, in the declarative formats;
`to` and `wire_tap` in the canonical JSON format. A rejected token is:

- a `${…}` token (slot content trimmed of surrounding whitespace) whose
  namespace is `header`, `body`, `exchangeProperty`, `property` (the `property`
  alias resolves exchange properties in the simple dialect and is reported with
  the same class name), or `exception` (including `exception.message`,
  `exception.kind`, `exception.code`, `exception.business_kind`,
  `exception.data.*`), whether the namespace appears alone (`${body}`) or
  scoped (`${header.id}`); an unterminated `${namespace…` (no closing `}`) is
  classified the same way, to the end of the URI location;
- a mustache-style placeholder token `{{…}}` anywhere in the URI.

`${env:NAME}` and `${arg:NAME}` SHALL remain legal in a static destination URI:
they are load-time namespaces resolved by env interpolation before this check
(including the escaped literal forms `$${env:X}` and `$${arg:X}`). A URI whose
text merely contains `$` or a single `{` SHALL remain legal — the guard
classifies namespaces and placeholder pairs, it is not a substring ban. The
`routing_slip` and `recipient_list` steps SHALL remain legal with template
expressions in their own fields: they are the supported alternatives. The
error SHALL name the offending URI, the offending token, its token class, and
both supported alternatives (`routing_slip` for a single computed destination,
`recipient_list` for fan-out), with a per-step qualifier for the non-send
steps (`wire_tap` is a side send, `enrich`/`poll_enrich` merge the reply).

#### Scenario: header namespace in the to URI location is rejected

- **GIVEN** three route documents: one with
  `- to: "http://pbx/x/${header.id}"`, one with the whitespace form
  `- to: "http://pbx/x/${ header.id }"`, and one with the unterminated form
  `- to: "http://pbx/x/${header.id"`
- **WHEN** each route loads
- **THEN** each load fails naming the URI, the token, the `header` namespace
  class, and the alternatives `routing_slip` and `recipient_list`

#### Scenario: body namespace in the to URI location is rejected

- **GIVEN** a route document with `- to: "seda:x/${body}"`
- **WHEN** the route loads
- **THEN** loading fails naming the `body` namespace class and the alternatives

#### Scenario: exchangeProperty namespace in the to URI location is rejected

- **GIVEN** a route document with `- to: "kafka:orders/${exchangeProperty.key}"`
- **WHEN** the route loads
- **THEN** loading fails naming the `exchangeProperty` namespace class and the
  alternatives

#### Scenario: property alias is rejected with the exchangeProperty class name

- **GIVEN** a route document with `- to: "kafka:orders/${property.key}"`
- **WHEN** the route loads
- **THEN** loading fails naming the token `${property.key}` with class
  `exchangeProperty` and the alternatives

#### Scenario: exception namespace in the to URI location is rejected

- **GIVEN** a route document with `- to: "kafka:dlq/${exception.message}"`
- **WHEN** the route loads
- **THEN** loading fails naming the `exception` namespace class and the
  alternatives

#### Scenario: mustache placeholder anywhere in the URI is rejected

- **GIVEN** a route document with `- to: "http://pbx/x/{{id}}"` outside a route
  template
- **WHEN** the route loads
- **THEN** loading fails naming the mustache placeholder token class
  (`mustache placeholder`) and the alternatives

#### Scenario: env namespace in to stays legal

- **GIVEN** a route document with `- to: "http://host:${env:PORT}/x"` and an
  injected env lookup that resolves `PORT`
- **WHEN** the route loads through the injected-lookup seam
- **THEN** the route loads

#### Scenario: arg namespace in to stays legal on the job path

- **GIVEN** a route document with `- to: "seda:x/${arg:NAME}"` and an arg
  lookup that resolves `NAME`, as the camel-cli job path substitutes
- **WHEN** the document interpolates with the arg lookup and then loads
- **THEN** the route loads

#### Scenario: escaped load-time namespaces stay legal

- **GIVEN** a route document with `- to: "seda:x/$${env:VAR}/$${arg:NAME}"`
- **WHEN** the route loads
- **THEN** the route loads with the literal `${env:VAR}` / `${arg:NAME}` text

#### Scenario: plain URI with bare dollar or single brace stays legal

- **GIVEN** a route document with `- to: "direct:a$b{c}"` and, in a second
  document, `- to: "seda:{single}"`
- **WHEN** each route loads
- **THEN** both routes load

#### Scenario: template token in a query-parameter value stays legal

- **GIVEN** a route document with
  `- to: "file:/tmp/out?fileName=${header.id}.txt"` (the file component
  evaluates `fileName` per exchange)
- **WHEN** the route loads
- **THEN** the route loads

#### Scenario: routing_slip keeps its template expression

- **GIVEN** a route document with
  `- routing_slip: { simple: "http://pbx/api/calls/${header.callId}" }`
- **WHEN** the route loads
- **THEN** the route loads

#### Scenario: recipient_list keeps its template expression

- **GIVEN** a route document with
  `- recipient_list: { simple: "seda:${header.queue}" }`
- **WHEN** the route loads
- **THEN** the route loads

#### Scenario: templated URI is rejected on the other declarative destination steps

- **GIVEN** three route documents whose `wire_tap`, `enrich`, and `poll_enrich`
  step URIs each carry `${header.id}` in the URI location
- **WHEN** each document loads
- **THEN** each load fails with the same token-class message naming the
  alternatives, with the per-step qualifier for its step

#### Scenario: nested destination steps are rejected

- **GIVEN** a route document whose `cache` step's `on_miss` sub-pipeline
  contains `- to: "seda:x/${header.id}"`, and a second document whose
  `circuit_breaker.fallback` contains the same step
- **WHEN** each document loads
- **THEN** each load fails with the token-class message naming the
  alternatives

#### Scenario: canonical destination steps are rejected

- **GIVEN** two canonical JSON documents whose `to` and `wire_tap` step config
  URIs each carry a runtime token in the URI location
- **WHEN** each canonical document parses
- **THEN** each parse fails with the token-class message naming the
  alternatives

#### Scenario: materialized template parameters stay legal

- **GIVEN** a route template whose `to` URI contains `{{topic}}` and a declared
  parameter `topic`
- **WHEN** the template materializes with `topic` resolved and the resulting
  route loads
- **THEN** the route loads with the substituted URI
