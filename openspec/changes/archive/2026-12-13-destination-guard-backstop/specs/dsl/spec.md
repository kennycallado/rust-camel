# Spec Delta: destination-guard-backstop

## ADDED Requirements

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
guard: the offending URI, the offending token, its token class, and both alternatives
(`routing_slip` for a single computed destination, `recipient_list` for fan-out), with
the per-step qualifier for `wire_tap` (side send) and `enrich`/`poll_enrich`
(enrichment merges the reply). The check SHALL run once per route build, never per
exchange. Because the canonical registration failure text is persisted into the
`RouteFailed` journal event, the compile-boundary diagnostic SHALL redact credential
bytes at rendering time while classification still runs on the raw authored URI: the
URI field SHALL render through the canonical URL-redaction helper
(`camel_api::redact::redact_url` — userinfo masked, query and fragment dropped behind
sentinels), and the token field SHALL render the token text only when the redacted URI
still contains it byte-for-byte — otherwise (an unterminated token can swallow
following query values, e.g. an `authPassword`) it SHALL render `[redacted]`. The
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
- **THEN** registration fails naming the URI, the token, the `header` namespace class,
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
  alternatives, and the token field renders `[redacted]` because the redacted URI no
  longer contains the token text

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
  is `mock:clean-handled` and a running `CamelContext` with the `mock` component
  registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration succeeds

#### Scenario: compile boundary rejects a templated SkipTo interception target

- **GIVEN** a route compilation whose `to` step carries a clean URI covered by a
  `SkipTo` interception rule whose target URI carries `mock:x/${header.id}`
- **WHEN** the route compiles
- **THEN** compilation fails naming the target URI, the token, its class, and the
  alternatives

#### Scenario: compile boundary rejects a templated DivertCopyTo copy leg

- **GIVEN** a route compilation whose `to` step carries a clean URI covered by a
  `DivertCopyTo` interception rule whose copy URI carries `mock:tap/${body}`
- **WHEN** the route compiles
- **THEN** compilation fails naming the copy URI, the `body` class, the side-send
  qualifier, and the alternatives

#### Scenario: compile boundary rejects a templated DivertCopyTo real leg

- **GIVEN** a route compilation whose `to` step URI carries `mock:x/${header.id}` and
  is covered by a `DivertCopyTo` interception rule whose copy URI is clean
- **WHEN** the route compiles
- **THEN** compilation fails naming the real-leg URI, the token, the `header` class,
  and the alternatives, reported as `to`

#### Scenario: document dead_letter_channel is rejected at load

- **GIVEN** a route document whose route-level `error_handler.dead_letter_channel` URI
  carries `kafka:dlq/${header.id}`
- **WHEN** the document loads
- **THEN** loading fails naming the URI, the token, the `header` class, and the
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
- **THEN** loading fails naming the URI, the token, the `exception` class, and the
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
