## MODIFIED Requirements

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
expressions in their own fields: they are the supported alternatives.

The error SHALL name the offending token, its token class, and both supported
alternatives (`routing_slip` for a single computed destination,
`recipient_list` for fan-out), with a per-step qualifier for the non-send
steps (`wire_tap` is a side send, `enrich`/`poll_enrich` merge the reply).
The error SHALL omit the URI field entirely — it SHALL NOT render the URI,
though token text (which is itself derived from the URI) is still subject to
the containment rule below. The URI field is dropped because the canonical
URL redactor cannot prove URI bytes safe: a `?` or `#` inside a token closes
the authority window before the `@`, so the credential prefix of an authority
URI survives the redacted render and its common prefix with the raw URI alike
(rc-gkuom; historical note: earlier revisions required the error to name the
offending URI, which leaked credential bytes for these shapes). The token
text is echoed only when BOTH gates pass: the canonical redaction of the URI
still contains it byte-for-byte, AND no `@` follows the token's first raw
occurrence in the URI — any later `@` may sit outside a masked authority
window, because a `/`, `?`, or `#` inside or before the token closes a
window early and leaves the apparent userinfo up to that `@` unmasked (a
token clipped at the introducer — e.g. `${header.secret-sentinel` — may
carry credential bytes that survive the render, and a token in a later
authority window behind a benign first one is equally exposed). When either
gate fails (a token can swallow following query values, e.g. an
`authPassword`, or precede an `@`) the token renders `[redacted]`. The
message keeps the failing step, the token
class, the per-step qualifier, and the remediation hint, so the author still
learns which step failed and why.

#### Scenario: header namespace in the to URI location is rejected

- **GIVEN** three route documents: one with
  `- to: "http://pbx/x/${header.id}"`, one with the whitespace form
  `- to: "http://pbx/x/${ header.id }"`, and one with the unterminated form
  `- to: "http://pbx/x/${header.id"`
- **WHEN** each route loads
- **THEN** each load fails naming the token, the `header` namespace
  class, and the alternatives `routing_slip` and `recipient_list`, with the
  URI field omitted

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

#### Scenario: a namespace token clipped at the query renders redacted

- **GIVEN** three route documents: one with
  `- to: "https://user:${header.secret-sentinel?x}@host/x"` — the `?` clips the
  namespace token at `${header.secret-sentinel` and closes the authority window
  before the `@`, so the clipped token survives the canonical redaction
  byte-for-byte; one with
  `- to: "https://name@outer/a//user:${header.secret-sentinel?x}@host/x"` — a
  benign first authority window precedes the token, and the token's own window
  closes at the `?` before its `@`; and one with
  `- to: "https://user:secret{{a/b}}@host/x"` — the `/` inside the mustache
  token closes the window before an `@` that no window ever covers
- **WHEN** each document loads
- **THEN** each load fails naming the token class (`header` namespace for the
  first two, `mustache placeholder` for the third) and the alternatives, and
  each message contains neither `secret-sentinel` nor the substring `URI '`,
  with the token field rendered `[redacted]`

#### Scenario: credential-bearing templated URI omits the URI field

- **GIVEN** a route document with
  `- to: "https://user:secret-sentinel{{tenant?x}}@host/x"` (the `?` inside the
  mustache token closes the authority window before the `@`) and a second
  document with
  `- to: "kafka:orders?brokers=127.0.0.1:9092&password=hunter2&topic={{topic}}"`
- **WHEN** each document loads
- **THEN** each load fails with the token-class message naming the
  alternatives, and neither message contains `secret-sentinel`, `hunter2`, or
  the substring `URI '`

### Requirement: Route-registration compile boundary rejects templated destination URIs from any authoring surface

The camel-core route compile boundary SHALL reject, at route compilation/registration
time and fail-closed, a static destination URI carrying a runtime template token, on
every authoring surface that compiles a `RouteDefinition` — the canonical
`RegisterRoute` lowering, the Rust builder surface (`to`, `to_layered`, `wire_tap`,
`enrich`, `poll_enrich`), and error-handler destination resolution — before the
endpoint is created. The guard applies to the **effective destination URI that reaches
endpoint creation**: an authored URI replaced by a `SkipTo` interception rule is never
resolved and is therefore judged at document load only, while the substituted target
URI, the real leg of a `DivertCopyTo` (reported as `to`), and its copy leg (reported as
`wire_tap`) are all guarded. Classification inherits the route-document guard's scope:
for `${…}` tokens the URI location — the text before the first `?` — is inspected;
`{{…}}` mustache placeholders are inspected in the whole URI.

The rejection SHALL reuse the same classifier and message shape as the route-document
guard: the offending token, its token class, and both alternatives
(`routing_slip` for a single computed destination, `recipient_list` for fan-out), with
the per-step qualifier for `wire_tap` (side send) and `enrich`/`poll_enrich`
(enrichment merges the reply). The check SHALL run once per route build, never per
exchange. Because the canonical registration failure text is persisted into the
`RouteFailed` journal event, the compile-boundary diagnostic SHALL redact credential
bytes at rendering time while classification still runs on the raw authored URI, and —
like the document guard — SHALL omit the URI field entirely (it SHALL NOT render the
URI; rc-gkuom; historical note: the earlier rendering through the canonical
URL-redaction helper `camel_api::redact::redact_url` leaked the authority credential
prefix when a `?` inside the token closed the authority window before the `@`, and
those bytes also survive the common prefix of that render with the raw URI, so no
prefix-based rendering is safe). The token field SHALL render the token text only when
BOTH gates pass: the canonical redaction of the URI still contains it byte-for-byte,
AND no `@` follows the token's first raw occurrence in the URI (a later `@` may sit
outside a masked authority window — a window closed early by a `/`, `?`, or `#` inside
or before the token leaves the apparent userinfo up to that `@` unmasked).
Otherwise (an unterminated token can swallow following query values, e.g. an
`authPassword`, or a token clipped at the introducer can carry userinfo bytes, e.g.
`${header.secret-sentinel`, or a token can sit in a later authority window behind a
benign first one) it SHALL render `[redacted]`. The
message keeps its shape, token class, qualifiers, and alternatives; synthetic
credential bytes in a rejected destination URI SHALL appear in neither the returned
error nor the persisted failure text.

Route-level error-handler destinations (`dead_letter_channel`, `handled_by`) are static
destination URIs with the same hazard: the route-document loader SHALL reject a
templated `dead_letter_channel` URI or `on_exception` `handled_by` URI where the
existing error-handler load validations run, and the compile boundary SHALL reject the
same URIs arriving through a programmatically built `ErrorHandlerConfig`. When a
canonical `RegisterRoute` command fails on this guard, both the error returned to the
caller and the failure text persisted on the route aggregate SHALL carry the
token-class message.

A templated `from:` URI SHALL NOT be rejected by this guard: a source URI is resolved
once at startup to create a consumer, has no per-exchange semantics, and the
alternatives are send-side patterns; a dynamic source is a different question outside
this guard. Language delegates (`${jsonpath:…}` and other non-runtime namespaces) SHALL
NOT be rejected by this guard either: the classifier's token-class list is
authoritative and unchanged.

#### Scenario: canonical RegisterRoute lowering rejects a templated to URI

- **GIVEN** a running runtime whose `mock` component is registered and a
  `CanonicalRouteSpec` whose `to` step URI carries `mock:x/${header.id}` in the URI
  location
- **WHEN** the route registers through the camel-core `RegisterRoute` command
- **THEN** registration fails naming the token, the `header` namespace class,
  and the alternatives `routing_slip` and `recipient_list`

#### Scenario: canonical registration failure text is persisted on the aggregate

- **GIVEN** the rejected registration from the previous scenario
- **WHEN** the route aggregate is loaded from the repository
- **THEN** the aggregate is in the Failed state and its failure text names the token,
  its class, and both alternatives — the same text the caller received

#### Scenario: credential bytes in a rejected destination URI are redacted

- **GIVEN** a running runtime whose `http`-shaped destination is
  `http://user:s3cret-sentinel@host/path/${header.id}?authPassword=top-secret-sentinel`
  with the templated URI submitted through a canonical `RegisterRoute` command
- **WHEN** registration fails on the guard and the failure text is read back from the
  persisted aggregate
- **THEN** neither the returned error nor the persisted failure text contains
  `s3cret-sentinel` or `top-secret-sentinel`, while the message still names the token,
  its class, and both alternatives

#### Scenario: an authority window closed by a token omits the URI field

- **GIVEN** a running runtime whose `mock` component is registered and a
  `CanonicalRouteSpec` whose `to` step URI is
  `https://user:secret-sentinel{{tenant?x}}@host/x` — the `?` inside the mustache
  token closes the authority window before the `@` (the guard fires before endpoint
  creation, so the scheme needs no registered component)
- **WHEN** registration fails on the guard and the failure text is read back from the
  persisted aggregate
- **THEN** neither the returned error nor the persisted failure text contains
  `secret-sentinel` or the substring `URI '`, the message names the `mustache
  placeholder` class and both alternatives, and the token field renders `[redacted]`
  because the canonical redaction of the URI no longer contains the token text

#### Scenario: a token that captured credential bytes renders redacted

- **GIVEN** a running runtime whose `mock` component is registered and a
  `CanonicalRouteSpec` whose `to` step URI is
  `mock:x/{{id?authPassword=leaked-sentinel` — the unterminated mustache starts before
  the `?`, so its token runs to the end of the URI and swallows the query credential
  bytes into the token field
- **WHEN** registration fails on the guard and the failure text is read back from the
  persisted aggregate
- **THEN** neither the returned error nor the persisted failure text contains
  `leaked-sentinel`, the message still names the `mustache placeholder` class and both
  alternatives, and the token field renders `[redacted]` because the canonical
  redaction of the URI no longer contains the token text

#### Scenario: canonical RegisterRoute lowering rejects a templated wire_tap URI

- **GIVEN** a running runtime whose `mock` component is registered and a
  `CanonicalRouteSpec` whose `wire_tap` step URI carries `mock:x/${body}`
- **WHEN** the route registers through the camel-core `RegisterRoute` command
- **THEN** registration fails naming the `body` class, the side-send qualifier, and the
  alternatives

#### Scenario: canonical RegisterRoute lowering accepts a clean to URI

- **GIVEN** a running runtime whose `mock` component is registered and a
  `CanonicalRouteSpec` whose `to` step URI is the static `mock:clean-canonical`
- **WHEN** the route registers through the camel-core `RegisterRoute` command
- **THEN** registration succeeds

#### Scenario: builder to rejects a templated URI at registration

- **GIVEN** a `RouteBuilder` route with `.to("mock:x/${header.id}")` and a running
  `CamelContext` with the `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration fails with the token-class message naming the alternatives

#### Scenario: builder to accepts a clean URI at registration

- **GIVEN** a `RouteBuilder` route with `.to("mock:clean-builder")` and a running
  `CamelContext` with the `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration succeeds

#### Scenario: builder to_layered rejects a templated URI at registration

- **GIVEN** a `RouteBuilder` route with `.to_layered("mock:x/${header.id}", layer)` and
  a running `CamelContext` with the `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration fails naming the token, its class, and the alternatives

#### Scenario: builder to_layered accepts a clean URI at registration

- **GIVEN** a `RouteBuilder` route with `.to_layered("mock:clean-layered", layer)` and
  a running `CamelContext` with the `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration succeeds

#### Scenario: builder wire_tap rejects a templated URI at registration

- **GIVEN** a `RouteBuilder` route with `.wire_tap("mock:x/${body}")` and a running
  `CamelContext` with the `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration fails naming the `body` class, the side-send qualifier, and the
  alternatives

#### Scenario: builder wire_tap accepts a clean URI at registration

- **GIVEN** a `RouteBuilder` route with `.wire_tap("mock:clean-tap")` and a running
  `CamelContext` with the `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration succeeds

#### Scenario: builder enrich rejects a templated URI at registration

- **GIVEN** a `RouteBuilder` route with `.enrich("mock:x/${header.id}")` and a running
  `CamelContext` with the `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration fails naming the token, the enrichment qualifier, and the
  alternatives

#### Scenario: builder enrich accepts a clean URI at registration

- **GIVEN** a `RouteBuilder` route with `.enrich("mock:clean-enrich")` and a running
  `CamelContext` with the `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration succeeds

#### Scenario: builder poll_enrich rejects a templated URI at registration

- **GIVEN** a `RouteBuilder` route with
  `.poll_enrich("file:<temp-dir>/p-${header.id}", 100)` and a running `CamelContext`
  with the polling-capable `file` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration fails naming the token, the enrichment qualifier, and the
  alternatives — on the `main` baseline this URI registers silently, so the red run
  records the acceptance

#### Scenario: builder poll_enrich accepts a clean URI at registration

- **GIVEN** a `RouteBuilder` route with `.poll_enrich("file:<temp-dir>", 100)` and a
  running `CamelContext` with the polling-capable `file` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration succeeds

#### Scenario: builder dead_letter_channel rejects a templated URI

- **GIVEN** a `RouteBuilder` route whose error handler is
  `.dead_letter_channel("mock:dlq/${header.id}")` and a running `CamelContext` with the
  `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration fails naming the token, its class, and the alternatives

#### Scenario: builder dead_letter_channel with a clean URI registers

- **GIVEN** a `RouteBuilder` route whose error handler is
  `.dead_letter_channel("mock:clean-dlc")` and a running `CamelContext` with the `mock`
  component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration succeeds

#### Scenario: builder on_exception handled_by rejects a templated URI

- **GIVEN** a `RouteBuilder` route with an `on_exception` clause whose `handled_by` URI
  carries `mock:x/${exception.message}` and a running `CamelContext` with the `mock`
  component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration fails naming the token, the `exception` class, and the
  alternatives

#### Scenario: builder on_exception handled_by with a clean URI registers

- **GIVEN** a `RouteBuilder` route with an `on_exception` clause whose `handled_by` URI
  is `mock:clean-handled` and a running `CamelContext` with the `mock`
  component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration succeeds

#### Scenario: compile boundary rejects a templated SkipTo interception target

- **GIVEN** a route compilation whose `to` step carries a clean URI covered by a
  `SkipTo` interception rule whose target URI carries `mock:x/${header.id}`
- **WHEN** the route compiles
- **THEN** compilation fails naming the token, its class, and the
  alternatives

#### Scenario: compile boundary rejects a templated DivertCopyTo copy leg

- **GIVEN** a route compilation whose `to` step carries a clean URI covered by a
  `DivertCopyTo` interception rule whose copy URI carries `mock:tap/${body}`
- **WHEN** the route compiles
- **THEN** compilation fails naming the `body` class, the side-send
  qualifier, and the alternatives

#### Scenario: compile boundary rejects a templated DivertCopyTo real leg

- **GIVEN** a route compilation whose `to` step URI carries `mock:x/${header.id}` and
  is covered by a `DivertCopyTo` interception rule whose copy URI is clean
- **WHEN** the route compiles
- **THEN** compilation fails naming the token, the `header` class,
  and the alternatives, reported as `to`

#### Scenario: document dead_letter_channel is rejected at load

- **GIVEN** a route document whose route-level `error_handler.dead_letter_channel` URI
  carries `kafka:dlq/${header.id}`
- **WHEN** the document loads
- **THEN** loading fails naming the token, the `header` class, and the
  alternatives

#### Scenario: document dead_letter_channel with a clean URI loads

- **GIVEN** a route document whose route-level `error_handler.dead_letter_channel` URI
  is `log:clean-dlc`
- **WHEN** the document loads
- **THEN** the route loads

#### Scenario: document on_exception handled_by is rejected at load

- **GIVEN** a route document with an `on_exceptions` clause whose `handled_by` URI
  carries `seda:x/${exception.message}`
- **WHEN** the document loads
- **THEN** loading fails naming the token, the `exception` class, and the
  alternatives

#### Scenario: document on_exception handled_by with a clean URI loads

- **GIVEN** a route document with an `on_exceptions` clause whose `handled_by` URI is
  `mock:clean-handled`
- **WHEN** the document loads
- **THEN** the route loads

#### Scenario: templated from URI is not rejected by this guard

- **GIVEN** a route document whose `from:` URI carries `${header.id}`
- **WHEN** the document loads
- **THEN** the route loads — a source URI is outside the destination guard

#### Scenario: language delegate tokens are not rejected in destination URIs

- **GIVEN** a route document with `- to: "seda:x/${jsonpath:$.a}"`
- **WHEN** the document loads
- **THEN** the route loads — the token-class list is authoritative for delegates
