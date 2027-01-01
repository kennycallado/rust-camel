## MODIFIED Requirements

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

## ADDED Requirements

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

