# Proposal: intercept-dynamic-sends

## Why

Route send-point interception (`InterceptRules`: `SkipTo` substitutes the
resolved URI, `DivertCopyTo` composes a copy stage in front of the real
producer) is applied at compile time for static sends only
(`BuilderStep::To` and `BuilderStep::LayeredTo` in
`crates/camel-core/src/lifecycle/adapters/step_compilers/endpoints.rs`).
Dynamic send steps — `DynamicRouter`, `DeclarativeDynamicRouter`,
`RoutingSlip`, `DeclarativeRoutingSlip`, `RecipientList`,
`DeclarativeRecipientList` — compile their URI resolution into a runtime
resolver closure built by
`crates/camel-core/src/lifecycle/adapters/endpoint_resolver_factory.rs`
(`make_endpoint_resolver`). That closure never consults the frozen
intercept rules, so a dynamic send to an intercepted URI bypasses the rule
silently: the exchange reaches the real endpoint even though the operator
configured `SkipTo`/`DivertCopyTo` for it. A test-time interception seam
(bd rc-mls8t, e_opus-verified) that silently routes to the production
destination is worse than no interception: assertions on the `mock:` target
record nothing while the real endpoint is hit.

## What Changes

- `make_endpoint_resolver` gains the frozen `InterceptRules` as a
  parameter; the six construction sites in `step_compilers/routing.rs`
  thread `ctx.intercept.clone()` through. The factory stays the single
  canonical construction path (no new resolver builders).
- Dynamic sends honor `SkipTo`: the resolver substitutes the rule target
  for the request URI before any parsing or component resolution — same
  single-lookup, no-recursion semantics as the static `To` path.
- Dynamic sends reject `DivertCopyTo` with a deterministic, loud send-time
  error (a resolved error processor, not a `None` resolution — a `None`
  would ride the step's `ignore_invalid_endpoints` tolerance instead of
  stating the interception contract, and its error path renders the URI
  through the fail-closed redactor). Rationale: runtime composition cannot
  reproduce the static divert's shared admission gate and shutdown-drain
  lifecycle, which live in the compile path.
- Static send behavior is unchanged. No other crate changes.
- Spec: `route-interception` canon states the Skip requirement
  send-point-generically but never names dynamic sends; a minimal delta
  scopes Skip to the enumerated send points (static `to`/`to_layered` and
  the six resolver-backed dynamic steps) and scopes Divert to static `to`
  with a loud dynamic-send rejection scenario.
- Docs: one-sentence scope update in `crates/camel-core/CONTEXT.md`
  (interception entry enumerates send-point scope today).

## Acceptance criteria

- A dynamic send (RecipientList, RoutingSlip, DynamicRouter — declarative
  and builder forms as applicable) whose runtime-evaluated URI matches an
  intercepted URI routes to the `SkipTo` `mock:` target and never creates
  or calls the real endpoint.
- A non-matching dynamic URI is unaffected.
- A dynamic send whose URI matches a `DivertCopyTo` rule fails that
  recipient deterministically with an error naming the unsupported action
  and identifying the URI through the fail-closed redactor (per-recipient,
  riding the step's recipient-error policy); the real endpoint receives
  nothing and no copy is produced.
- Existing static interception tests stay green; test counts recorded
  before/after.
- `openspec validate intercept-dynamic-sends --type change` passes.

## Risk budget

Acceptable: resolver signature change inside camel-core (single caller
file + factory tests). Out of bounds: changing the `EndpointResolver` type
in camel-api, touching camel-processor service internals, adding a
recursion/multi-lookup semantics change to any send path, docs/**.

## Affected crates

- `camel-core`: resolver factory, routing compilers, intercept-adjacent
  tests. bd: rc-mls8t.
