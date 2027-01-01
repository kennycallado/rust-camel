# security-kernel Specification

## Purpose
The security kernel contract. Every server route compiles a security plan
before binding, authorization fails closed without a principal, principals are
unforgeable, per-bind exposure is gated, and provider unavailability
propagates as a typed error.
## Requirements
### Requirement: Route security plan compilation

The system SHALL compile a `RouteSecurityPlan` for every server route
at staging time, before any listener binds. The plan SHALL carry an
`AccessMode` (`Public`, `Authenticated`, or `Authorized`), a
`provider_ref` (mandatory for `Authenticated`/`Authorized`, absent
for `Public`), the route's `credential_sources`, and an enforced
`audience_binding` populated from the resolved provider's binding or
from the route-level audience override.

A route that declares a security policy, provider, authenticator, or a
route-level audience override SHALL be classified `Authenticated` or
`Authorized`; it SHALL NOT be downgraded to `Public` by omission of
wiring. A route that declares none of these is `Public` by default, subject
to the per-bind exposure gate.

Classification SHALL unwrap delegating wrapper schemes
(`master:<lock>:<delegate>`) with the core wrapper helper before
applying the server-transport classifier. A single wrapper layer
contributes no transport policy: when provider resolution succeeds and
all declared credential sources are supported by the delegate transport,
a wrapped route whose effective consumer is a server transport SHALL
compile the same plan as its unwrapped delegate URI, with the plan's
`transport` set to the delegate transport and credential-source
capability checked against that transport; `Authenticated` and
`Authorized` declarations SHALL compile, and the delegate transport
mints the kernel carrier at its request boundary. A wrapped server route
that declares no security SHALL compile a `Public` plan for the delegate
transport. A wrapped route whose effective consumer is not a server
transport SHALL compile no plan when it declares no security, matching an
unwrapped non-server route, and SHALL fail compilation with a
route-naming error when it declares any security (a security declaration
cannot be forwarded to or enforced for a non-server delegate). A wrapper
chain with more than one wrapper layer SHALL fail compilation with a
route-naming error (nested wrapper chains are unsupported). A route whose
wrapper chain is still wrapped after the wrapper depth bound SHALL fail
compilation with a route-naming error; a still-wrapped URI SHALL NOT be
classified as a non-server delegate or as a server delegate. These
rejected wrapper shapes (nested chain, over-depth chain, secured
non-server delegate) are exempt from the non-server no-plan rule and are
never classified as non-server delegates. This classification applies
identically in managed staging and the public embedding compile entry
points (`compile_route_definition` and
`compile_route_definition_with_generation`).

Authorization-only policy forms (`ref`, `wasm`, `permission`) accept
no `provider` field and classify as `Authorized`: compilation fails
when no provider is configured; when exactly one provider exists it
is resolved and stored in the plan's `provider_ref`; compilation
fails when multiple providers exist and none is named for the route.

Compile-only pipeline construction through the public embedding entry
points (`compile_route_definition` and
`compile_route_definition_with_generation`) SHALL compile the route's
plan through the same classifier the managed staging path uses, with
the same empty-provider-view fallback, and SHALL fail with the same
route-naming error when classification fails. Routes whose effective
consumer is not a server transport and that pass classification compile
no plan and gain no carrier requirement. The managed hot-reload swap constructors keep
managed semantics: they do not attach a pipeline-carried gate, so a
swapped pipeline stays consistent with the route's managed plan and
the controller dispatch check.

<!-- openspec-scenario-ops
renamed: wrapped server route with Authenticated declaration fails staging -> wrapped server route with Authenticated declaration compiles delegate plan
renamed: wrapped server route with provider-only declaration fails staging -> wrapped server route with provider-only declaration compiles delegate plan
renamed: wrapped server route with authorization policy fails compilation -> wrapped server route with authorization policy compiles Authorized plan
renamed: embedding compile rejects wrapped server route declaring security -> embedding compile accepts wrapped server route declaring security
-->

#### Scenario: every server route has a compiled plan

- **GIVEN** a route document with a server consumer (`http:`, `ws:`,
  `grpc:`, `mcp:`, or `wasm:` with an http-listener capability)
- **WHEN** the application stages routes
- **THEN** each server route carries a compiled `RouteSecurityPlan`
  and listener construction begins only after compilation succeeds

#### Scenario: wrapped server route with Authenticated declaration compiles delegate plan

- **GIVEN** a route with `from: "master:lock:http://127.0.0.1:0/x"` declaring an authenticator and a provider registry, with no security policy
- **WHEN** managed staging runs
- **THEN** staging succeeds and the route carries an `Authenticated` plan with transport `Http`, the resolved provider in `provider_ref`, and the default `AuthorizationHeader` credential source

#### Scenario: wrapped server route with provider-only declaration compiles delegate plan

- **GIVEN** a route with `from: "master:lock:http://127.0.0.1:0/x"` declaring only a security provider that resolves in the attached registry
- **WHEN** managed staging runs
- **THEN** staging succeeds and the route carries an `Authenticated` plan with transport `Http` and that provider in `provider_ref`

#### Scenario: wrapped server route with authorization policy compiles Authorized plan

- **GIVEN** a route with `from: "master:lock:http://127.0.0.1:0/x"` declaring a security policy and a resolvable provider
- **WHEN** the route is staged
- **THEN** staging succeeds and the route carries an `Authorized` plan with transport `Http`

#### Scenario: embedding compile accepts wrapped server route declaring security

- **GIVEN** a route definition with `from: "master:lock:http://127.0.0.1:0/x"` declaring authentication and a resolvable provider
- **WHEN** the definition is compiled through `compile_route_definition` or `compile_route_definition_with_generation`
- **THEN** compilation succeeds and the gating plan is classified by the delegate `Http` transport

#### Scenario: wrapped server route without security compiles Public delegate plan

- **GIVEN** a route with `from: "master:lock:http://127.0.0.1:0/x"` declaring no security
- **WHEN** plan compilation runs
- **THEN** the plan is `Public` with transport `Http`

#### Scenario: wrapped non-server consumer compiles no plan

- **GIVEN** a route with `from: "master:lock:timer:tick?period=1000"` declaring no security
- **WHEN** plan compilation runs
- **THEN** compilation returns no plan, matching an unwrapped `timer:` route

#### Scenario: wrapped non-server route with security declaration is rejected

- **GIVEN** a route with `from: "master:lock:timer:tick?period=1000"` declaring a security policy or authenticator
- **WHEN** plan compilation runs
- **THEN** compilation fails with an error naming the route

#### Scenario: nested wrapper chain is rejected

- **GIVEN** a route with `from: "master:outer:master:inner:http://127.0.0.1:0/x"`
- **WHEN** plan compilation runs
- **THEN** compilation fails with an error naming the route

#### Scenario: over-depth wrapper chain is rejected

- **GIVEN** a route whose `from` URI nests more `master:` wrappers than the wrapper depth bound around an `http:` delegate
- **WHEN** plan compilation runs
- **THEN** compilation fails with an error naming the route

#### Scenario: sole provider satisfies an authorization-only form

- **GIVEN** a route using the `wasm` policy form and an application
  with exactly one named provider
- **WHEN** the plan compiles
- **THEN** the plan is `Authorized` with that provider resolved into
  the plan's `provider_ref`

#### Scenario: authorization-only form with zero providers fails

- **GIVEN** a route using the `wasm` policy form and an application
  with no configured provider
- **WHEN** the plan compiles
- **THEN** compilation fails naming the route and the missing
  provider configuration

#### Scenario: multiple providers and unnamed form fails compilation

- **GIVEN** a route using the `ref` policy form and an application
  with two named providers
- **WHEN** the plan compiles
- **THEN** compilation fails naming the route and requiring a
  provider selection

#### Scenario: declared security is never downgraded

- **GIVEN** a route declaring a security policy whose provider cannot
  be resolved
- **WHEN** the plan is compiled
- **THEN** compilation fails with an error naming the route and the
  unresolved provider; the route is not silently classified `Public`

#### Scenario: compile-only path compiles the same plan

- **GIVEN** a server-consumer route definition with declared security
  and a resolvable provider
- **WHEN** the definition is compiled through the public embedding
  entry point
- **THEN** the plan that gates the returned pipeline is the output of
  the same `compile_route_security_plan` classifier the managed
  staging path uses, with identical classification, provider
  resolution, and credential sources

#### Scenario: embedding compile rejects a classification failure like staging

- **GIVEN** a route definition declaring an authenticator with no
  resolvable provider
- **WHEN** the definition is compiled through the public embedding
  entry point
- **THEN** compilation fails naming the route, exactly as managed
  staging rejects the same definition

#### Scenario: non-consumer route compiles without a plan or carrier requirement

- **GIVEN** a `direct:` route definition (no server consumer, no
  security declaration) compiled through the public embedding entry
  point
- **WHEN** the returned pipeline processes an Exchange carrying no
  kernel carrier
- **THEN** the pipeline runs the route steps (no plan, no carrier
  requirement)

#### Scenario: managed hot-reload swap keeps managed enforcement semantics

- **GIVEN** a started `Authenticated` route whose managed plan resolves
  provider `idp-a`
- **WHEN** hot reload swaps the route's pipeline through the internal
  swap constructors with a replacement definition naming provider
  `idp-b`
- **THEN** the swapped pipeline carries no pipeline-carried plan gate:
  a dispatch carrying an `idp-a` carrier still executes after the
  swap, and the controller dispatch check remains the sole dispatch
  denial point

#### Scenario: denial precedes downstream readiness without a configured handler

- **GIVEN** a route compiled through the public embedding entry point
  with NO configured route error handler and a first step whose
  readiness never completes or fails with an unrelated error
- **WHEN** the returned pipeline processes an Exchange carrying no
  kernel carrier
- **THEN** the pipeline returns `CamelError::Unauthenticated`
  immediately; the first step is neither polled nor called; no stall
  occurs and no unrelated readiness error surfaces

#### Scenario: Admitted dispatch preserves inner readiness reservation

- **GIVEN** an embedded-compiled Authenticated route whose pipeline is
  a `CircuitBreakerService` in half-open state with its inner step
  holding the first call in flight
- **WHEN** two exchanges with valid carriers are dispatched
  concurrently through the gate
- **THEN** exactly one reaches the inner step and the other fails with
  `CamelError::CircuitOpen` without reaching it

An audience-only route SHALL resolve a provider like any other secured
route (the sole registered provider implicitly when exactly one exists) and
SHALL fail compilation with a route-naming error when no provider resolves;
it SHALL NOT classify `Public`.

Route-level audience overrides SHALL be complete and backed. A route whose
declared audience override set is empty
(`security_audiences() == Some([])`) SHALL fail compilation with a
route-naming error, mirroring the YAML DSL rule; an empty override SHALL
NOT compile to an audience binding with no audiences. A route audience
override against a resolved provider whose `audience_binding` is absent
SHALL fail compilation with a route-naming error (audience override
requires a provider audience binding). When a provider binding is present,
the plan binding SHALL carry the provider's accepted issuers verbatim and
the route's audiences; for the native reservation binding the issuer set
stays empty, and enforcement is the authenticator's contract.

#### Scenario: empty route audience override fails compilation

- **GIVEN** an embedded server route definition carrying an empty route
  audience override (`with_security_audiences(vec![])`) and a resolvable
  provider
- **WHEN** plan compilation runs
- **THEN** compilation fails with a route-naming error and no plan is
  produced

#### Scenario: route audience override without provider binding fails compilation

- **GIVEN** an embedded server route definition carrying a route audience
  override and a resolved provider whose provider entry has no audience
  binding
- **WHEN** plan compilation runs
- **THEN** compilation fails with a route-naming error naming the route and
  requiring a provider audience binding

#### Scenario: audience-only route is never Public

- **GIVEN** an embedded server route definition declaring only a route
  audience override
- **WHEN** plan compilation runs with zero resolvable providers
- **THEN** compilation fails with a route-naming error (the route is not
  classified `Public`); when a provider resolves, the plan is `Authenticated`
  or `Authorized` with `audience_binding` carrying the override

### Requirement: Fail-closed principal enforcement

The authorization layer SHALL fail closed when a non-`Public` route
receives an Exchange without an authenticated principal. Additive
role grants SHALL NOT create authentication; explicit denial SHALL
override grants. A pipeline returned by the public embedding entry
points SHALL enforce the same dispatch check the controller dispatch
path enforces (`camel_auth::enforce_dispatch`): a non-`Public` plan
requires the kernel-minted carrier, absent or wrong-provider is
denied. The plan's `audience_binding` SHALL be the single binding identity for
authentication, caching, and dispatch: `kernel_authenticate` builds the
authenticator request constraints and the authn cache key from
`plan.audience_binding`, and mints the carrier recording the same binding
(authn cache hits return a carrier carrying that binding); there is no
fallback to the provider entry's binding when the plan's binding is absent:
a plan with an absent binding against a provider that declares one SHALL be
rejected before cache lookup. The authn cache key SHALL distinguish an absent
binding from a present binding even when both carry empty sets.
`enforce_dispatch` SHALL require provider equality **and** audience-binding
equality with `plan.audience_binding`: a carrier minted for a pipeline with
the same provider but a different audience binding SHALL be denied, whether
the carrier came from a cold authentication or a warm cache hit. The dispatch denial SHALL be a raw denial returned to the
pipeline caller: it SHALL precede the route error handler,
unit-of-work hooks, and every route step, so no configured handler
can absorb, transform, or recover from it. The gate SHALL isolate
downstream readiness: its `poll_ready` SHALL NOT forward the inner
pipeline's readiness, so downstream `Pending` backpressure or a
downstream readiness error can never stall or preempt the raw
denial, with or without a configured route error handler.

#### Scenario: missing wiring yields deny, not bypass

- **GIVEN** a transport that accepted a request without
  authenticating because its security wiring was not injected
- **WHEN** the Exchange reaches the authorization layer of an
  `Authenticated` route
- **THEN** the request is denied and the route body never executes

#### Scenario: additive grants never create authentication

- **GIVEN** an `Authorized` route whose policy grants a role to any
  principal and an Exchange with no authenticated principal
- **WHEN** authorization runs
- **THEN** the request is denied

#### Scenario: embedding-compiled pipeline denies a carrier-less exchange

- **GIVEN** an `Authenticated` route (authenticator declared, provider
  registry attached, no `security_policy`) with a recording step and
  a configured route error handler, compiled through
  `compile_route_definition`
- **WHEN** the returned pipeline processes an Exchange carrying no
  kernel carrier
- **THEN** the pipeline returns `CamelError::Unauthenticated` to the
  caller, the step sentinel recorded no invocation, and the error
  handler was never invoked

#### Scenario: compile-with-generation entry point enforces the same denial

- **GIVEN** the same `Authenticated` route compiled through
  `compile_route_definition_with_generation`
- **WHEN** the returned pipeline processes an Exchange carrying no
  kernel carrier
- **THEN** the pipeline returns `CamelError::Unauthenticated`, the
  step sentinel recorded no invocation, and the error handler was
  never invoked

#### Scenario: embedded pipeline admits the route provider's carrier

- **GIVEN** the same `Authenticated` route compiled through the
  embedding entry point
- **WHEN** the Exchange carries the kernel carrier minted by the
  route's resolved provider
- **THEN** the pipeline runs the route steps and the step sentinel
  records exactly one invocation

#### Scenario: embedded pipeline denies a foreign provider's carrier

- **GIVEN** the same route with two named providers (`idp-a`,
  `idp-b`) registered and the route naming `idp-a` as its provider
- **WHEN** the Exchange carries a carrier minted through `idp-b`
- **THEN** the pipeline returns `CamelError::Unauthenticated` naming
  the provider mismatch and no route step executes

#### Scenario: Public routes compiled through the embedding API are unaffected

- **GIVEN** a server-consumer route declaring no security that is
  compiled through the embedding entry point
- **WHEN** the returned pipeline processes an Exchange carrying no
  kernel carrier
- **THEN** the pipeline runs the route steps (no carrier requirement)

#### Scenario: Authorized routes deny carrier-less exchanges before policy evaluation

- **GIVEN** a route with a `security_policy` compiled through the
  embedding entry point
- **WHEN** the returned pipeline processes an Exchange carrying no
  kernel carrier
- **THEN** the pipeline returns `CamelError::Unauthenticated` and the
  policy was never evaluated

#### Scenario: Authorized routes deny a foreign carrier before policy evaluation

- **GIVEN** a route with a `security_policy` naming provider `idp-a`
  compiled through the embedding entry point
- **WHEN** the returned pipeline processes an Exchange carrying a
  carrier minted through `idp-b`
- **THEN** the pipeline returns `CamelError::Unauthenticated` naming
  the provider mismatch and the policy was never evaluated

#### Scenario: embedded pipeline denies a carrier minted under a different audience binding

- **GIVEN** two compiled pipelines sharing the same provider with different
  route audience bindings (`aud-a` and `aud-b`)
- **WHEN** the second pipeline receives a carrier minted for the first
  pipeline
- **THEN** the pipeline returns `CamelError::Unauthenticated` naming the
  audience-binding mismatch and no route step executes

#### Scenario: warm cache hit preserves the minted binding identity

- **GIVEN** a compiled pipeline whose plan binding carries `aud-a` and an
  attached authn cache, after a successful authentication was cached
- **WHEN** a second authentication hits the cache and the returned carrier
  is dispatched to a pipeline whose plan binding carries `aud-b` for the
  same provider
- **THEN** the cached carrier still records `aud-a` and is denied by the
  `aud-b` pipeline

### Requirement: Authenticated principal unforgeability

The system SHALL provide an `AuthenticatedPrincipal` constructible
only by the authentication path from a resolved provider. Exchange
properties SHALL remain advisory metadata; authorization decisions
SHALL be made against the typed principal, and a forged
authentication marker in Exchange properties SHALL NOT authorize a
request.

#### Scenario: policies receive the typed principal

- **GIVEN** an authenticated request on an `Authorized` route
- **WHEN** the policy evaluates
- **THEN** it receives the `AuthenticatedPrincipal` minted by the
  route's resolved provider

#### Scenario: spoofed exchange property does not authorize

- **GIVEN** an `Authenticated` route and a request whose Exchange
  carries properties mimicking an authenticated principal (set by
  the route body or an upstream processor) without provider minting
- **WHEN** authorization runs
- **THEN** the request is denied because no typed principal exists

#### Scenario: exchange-property principal evidence never authorizes

- **GIVEN** a secured route and a request whose only principal
  evidence is a raw `camel.auth.principal` Exchange property (the
  `trust_upstream_principal` flag is REMOVED — property evidence has
  no authorization path; stale configs fail at load)
- **WHEN** authorization runs
- **THEN** the request is denied

#### Scenario: stale trust_upstream_principal configuration fails loading

- **GIVEN** a route configuration declaring `trust_upstream_principal`
- **WHEN** the configuration loads
- **THEN** loading fails with an error naming the removed field

#### Scenario: principal construction outside the authn path fails

- **GIVEN** code attempting to construct an `AuthenticatedPrincipal`
  without a resolved provider's mint path
- **WHEN** it compiles
- **THEN** construction is not expressible (private constructor or
  provider-token sealed)

### Requirement: Per-bind exposure gate

At listener construction the system SHALL gate every network bind,
including the WASM source's host-granted http listener: if the bind
address is non-loopback and the bind's route set contains any `Public`
route, startup SHALL fail unless the operator has set
`allow_public_exposure = true` for that bind in TOML. The
acknowledgment SHALL be per-bind and SHALL NOT satisfy the gate for
misconfigured sibling routes: any route on the bind that declares
security but fails classification still blocks startup. An
acknowledged bind SHALL emit a `warn!` at startup naming the bind and
its `Public` route count; acknowledgment changes control flow, not
the audit signal. Loopback binds SHALL permit `Public` routes without
acknowledgment.

The URI-keyed gate SHALL key routes whose effective consumer is an
HTTP(S), WS(S), or gRPC listener on the effective listener authority,
including delegating wrapper schemes (`master:<lock>:<delegate>`)
keyed on the delegate URI. `mcp:` and `wasm:` binds SHALL keep their
component-owned gates. Sibling aggregation on a bind SHALL include
wrapped and unwrapped routes sharing the same delegate listener
authority.

#### Scenario: non-loopback public bind refused without acknowledgment

- **GIVEN** a listener binding a non-loopback address whose route set
  contains a `Public` route and no `allow_public_exposure` setting
- **WHEN** listener construction runs the gate
- **THEN** startup fails with an error naming the bind and the Public
  routes

#### Scenario: wrapped non-loopback public delegate refused without acknowledgment

- **GIVEN** a `master:lock:http://0.0.0.0:<port>/x` route declaring no security and no `allow_public_exposure` for that delegate bind
- **WHEN** the route starts
- **THEN** startup fails with an error naming the delegate bind and the route

#### Scenario: wrapped and unwrapped public siblings on one delegate bind are named

- **GIVEN** an unwrapped `http://0.0.0.0:<port>/a` public route and a `master:lock:http://0.0.0.0:<port>/b` public route with no acknowledgment for that bind
- **WHEN** the wrapped route starts
- **THEN** startup fails with an error naming the delegate bind and both public routes

#### Scenario: wrapped loopback public delegate passes without acknowledgment

- **GIVEN** a `master:lock:http://127.0.0.1:<port>/x` route declaring no security
- **WHEN** the route starts
- **THEN** the route starts and the delegate HTTP consumer serves requests after leadership acquisition

#### Scenario: acknowledged public bind warns at startup

- **GIVEN** a non-loopback bind with `allow_public_exposure = true`
  and two `Public` routes
- **WHEN** the application starts
- **THEN** startup succeeds and a `warn!` record names the bind and
  the count of exposed Public routes

#### Scenario: acknowledgment does not excuse misconfigured siblings

- **GIVEN** a non-loopback bind with `allow_public_exposure = true`,
  one `Public` route, and one route declaring a policy with an
  unresolvable provider
- **WHEN** the per-bind gate runs
- **THEN** startup fails because the declaring route never classified

#### Scenario: loopback public bind needs no acknowledgment

- **GIVEN** a loopback bind with a `Public` route
- **WHEN** the application starts
- **THEN** startup succeeds with no acknowledgment required

#### Scenario: wasm source bind runs the same gate

- **GIVEN** a `wasm:` source route whose resolved listener bind is a
  non-loopback address and whose plan is `Public`, with no
  `allow_public_exposure` setting for that bind
- **WHEN** the source consumer starts
- **THEN** startup fails with an error naming the bind and the route,
  and no TCP listener is bound

### Requirement: Transport credential capability validation

At plan compilation the system SHALL validate that the route's
`credential_sources` are carryable by the route's transport,
rejecting the route with an explicit error before listener
construction. Permitted sources by transport: `http:` —
AuthorizationHeader, Header, Cookie, QueryParam; `ws:` —
AuthorizationHeader, Header, Cookie; `grpc:` — AuthorizationHeader,
Header; `mcp:` — AuthorizationHeader, Header, Cookie; `wasm:` source
routes with an http-listener capability — AuthorizationHeader,
Header, Cookie, QueryParam. QueryParam is forbidden on `ws:` and
`mcp:`.

#### Scenario: uncarryable source rejected at compile time

- **GIVEN** an `mcp:` route declaring a `QueryParam` credential
  source
- **WHEN** plans compile
- **THEN** route staging fails with an error naming the source and
  the transport

### Requirement: Security config test fixture

The test workspace SHALL provide a `SecurityConfigFixture` builder
that constructs security configuration with deterministic secrets so
tests start under fail-closed `${env:}` placeholder enforcement. No
environment-optional escape hatch SHALL exist.

#### Scenario: tests start without real environment secrets

- **GIVEN** a test building security config via `SecurityConfigFixture`
- **WHEN** the application starts
- **THEN** placeholder resolution succeeds with deterministic test
  values and no environment variable is consulted

### Requirement: Audience reservation in kernel types

Provider registry entries and `RouteSecurityPlan` SHALL reserve an
`AudienceBinding` field (accepted issuer, audience) in Phase 1. The
field SHALL be populated from configuration where present and SHALL
participate in authentication cache keys no later than Phase 3
enforcement.

#### Scenario: audience present in configuration reaches the plan

- **GIVEN** a named provider entry configured with issuer and
  audience
- **WHEN** a route referencing that provider compiles its plan
- **THEN** the plan's `audience_binding` carries the configured
  values

### Requirement: WASM source boundary authentication

The WASM source host listener SHALL authenticate inbound requests at
the host edge before forwarding them to the guest: for non-`Public`
plans the host SHALL extract credentials from the request's declared
`credential_sources`, authenticate via the auth kernel, and render
authentication denial as HTTP 401 (the host edge performs
authentication only; authorization remains owned by the pipeline's
strict dispatch and policy layers downstream) without forwarding the
request to the guest and without reading its body. For authenticated
requests the host SHALL thread the minted `AuthenticatedPrincipal` to
Exchange assembly and install the typed carrier on the native Exchange
before it enters the route pipeline. The guest SHALL NOT observe
whether authentication ran, and a denied request SHALL NOT be enqueued
to the guest request channel nor have its body consumed. Credential
extraction SHALL honor each permitted `CredentialSource` for `wasm:`
routes (AuthorizationHeader, Header, Cookie, QueryParam).

#### Scenario: unauthenticated request denied before the guest

- **GIVEN** an `Authenticated` `wasm:` source route and an inbound
  request with no credential
- **WHEN** the request reaches the host listener
- **THEN** the host responds 401, the guest is not woken, and no
  channel item is sent

#### Scenario: each permitted credential source authenticates

- **GIVEN** an `Authenticated` `wasm:` source route whose plan
  permits a credential source (AuthorizationHeader, Header, Cookie,
  or QueryParam, one variant per case)
- **WHEN** an inbound request carries a valid credential in that
  source
- **THEN** the kernel authenticates and the pipeline Exchange carries
  the typed carrier

#### Scenario: valid credential installs the typed carrier

- **GIVEN** an `Authenticated` `wasm:` source route and an inbound
  request carrying a valid credential for the route's provider
- **WHEN** the guest submits the exchange
- **THEN** the native Exchange entering the pipeline carries the
  kernel-minted carrier and `read_carrier` succeeds downstream

#### Scenario: provider substitution fails

- **GIVEN** an `Authenticated` `wasm:` source route bound to provider
  B and an inbound request carrying a valid credential minted by
  provider A
- **WHEN** the host authenticates
- **THEN** the request is denied and the guest never sees it

#### Scenario: missing kernel wiring fails closed

- **GIVEN** a `wasm:` source route classified non-`Public` whose
  security wiring was never injected
- **WHEN** an inbound request arrives
- **THEN** the request is denied (no kernel means no pass-through
  for non-`Public` plans)

### Requirement: Typed auth-provider unavailability propagation

The system SHALL propagate auth-provider unavailability (JWKS, introspection, or token
endpoint unreachable/failing) as a typed `CamelError::AuthProviderUnavailable` variant
across the kernel boundary, and the WebSocket and gRPC transports SHALL select the denial
status by matching that variant — never by inspecting the error message text. The
WebSocket upgrade rejection mapper SHALL additionally map
`CamelError::Unauthorized` to HTTP 403 Forbidden by variant, alongside the 401
`Unauthenticated` and 503 `AuthProviderUnavailable` mappings.

#### Scenario: Typed mapping at the kernel boundary

- **GIVEN** an `AuthError::ProviderUnavailable(detail)` raised inside camel-auth
- **WHEN** it is converted into `CamelError` via the `From` impl
- **THEN** the result is `CamelError::AuthProviderUnavailable` carrying the detail, not a
  `ProcessorError` with an embedded magic string

#### Scenario: WebSocket denial maps to 503 by variant

- **GIVEN** WebSocket handshake authentication fails with `CamelError::AuthProviderUnavailable`
- **WHEN** the upgrade is rejected by `ws_upgrade_auth_error`
- **THEN** the HTTP response status is 503 Service Unavailable, selected by variant match
  with no string inspection of the error message

#### Scenario: WebSocket denial maps to 403 by variant

- **GIVEN** a WebSocket upgrade policy denial produces `CamelError::Unauthorized`
- **WHEN** the upgrade is rejected by `ws_upgrade_auth_error`
- **THEN** the HTTP response status is 403 Forbidden, selected by variant match
  with no string inspection of the error message

#### Scenario: gRPC denial maps to UNAVAILABLE by variant

- **GIVEN** gRPC per-request authentication fails with `CamelError::AuthProviderUnavailable`
- **WHEN** the error is mapped by `auth_error_to_status`
- **THEN** the `tonic::Status` code is `unavailable`, selected by variant match with no
  string inspection of the error message

#### Scenario: Wording independence

- **GIVEN** an `AuthProviderUnavailable` whose detail text is arbitrary (including text
  that does not contain any fixed marker substring)
- **WHEN** the error reaches the WebSocket or gRPC transport's denial mapping
- **THEN** the status is still 503 / UNAVAILABLE — a wording change alone can never
  degrade the denial to 500 / INTERNAL

#### Scenario: Error-handler catch compatibility

- **GIVEN** a `CamelError::AuthProviderUnavailable` flowing through route error handling
- **WHEN** `doTry` catch-by-variant matching consults `CamelError::variant_name()` and
  the error is classified via `CamelError::classify()`
- **THEN** `variant_name()` reports `"ProcessorError"` (same aliasing as
  `ProcessorErrorWithSource`) and `classify()` reports `"processor"`, so existing
  ProcessorError catch handlers keep matching exactly as before the change

#### Scenario: Other processor errors keep the internal status

- **GIVEN** authentication fails with a generic `CamelError::ProcessorError` unrelated to
  provider availability
- **WHEN** the error reaches the WebSocket or gRPC transport's denial mapping
- **THEN** the status is 500 Internal Server Error / INTERNAL as before

### Requirement: WebSocket upgrade authorization

For a server-mode `ws:`/`wss:` path whose compiled plan is
`AccessMode::Authorized(policy)`, the WebSocket transport SHALL evaluate the
plan's own policy against an admission Exchange after authentication and
before the protocol upgrade. The admission Exchange SHALL be a strict subset
of a frame Exchange: an empty body, headers only `CamelWsPath` and
`CamelWsRemoteAddress` (no `CamelWsConnectionKey` and no copied upgrade
request headers), and the kernel-minted carrier installed via
`install_carrier`. A `Granted` decision SHALL allow the upgrade. A `Denied`
decision or an unknown/future decision SHALL reject the upgrade with HTTP 403
Forbidden, SHALL NOT complete the upgrade, and SHALL NOT register the
connection in `WsConnectionRegistry`. An `Err(e)` from `evaluate` SHALL be
rendered through `ws_upgrade_auth_error` (401 for `Unauthenticated`, 403 for
`Unauthorized`, 503 for `AuthProviderUnavailable`, 500 otherwise). `Public`
and `Authenticated` plans SHALL perform no policy evaluation at upgrade.
Every policy kind (including `permission`, `ref`, and `wasm`) SHALL be
evaluated at upgrade; a request-dependent policy that cannot decide on the
empty admission Exchange denies and the connection is refused. The per-frame
`SecurityPolicyLayer` SHALL remain in place for inbound client messages that
become Exchanges: on `ws:` the policy runs once at upgrade (admission, empty
body) and again on each inbound frame. An upgrade authorization denial SHALL
increment `e:ws:authz` (distinct from `e:ws:authn`) and SHALL emit a warn log
without principal claims.

#### Scenario: valid token lacking required role is rejected at upgrade

- **GIVEN** a `ws:` route with an `Authorized` plan whose policy requires
  role `otro`, and a provider that mints a principal without `otro` for a
  valid token
- **WHEN** a client presents that token in a declared credential source
  (cookie) to the upgrade
- **THEN** the upgrade receives HTTP 403 Forbidden and the protocol upgrade
  does not complete

#### Scenario: valid token with the required role upgrades

- **GIVEN** the same route and a provider principal carrying role `otro`
- **WHEN** a valid token is presented at the upgrade
- **THEN** the upgrade completes with HTTP 101 Switching Protocols

#### Scenario: role-rejected connection never receives a broadcast

- **GIVEN** the same route and a token lacking `otro` that was rejected with
  403 at upgrade
- **WHEN** a producer on the same path sends with `CamelWsSendToAll=true`
- **THEN** the path's connection registry has zero entries and no client
  socket receives the message

#### Scenario: Authenticated plan performs no policy evaluation at upgrade

- **GIVEN** a `ws:` route with an `Authenticated` plan and a valid token
  whose principal carries no roles
- **WHEN** the client presents the token at the upgrade
- **THEN** the upgrade completes with HTTP 101 Switching Protocols and the
  policy is never evaluated

#### Scenario: request-dependent policy denies on the admission Exchange

- **GIVEN** a `ws:` route with an `Authorized` plan whose policy depends on
  request content (default `is_request_independent() == false`) and denies
  when evaluated against the empty admission Exchange
- **WHEN** a valid token is presented at the upgrade
- **THEN** the upgrade is rejected with HTTP 403 Forbidden and no connection
  is registered

#### Scenario: admission Exchange is a frame-Exchange subset

- **GIVEN** a `ws:` route with an `Authorized` plan whose policy records the
  Exchange it receives, and an upgrade request carrying additional handshake
  headers
- **WHEN** a valid token is presented at the upgrade
- **THEN** the recorded Exchange has an empty body, exactly the `CamelWsPath`
  and `CamelWsRemoteAddress` headers (no `CamelWsConnectionKey`, no copied
  upgrade request headers), and the kernel-minted carrier installed

#### Scenario: provider unavailability during policy evaluation maps to 503

- **GIVEN** a `ws:` route with an `Authorized` plan whose policy evaluation
  returns `CamelError::AuthProviderUnavailable`
- **WHEN** a valid token is presented at the upgrade
- **THEN** the upgrade is rejected with HTTP 503 Service Unavailable

### Requirement: Wrapped consumer security context forwarding

`MasterConsumer` SHALL store the `SecurityContext` delivered through
`Consumer::set_security_context` and SHALL apply it to every delegate
consumer it creates on an observed leadership gain, before the delegate
starts; the same SHALL hold on every actual creation while leading,
including retry and epoch replacement. No delegate consumer SHALL be
created before leadership is observed. The wrapper preserves the
existing post-leadership-loss drain of accepted work. Each delegate
creation SHALL receive its own `SecurityContext` value cloned from the
stored context; shared dependencies (`Arc` policy, provider registry) are
shared by design. The stored context SHALL NOT be moved, consumed, or
mutated by delegate creation, so a failover stop and recreate yields a
new delegate with a fresh context value and no duplicated state. A
stopped or released delegate SHALL drop its context value when its task
exits and SHALL NOT retain it. When no security context is stored, the
delegate's `set_security_context` SHALL NOT be called and the delegate
starts with no context, unchanged from today. For HTTP(S), WS(S), and
gRPC delegate listeners the per-bind exposure gate SHALL continue to key
the wrapped route on its effective delegate listener authority and
aggregate wrapped and unwrapped siblings on that bind; `mcp:` and `wasm:`
keep their component-owned gates.

#### Scenario: wrapped Authenticated http route rejects a missing credential

- **GIVEN** a `master:lock:http://127.0.0.1:<port>/x` route declaring an authenticator and a provider registry, with no security policy
- **WHEN** the node acquires leadership and a request arrives without a credential
- **THEN** the delegate replies 401 and the route body does not run

#### Scenario: wrapped Authenticated http route serves a valid credential

- **GIVEN** the same wrapped Authenticated route after leadership acquisition
- **WHEN** a request carries a valid provider credential
- **THEN** the delegate replies 200 and the route body runs

#### Scenario: wrapped Authorized route denies a denied principal

- **GIVEN** a `master:lock:http://127.0.0.1:<port>/x` route declaring a security policy whose evaluation returns `Denied`
- **WHEN** an authenticated request reaches the route after leadership acquisition
- **THEN** the request is denied (403) and the route body does not run

#### Scenario: wrapped Authorized route serves a granted principal

- **GIVEN** a `master:lock:http://127.0.0.1:<port>/x` route declaring a security policy whose evaluation returns `Granted`
- **WHEN** an authenticated request reaches the route after leadership acquisition
- **THEN** the request is served (200) and the route body runs

#### Scenario: wrapped public delegate without security still serves

- **GIVEN** a `master:lock:http://127.0.0.1:<port>/x` route declaring no security
- **WHEN** the node acquires leadership
- **THEN** the delegate serves requests without a credential, unchanged from before forwarding

#### Scenario: delegate receives the security context on leadership gain

- **GIVEN** a `MasterConsumer` whose route delivered a `SecurityContext` through `set_security_context`
- **WHEN** leadership is gained and the delegate consumer is created
- **THEN** the delegate's `set_security_context` is invoked with the context before its `start`

#### Scenario: delegate receives a fresh context value after failover

- **GIVEN** a leading `MasterConsumer` with a stored security context and an active delegate
- **WHEN** leadership is lost and gained again
- **THEN** the first delegate is stopped and released (after the existing drain), a new delegate is created, and the new delegate receives its own context value equivalent to the stored context

#### Scenario: retry or epoch replacement receives the context

- **GIVEN** a leading `MasterConsumer` with a stored security context whose delegate creation is retried or replaced for a new epoch
- **WHEN** a new delegate consumer is created
- **THEN** that delegate's `set_security_context` receives the stored context before its `start`

#### Scenario: no delegate is created before leadership is observed

- **GIVEN** a started `MasterConsumer` that has not observed a leadership gain
- **WHEN** the consumer runs without a leadership event
- **THEN** no delegate consumer is created and no `set_security_context` is applied to a delegate

#### Scenario: stopped delegate drops the forwarded context value

- **GIVEN** a leading `MasterConsumer` whose delegate received the forwarded context
- **WHEN** leadership is lost, accepted work drains, and the delegate task exits
- **THEN** the delegate's context value is dropped and not retained after release, while shared dependencies held by the stored context remain valid

### Requirement: Request-scoped authenticator constraint enforcement

The authentication kernel SHALL pass the plan's effective audience binding
to `TokenAuthenticator::authenticate`. An implementation that overrides
`authenticate` SHALL enforce the request-scoped audiences and accepted
issuers or reject the request; the kernel does not re-check a returned
principal. An implementation that inherits the trait-default `authenticate`
SHALL fail closed with `CamelError::Unauthenticated` carrying the message
`authenticator does not support request-scoped audience/issuer constraints`
whenever either the request's audiences or accepted issuers is non-empty,
and SHALL delegate to `authenticate_bearer` when both are empty.
`StaticTokenAuthenticator` SHALL override `authenticate`: a non-empty
audience set requires the principal's audience to intersect it, a non-empty
accepted-issuer set requires the principal's issuer to match, and empty sets
preserve the constructor-fixed behavior. The `JwtValidator` blanket
authenticator SHALL, in request-scoped REPLACEMENT mode, fail closed when
exactly one of audiences or accepted issuers is empty, BEFORE invoking
signature validation (no signature-only acceptance for either incomplete
direction); it SHALL validate both sets when both are non-empty and delegate
to full validation when both are empty. Native providers keep the
`{issuers: [], audiences: []}` reservation binding at compile time and
enforce route audience overrides through the static authenticator.

#### Scenario: trait default fails closed on request-scoped constraints

- **GIVEN** a third-party `TokenAuthenticator` that implements only
  `authenticate_bearer` and a request carrying a non-empty audiences or
  accepted-issuers set
- **WHEN** `authenticate` runs
- **THEN** the request is rejected with `CamelError::Unauthenticated` whose
  message is `authenticator does not support request-scoped audience/issuer
  constraints`

#### Scenario: trait default delegates when both constraint sets are empty

- **GIVEN** the same third-party authenticator and a request with empty
  audiences and empty accepted issuers
- **WHEN** `authenticate` runs
- **THEN** the result is the `authenticate_bearer` result

#### Scenario: staged YAML route with native provider and audiences rejects an empty-audience credential

- **GIVEN** a server route (`from: http://...`) YAML document with the roles
  form, `provider: native`, and `audiences: [x]`, compiled through the
  native security compile context and staged through the route controller
  (the consumer captures the compiled plan and providers)
- **WHEN** the native credential's principal has an empty audience and
  `kernel_authenticate` runs against the captured plan
- **THEN** the request is rejected with `CamelError::Unauthenticated`

#### Scenario: native authenticator accepts a credential with the declared audience

- **GIVEN** a native credential whose principal carries audience `[x]` and a
  staged server route declaring `audiences: [x]`
- **WHEN** the credential authenticates against the compiled plan
- **THEN** authentication succeeds

#### Scenario: native authenticator enforces accepted issuers

- **GIVEN** a native principal with issuer `native` and a request with a
  non-empty accepted-issuer set
- **WHEN** the accepted set contains the principal's issuer
- **THEN** authentication succeeds; otherwise it fails with
  `CamelError::Unauthenticated`

#### Scenario: JWT replacement mode fails closed without signature validation for either incomplete direction

- **GIVEN** a `JwtValidator` blanket authenticator that counts
  `validate_signature` calls and a request-scoped request with exactly one
  non-empty dimension (issuers empty with audiences `[x]`, or audiences
  empty with issuers `[a]`)
- **WHEN** `authenticate` runs
- **THEN** the request is rejected with `CamelError::Unauthenticated` and
  `validate_signature` was called zero times

