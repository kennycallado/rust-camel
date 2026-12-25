## MODIFIED Requirements

### Requirement: Route security plan compilation

The system SHALL compile a `RouteSecurityPlan` for every server route
at staging time, before any listener binds. The plan SHALL carry an
`AccessMode` (`Public`, `Authenticated`, or `Authorized`), a
`provider_ref` (mandatory for `Authenticated`/`Authorized`, absent
for `Public`), the route's `credential_sources`, and an
`audience_binding` slot reserved for future enforcement.

A route that declares a security policy or provider SHALL be
classified `Authenticated` or `Authorized`; it SHALL NOT be
downgraded to `Public` by omission of wiring. A route that declares
neither is `Public` by default, subject to the per-bind exposure
gate.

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
consumer is not a server transport compile no plan and gain no
carrier requirement. The managed hot-reload swap constructors keep
managed semantics: they do not attach a pipeline-carried gate, so a
swapped pipeline stays consistent with the route's managed plan and
the controller dispatch check.

#### Scenario: every server route has a compiled plan

- **GIVEN** a route document with a server consumer (`http:`, `ws:`,
  `grpc:`, `mcp:`, or `wasm:` with an http-listener capability)
- **WHEN** the application stages routes
- **THEN** each server route carries a compiled `RouteSecurityPlan`
  and listener construction begins only after compilation succeeds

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

### Requirement: Fail-closed principal enforcement

The authorization layer SHALL fail closed when a non-`Public` route
receives an Exchange without an authenticated principal. Additive
role grants SHALL NOT create authentication; explicit denial SHALL
override grants. A pipeline returned by the public embedding entry
points SHALL enforce the same dispatch check the controller dispatch
path enforces (`camel_auth::enforce_dispatch`): a non-`Public` plan
requires the kernel-minted carrier, absent or wrong-provider is
denied. The dispatch denial SHALL be a raw denial returned to the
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
