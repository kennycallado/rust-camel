# Proposal: auth-route-audience-issuer

## Why

Three defects let a server route accept a credential that does not satisfy the
route's declared audience/issuer constraint (GitHub AI Scan alerts #28, #27,
#30; bd `rc-sit5f`; e_opus ruling 2026-12-30 §T2). ADR-0032 and the
security-kernel fail-closed rule require that declared security never
downgrades:

- **#28**: `StaticTokenAuthenticator` (native) inherits the trait-default
  `authenticate`, which drops the route's `audiences` and `accepted_issuers`.
  A YAML route with `provider: native` and `audiences: [x]` accepts any valid
  native credential. The same default applies to every third-party
  `TokenAuthenticator`.
- **#27**: `compile_route_security_plan` accepts `security_audiences() ==
  Some([])` and compiles an audience binding with an empty audience set, so
  a route that declares an audience override ends up with no audience check.
- **#30**: an embedded JWT provider without an audience binding plus a route
  audience override compiles `{issuers: [], audiences: [x]}`; the JWT
  replacement path then runs signature-only validation with no issuer check.

The ruling also records #26 (defense in depth, P3; mandatory in this mission
per owner scope): `enforce_dispatch` compares only `provider_id`, so a carrier
minted for one compiled pipeline passes at another pipeline of the same
provider with different audiences.

## What Changes

Included:

- Trait-default `TokenAuthenticator::authenticate` fails closed when either
  request-scoped set is non-empty; `StaticTokenAuthenticator` overrides it and
  enforces audience intersection and accepted-issuer match.
- Plan compilation rejects an empty route audience override, rejects an
  audience override against a provider without an audience binding
  (route-naming `RouteError`), and treats an audience override alone as a
  security declaration so it can never classify `Public`.
- `JwtValidator` replacement mode fails closed BEFORE signature validation
  when exactly one dimension is empty (never signature-only without both
  issuer and audience pinned).
- #26 (mandatory): the plan's `audience_binding` is the single binding
  identity for authentication requests, the authn cache key, the minted
  carrier, and `enforce_dispatch` (provider equality AND binding equality).
  The authn cache key gains a binding-presence bit (`AuthnCacheKey::for_binding`)
  so an absent binding and a present empty binding never collide, and
  `kernel_authenticate` rejects a plan with an absent binding against a
  provider declaring one before cache lookup. The WebSocket component's
  `AuthSnapshot` aligns to the same plan-only binding identity (no provider
  fallback, inconsistent context fails closed).
- Spec deltas in the `security-kernel` (unchanged from its blessing) and
  `ws-component` domains (AMENDMENT 1 scope: WS effective-binding and recheck
  semantics).

Excluded: config-built JWT binding completeness (unchanged), authn-cache
values/TTL/eviction shape (only the key's binding-presence bit is in scope),
container/http/wasm/file/processor alerts from the same scan (separate
missions).

## Acceptance criteria

- A native-credential request with an empty principal audience is rejected
  against a staged server route declaring `audiences: [x]`; a matching
  audience is accepted.
- A route with an empty embedded audience override fails compilation naming
  the route; an override without a provider binding fails compilation naming
  the route; an audience-only route is never `Public`.
- A JWT replacement request with exactly one empty dimension fails closed
  without calling signature validation.
- Two compiled pipelines sharing a provider with different audience bindings:
  a carrier minted for A is denied at B (cold path and warm cache hit), and
  the cached carrier records its minted binding.
- An absent plan binding against a provider declaring one is rejected before
  cache lookup (even when an unbound entry is already cached), and the cache
  key distinguishes absent from present-empty bindings.
- authn-cache tests stay green.
- `openspec validate auth-route-audience-issuer --type change --strict
  --json` passes.

## Risk budget

Behavior change is limited to the fail-open paths above. Tests that encoded
the old fail-open behavior (`default_delegation_backcompat`,
`empty_issuers_accepts_any`) are updated to assert the fail-closed contract.
Dropping the provider-entry binding fallback in `kernel_authenticate` is safe:
every compiled plan carries a binding when the provider has one, and manual
test plans pair `audience_binding: None` with providers that also have none.
No canonical `openspec/specs/**` edits in this change.
