# Proposal: embedding-auth-dispatch

## Why

The public embedding API `DefaultRouteController::compile_route_definition`
and `compile_route_definition_with_generation` return a processor pipeline
that does NOT enforce dispatch authentication. An embedder that compiles an
`Authenticated` route (authenticator declared, provider registry attached,
no `security_policy`) gets a pipeline that runs every step of an exchange
carrying no kernel-minted carrier. The managed lifecycle is unaffected: the
controller path classifies the route at staging
(`compile_route_security_plan`, `route_controller.rs:729`) and denies
carrier-less dispatches (`strict_dispatch_denies`). The compile-only path
never classifies and never gates — it silently degrades a security-declared
route to an unguarded pipeline, violating the security-kernel canon
("missing wiring never degrades to Public"; fail-closed principal
enforcement).

**Probe (red on main `1b98e9925`)**: `crates/camel-core/tests/embedding_dispatch_auth_test.rs`
— both entry points compile an `Authenticated` route and the returned
pipeline RUNS a carrier-less exchange (0 passed / 2 failed, panic: "the
compiled pipeline RAN an exchange with no kernel carrier"). Reproduced;
bd `rc-4y3th` stays open (the mission never closes it).

## What Changes

- The two PUBLIC embedding constructors (`compile_route_definition`,
  `compile_route_definition_with_generation`) classify their route through
  the SAME `compile_route_security_plan` classifier the managed path uses
  (single source, no duplicated classifier, same empty-provider-view
  fallback).
- Those two constructors attach a dispatch gate OUTERMOST on the returned
  pipeline (before the route error handler, unit-of-work hooks, and every
  step): a non-`Public` plan denies exchanges without a valid kernel
  carrier (`camel_auth::enforce_dispatch` — the same check the controller
  dispatch path runs) as a raw error returned to the caller. `Public` and
  non-consumer routes gain no gate.
- The internal managed hot-reload swap constructors are EXPLICITLY
  unchanged (no pipeline-carried gate) so swapped pipelines stay consistent
  with the route's managed plan; controller dispatch remains the sole
  swap-path denial point. Native regression required.
- Public API surface is UNCHANGED (same names, signatures, return types —
  source-compatible). Behavior of the embedding API becomes fail-closed for
  security-declared routes; a route the managed path rejects at
  classification is now also rejected by the embedding compile (same error,
  naming the route). Rustdoc on both methods documents the enforcement.

Excluded: normal `CamelContext` consumer behavior (untouched), the managed
hot-reload swap constructors (explicitly unchanged — see What Changes),
docs/** and ADR edits (master mirror items recorded in design.md), any
other crate (`camel-api` not needed — plan and gate types are already
public or live in camel-core/camel-auth).

## Acceptance criteria

- Red probe tests now pass: both embedding entry points deny a carrier-less
  exchange with `CamelError::Unauthenticated`; step sentinel records no
  invocation; a configured route error handler is never invoked (raw
  denial, not handler-absorbed).
- A carrier minted by the route's provider passes (step sentinel runs); a
  foreign provider's carrier is denied naming the mismatch; a Public route
  and a non-consumer route are unaffected; an `Authorized` route denies
  carrier-less AND foreign-carrier exchanges before policy evaluation
  (policy sentinel unevaluated).
- Managed hot-reload swap semantics unchanged: DISCRIMINATING native
  regression — route staged on provider `idp-a`, swap replacement names
  `idp-b`, an `idp-a` carrier still executes after the swap.
- Readiness isolation proven: with NO configured error handler and a
  never-ready or err-ready first step, the carrier-less denial returns
  `Unauthenticated` immediately; the step is neither polled nor called
  (gate `poll_ready` never forwards downstream readiness).
- Classification is shared: embedding compile and managed staging produce
  identical plans (same function; proof test), and embedding compile
  rejects classification failures exactly like `add_route`.
- Controller path unchanged: existing security/plan/staging tests stay
  green; `kernel_fail_closed_test` semantics intact (Docker lane
  CI-owned if not runnable locally — noted deferred-to-CI).
- Compatibility classification stated: non-breaking API surface, behavioral
  security fix (see design.md).

## Risk budget

Acceptable: embedding-compile rejections for routes the managed path
already rejects (fail-closed alignment, error names the route); managed
pipelines gain no pipeline-carried gate (swap constructors stay gate-free),
so managed dispatch behavior is byte-for-byte unchanged.
Out of bounds: changing `AccessMode` semantics, touching the transport
carrier-minting boundary, new public API surface, weakening any existing
denial.
