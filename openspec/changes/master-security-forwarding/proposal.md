# Proposal: master-security-forwarding

## Why

P1 fix 849 (`rc-1or23`) made a `master:`-wrapped server route that declares
security fail at route load, as a fail-closed stopgap. The documented
`master:<lock>:<delegate-uri>` combination (`docs/src/components/master.md`)
names `http:` and other server components as delegates, so a wrapped secured
server route could not run at all. The follow-up feature `rc-c19md` delivers
real security forwarding instead of the stopgap rejection.

## What Changes

- `MasterConsumer` stores the `SecurityContext` delivered by
  `Consumer::set_security_context` and applies it to every delegate consumer
  it creates on an observed leadership gain (including retry and epoch
  replacement creations while leading), before the delegate starts. No
  delegate is created before leadership is observed. A stopped delegate drops
  its context value after the existing drain; a later leadership gain creates
  a fresh delegate with a fresh context value.
- `compile_route_security_plan` classifies a `master:<lock>:<delegate>` route
  by the effective delegate transport (`http`, `ws`, `grpc`, `mcp`, `wasm`)
  and lifts the 849 wrapped-server rejection. `Authenticated` and
  `Authorized` plans compile when provider resolution succeeds and credential
  sources are supported by the delegate transport; the delegate transport
  mints the carrier at its request boundary. The per-bind exposure gate stays
  keyed on the delegate listener authority for HTTP(S), WS(S), and gRPC
  delegates (`bind_key_from_uri` already unwraps); `mcp:` and `wasm:` keep
  their component-owned gates.
- Unsupported wrapper shapes fail route load with a route-naming error: a
  chain with more than one wrapper layer (new explicit rejection; nested
  wrapper chains cannot resolve a second delegate component), a chain still
  wrapped past the depth bound (existing rejection), and a wrapped route that
  declares security over a non-server delegate (new explicit rejection;
  generator such as `timer:`/`cron:`). Existing unsecured wrapped generators
  keep `Ok(None)`.
- Tests (named in design.md): camel-core classification, non-HTTP transport
  and credential-source capability, and gate tests; camel-master unit tests
  for forwarding on leadership gain/failover/retry/release and setter-before-
  start; camel-test E2E tests over a real staged HTTP delegate (401/200,
  403/200, public unchanged, non-loopback sibling exposure gate).
  `route_compiler_ext_tests.rs` also pins `transport_from_uri` and
  `compile_route_security_plan` for a wrapped `ws:` delegate so the policy
  `AuthContext.transport` is not the HTTP fallback.
- Spec delta (`security-kernel`), ADR-0061 addendum, and master docs.

Explicitly excluded: security declarations on `master:` over non-server
generators (rejected at load; unsecured wrapped generators keep the existing
`Ok(None)` behavior), nested wrapper chains (the immediate-delegate context
cannot resolve a second wrapper's delegate), changes to `camel-api` or
`camel-component-api`, and archive/canonical spec edits.

## Acceptance criteria

- A wrapped `http:` route with an Authenticated-only declaration starts after
  leadership gain, rejects a credential-less request with 401 (body count 0),
  and serves a valid credential with 200 (body count 1).
- A wrapped Authorized policy route denies a denied principal with 403 (body
  count 0) and serves a granted principal with 200 (body count 1).
- A wrapped public route with no security still starts and serves as today.
- A delegate receives the context before start on leadership gain and after
  failover/retry/epoch replacement; a stopped delegate releases its context
  value; no delegate is created before leadership is observed.
- Non-HTTP classification is pinned: wrapped `grpc:` rejects a Cookie source
  and wrapped `ws:` classifies plan and policy transport as `Ws`.
- The exposure gate still applies to a non-loopback wrapped delegate bind.
- Nested chains, over-depth chains, and wrapped non-server security
  declarations fail route load with an error naming the route.
- `cargo test -p camel-master`, `cargo test -p camel-core --lib --features
  test-support`, `cargo test -p camel-test --test master_wrapped_security_test`,
  and `bash scripts/gates-local.sh` pass.

## Risk budget

Forwarding reuses the existing `SecurityContext` contract; no new security
types or API changes. The main risk is applying the context to a delegate at
the wrong lifecycle point, bounded by unit tests proving ordering, fresh
clones across failover, and release on stop.
