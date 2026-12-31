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

## ADDED Requirements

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
