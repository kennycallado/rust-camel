## MODIFIED Requirements

### Requirement: Route security plan compilation

The system SHALL compile a `RouteSecurityPlan` for every server route
at staging time, before any listener binds. The plan SHALL carry an
`AccessMode` (`Public`, `Authenticated`, or `Authorized`), a
`provider_ref` (mandatory for `Authenticated`/`Authorized`, absent
for `Public`), the route's `credential_sources`, and an
`audience_binding` slot reserved for future enforcement.

A route that declares a security policy, provider, or authenticator
SHALL be classified `Authenticated` or `Authorized`; it SHALL NOT be
downgraded to `Public` by omission of wiring. A route that declares
none of these is `Public` by default, subject to the per-bind exposure
gate.

Classification SHALL unwrap delegating wrapper schemes
(`master:<lock>:<delegate>`) with the core wrapper helper before
applying the server-transport classifier. Wrapped server routes are
explicitly exempt from successful compilation when security is
declared: a wrapped route whose effective consumer is a server
transport and that declares any security (security policy, security
authenticator, or security provider) SHALL fail compilation with a
route-naming error, in both managed staging and the public embedding
compile entry points (`compile_route_definition` and
`compile_route_definition_with_generation`). A wrapped server route
that declares no security SHALL compile a `Public` plan for the
delegate transport. A wrapped route whose effective consumer is not a
server transport SHALL compile no plan, matching an unwrapped non-server
route. A route whose wrapper chain is still wrapped after the wrapper
depth bound SHALL fail compilation with a route-naming error; a
still-wrapped URI SHALL NOT be classified as a non-server delegate.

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

#### Scenario: wrapped server route with Authenticated declaration fails staging

- **GIVEN** a route with `from: "master:lock:http://127.0.0.1:0/x"` declaring an authenticator and a provider registry, with no security policy
- **WHEN** managed staging runs
- **THEN** staging fails with an error naming the route, and no listener is bound

#### Scenario: wrapped server route with provider-only declaration fails staging

- **GIVEN** a route with `from: "master:lock:http://127.0.0.1:0/x"` declaring only a security provider that resolves in the attached registry
- **WHEN** managed staging runs
- **THEN** staging fails with an error naming the route, and no listener is bound

#### Scenario: wrapped server route with authorization policy fails compilation

- **GIVEN** a route with `from: "master:lock:http://127.0.0.1:0/x"` declaring a security policy
- **WHEN** the route is staged
- **THEN** staging fails with an error naming the route, and no listener is bound

#### Scenario: embedding compile rejects wrapped server route declaring security

- **GIVEN** a route definition with `from: "master:lock:http://127.0.0.1:0/x"` declaring security
- **WHEN** the definition is compiled through `compile_route_definition` or `compile_route_definition_with_generation`
- **THEN** compilation fails with an error naming the route

#### Scenario: wrapped server route without security compiles Public delegate plan

- **GIVEN** a route with `from: "master:lock:http://127.0.0.1:0/x"` declaring no security
- **WHEN** plan compilation runs
- **THEN** the plan is `Public` with transport `Http`

#### Scenario: wrapped non-server consumer compiles no plan

- **GIVEN** a route with `from: "master:lock:timer:tick?period=1000"`
- **WHEN** plan compilation runs
- **THEN** compilation returns no plan, matching an unwrapped `timer:` route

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
