# Design: auth-route-audience-issuer

## Probe P-28 (red evidence)

Initial probe (before fix): `crates/camel-bundles/tests/route_audience_issuer_probe.rs`
(`cargo test -p camel-bundles --features security --test
route_audience_issuer_probe`), run 2027-01-01 with
`CARGO_TARGET_DIR=/home/shared/tmp/auth-route-audience-issuer/target`:
`test result: FAILED. 0 passed; 1 failed` — panicked at
`route_audience_issuer_probe.rs:88`:
`native credential with empty principal audience must NOT satisfy audiences
[x]; got Ok`. YAML with `provider: native` + `audiences: [x]` compiles today
and the native credential (principal audience `[]`) is accepted. #28 is
config-reachable; no validator rejects it.

The probe test was then rewritten to the compiled/staged server-route proof
and re-run BEFORE any implementation change. `crates/camel-bundles/tests/route_audience_issuer_probe.rs`
now parses a server YAML route (`from: http://127.0.0.1:0/api`), stages it
through `DefaultRouteController`, and a probe `http` consumer captures the
`SecurityContext` (compiled plan + providers). Run 2027-01-01:

- `staged_yaml_native_audiences_rejects_empty_audience_credential`: FAILED
  at `route_audience_issuer_probe.rs:220`:
  `native credential with empty principal audience must NOT satisfy audiences
  [x]; got Ok` — staging compiled `Authorized` with binding `{issuers: [],
  audiences: ["x"]}` and the empty-audience native credential authenticated.
- `staged_yaml_native_audiences_accepts_matching_audience_credential`:
  FAILED at `route_audience_issuer_probe.rs:289`:
  `empty principal audience must be rejected against audiences [x]` — the
  matching-audience credential authenticates `Ok, subject match-user`, and
  the empty-audience credential from the same store is ALSO accepted today
  (red). After the fix the matched credential stays `Ok` and the empty one
  is rejected.

Test fixture details: first test uses
`build_security_compile_context_from_config` over `[security.native]`
(`bearer_token = "dev-token"`, roles `admin`); second builds a
`SecurityCompileContext` with a `StaticTokenAuthenticator` over two
principals (audience `["x"]`, audience `[]`, issuer `"native"`) plus the
native reservation binding `{issuers: [], audiences: []}`.

## Facts the implementation builds on

- `AuthnRequest` (`camel-auth/src/token_authenticator.rs`): `token: &str`,
  `audiences: &[String]`, `accepted_issuers: &[String]`,
  `transport: TransportId`.
- `Principal` (`camel-api/src/security_policy.rs`): `issuer: String`,
  `audience: Vec<String>`. Intersection is
  `principal.audience.iter().any(|a| audiences.contains(a))`; issuer match is
  `accepted_issuers.iter().any(|i| i == &principal.issuer)`.
- `compile_route_security_plan` (`camel-core/.../route_security.rs`):
  `declared` is `policy.is_some() || security_provider().is_some() ||
  security_authenticator().is_some()`; an audience-only definition falls
  through to `Public` (`:300-322`). Binding: `Some(audiences)` →
  `{issuers: entry.audience_binding.issuers.unwrap_or_default(), audiences}`;
  `None` → `entry.audience_binding.clone()`.
- JWT replacement: `impl<T: JwtValidator> TokenAuthenticator` delegates when
  both sets are empty; otherwise `validate_signature` (signature-only,
  `validate_aud=false`, `validate_nbf=true`) then request issuer/audience
  checks. `LocalJwtValidator::validate` enforces constructor-fixed sets.
- Native registration (`camel-bundles/src/security_boot.rs`):
  `resolve_authenticators` pushes `("native", native_authenticator)` with
  `native_binding() = {issuers: [], audiences: []}` (exempt from
  `ensure_jwt_binding_complete`). `native_principal` has empty `audience`,
  `issuer` defaults to `"native"`. `StaticTokenAuthenticator` implements only
  `authenticate_bearer`.
- Kernel (`camel-auth/src/kernel.rs`): `kernel_authenticate` resolves the
  provider, builds binding as `plan.audience_binding.or(entry.audience_binding)`
  today, consults `AuthnCacheKey::new(provider_ref, audiences, issuers,
  plan.transport, &token)` (SHA-256 token hash; denials never cached), calls
  `entry.authenticator.authenticate(AuthnRequest)`, mints
  `AuthenticatedPrincipal { principal, provider_id }`. `install_carrier`
  stores it under `KERNEL_PRINCIPAL_KEY`. `enforce_dispatch` checks
  `Public` passthrough, carrier presence, then `plan.provider_ref ==
  Some(carrier.provider_id())`. Call sites: `route_security.rs`
  `DispatchPlanGateService::call` and `route_controller_trait.rs:157`.
- Staging: `DefaultRouteController::add_route` compiles the plan;
  `start_route` calls `deliver_security_context`, which delivers policy +
  providers + `plan` via `Consumer::set_security_context`.

## Decisions

- **Task 1 (#28).** Trait default `TokenAuthenticator::authenticate`: if
  either request set is non-empty → `CamelError::Unauthenticated(
  "authenticator does not support request-scoped audience/issuer
  constraints")`; else delegate to `authenticate_bearer`.
  `StaticTokenAuthenticator::authenticate` overrides: both sets empty →
  delegate; otherwise `authenticate_bearer` lookup then accepted-issuer
  match (`Unauthenticated("token issuer {:?} not in accepted set")`) and
  audience intersection (`Unauthenticated("token audience {:?} not in
  accepted set")`). Overrides are responsible for enforcing constraints or
  rejecting; the kernel does not re-check a returned principal.
- **Task 2 (#27).** `compile_route_security_plan`:
  `security_audiences() == Some([])` → `CamelError::RouteError("route
  '{route_id}': security audiences override must not be empty")`, mirroring
  `yaml.rs:817`.
- **Task 2b (audience-only route).** `declared` includes
  `definition.security_audiences().is_some()`: an audience override alone is
  a security declaration and never classifies `Public`. A definition with
  only the override and no provider field resolves the sole registered
  provider implicitly and compiles `Authenticated` with the override
  binding; zero or ambiguous providers fail compilation naming the route.
  Cover with `compilation_audience_override_alone_is_not_public` (positive
  fixture has NO explicit provider on the definition).
- **Task 3 (#30).** (a) Override against `entry.audience_binding == None` →
  `CamelError::RouteError("route '{route_id}': audience override requires a
  provider audience binding")`. With a binding present the plan carries its
  issuers verbatim and the override audiences; the native reservation
  binding `{[], []}` stays legal at compile time and is enforced at
  authentication by Task 1. (b) JWT blanket impl: in replacement mode, if
  exactly one dimension is empty, fail closed with `CamelError::Unauthenticated(
  "JWT request-scoped authentication requires both audiences and accepted
  issuers")` **before** calling `validate_signature`; both non-empty runs
  signature + both checks; both empty delegates to `validate`.
- **Task 4 (#26) — mandatory.** Single binding identity = `plan.audience_binding`.
  `kernel_authenticate` stops falling back to `entry.audience_binding`. A
  public caller may still hand-build a plan with `audience_binding: None`
  while the provider entry declares a binding; that mismatch is rejected
  fail-closed BEFORE cache lookup with `CamelError::Unauthenticated("plan for
  provider '{provider_ref}' has no audience binding but the provider
  declares one")`. Otherwise the request constraints and the cache key come
  from `plan.audience_binding` and the minted carrier is
  `AuthenticatedPrincipal { principal, provider_id, audience_binding:
  plan.audience_binding.clone() }`; `AuthenticatedPrincipal` exposes
  `pub fn audience_binding(&self) -> Option<&AudienceBinding>`.
  `enforce_dispatch` requires provider equality AND
  `carrier.audience_binding() == plan.audience_binding.as_ref()`, else
  `Unauthenticated("principal audience binding {:?} does not satisfy route
  audience binding {:?}")`. The authn cache key preserves the dispatch
  distinction between an absent binding and a present empty binding
  (``{issuers: [], audiences: []}``): `AuthnCacheKey` gains
  `binding_present: bool` and a `for_binding(provider, Option<&AudienceBinding>,
  transport, token)` constructor used by the kernel (the existing five-arg
  `new` keeps its signature for direct key tests, defaulting
  `binding_present: true`). A warm hit returns the principal minted under
  that exact key, carrying the same binding identity. Test fixture note: the
  authn-cache tests' `CountingAuthenticator` only implements
  `authenticate_bearer`; after Task 1's trait-default change the scoped
  requests in `cache_separates_providers`, `cache_separates_bindings` and the
  warm-hit regression would be rejected. Add a counting fixture
  (`ScopedCountingAuthenticator { count, principal }`) that overrides
  `authenticate`: it increments the counter and enforces the request's
  audiences/accepted issuers against its configured principal (empty sets
  accept), so the existing cache assertions keep working with a
  constraint-enforcing authenticator.

## Regression matrix (function / fixture / action / assertion)

- `camel-auth::token_authenticator::tests::trait_default_rejects_request_scoped_constraints`
  — `OnlyBearer` (only `authenticate_bearer`); call `authenticate` with
  audiences `["api"]` and separately issuers `["https://a"]`; assert
  `Err(Unauthenticated)` with exact message `authenticator does not support
  request-scoped audience/issuer constraints` in both directions.
- `...::trait_default_delegates_when_sets_empty` — same fixture, empty sets;
  assert `Ok` with subject `user1`.
- `...::jwt_replacement_one_empty_dimension_fails_closed_without_signature_validation`
  — `CountingValidator` implements `JwtValidator`, `validate_signature`
  increments an `AtomicUsize`; call `authenticate` with (audiences `[api]`,
  issuers `[]`) and (audiences `[]`, issuers `[https://a]`); assert both
  `Err(Unauthenticated)` and counter `== 0`. (Replaces
  `empty_issuers_accepts_any`; `default_delegation_backcompat` is rewritten
  to the fail-closed contract.)
- `camel-auth::native_auth::tests::static_authenticator_rejects_empty_principal_audience`
  — native store principal audience `[]`; `authenticate(audiences ["x"])`;
  assert `Err(Unauthenticated)` message contains `audience`.
- `...::static_authenticator_accepts_matching_principal_audience` — principal
  audience `["x"]`; `audiences ["x"]` → `Ok`; `audiences ["y"]` →
  `Err(Unauthenticated)`.
- `...::static_authenticator_enforces_accepted_issuers` — principal issuer
  `native`; `accepted_issuers ["native"]` → `Ok`; `["other"]` →
  `Err(Unauthenticated)` message contains `issuer`.
- `...::static_authenticator_empty_constraints_delegate_to_bearer` — both
  sets empty → `Ok`.
- `camel-core::...::compile_route_security::compilation_empty_route_audiences_override_fails`
  — http def with `with_security_audiences(vec![])`, resolvable provider
  binding; assert `Err(RouteError)` message contains the route id and
  `audiences`.
- `...::compilation_route_audiences_override_without_provider_binding_fails`
  — http def with override and provider `audience_binding: None`; assert
  `Err(RouteError)` contains route id and `audience binding`.
- `...::compilation_audience_override_alone_is_not_public` — http def with
  ONLY `.with_security_audiences(["x"])` (no provider field, no policy) over
  a registry with ONE provider (`idp-a`, binding `{issuers: ["https://a"],
  audiences: ["api"]}`); assert the plan is `AccessMode::Authenticated`,
  `provider_ref == Some("idp-a")`, `audience_binding == Some({issuers:
  ["https://a"], audiences: ["x"]})`; with zero providers assert
  `Err(RouteError)` naming the route (never `Public`).
- `...::compilation_route_audiences_override_preserves_native_empty_issuers`
  — provider binding `{[], []}` + override `["x"]`; assert plan binding
  `{issuers: [], audiences: ["x"]}` (compile Ok).
- `camel-core::...::route_security_tests::compile_route_definition_two_pipelines_same_provider_different_audiences_denies_cross_binding_carrier`
  — registry provider `idp-a` binding `{issuers: ["https://a"], audiences:
  ["aud-a"]}`, `StubAuth` overriding `authenticate` to grant; compile def A
  (provider binding) and def B (`with_security_audiences(["aud-b"])`) via
  `DefaultRouteController::compile_route_definition`; mint a carrier for A
  via `kernel_authenticate(plan_A)`; dispatch through B: assert
  `Err(Unauthenticated)` message contains `audience binding` and B's step
  sentinel count 0; dispatch through A: `Ok`, count 1.
- `camel-auth::authn_cache::tests::warm_cache_hit_carries_minted_binding_identity`
  — registry with `AuthnCache` + `ScopedCountingAuthenticator` (call counter,
  principal matching `aud-a`); `kernel_authenticate(plan_A)` twice (plan
  binding `{issuers: ["https://a"], audiences: ["aud-a"]}`); assert
  authenticator call count `== 1` (proves the warm hit — `cache.len()` alone
  is insufficient), the returned carrier's `audience_binding()` equals the
  minted binding, `enforce_dispatch(plan_A)` `Ok`, and
  `enforce_dispatch(plan_B)` (audiences `"aud-b"`) `Err(Unauthenticated)`
  mentioning the audience binding.
- `...::cache_key_distinguishes_absent_binding_from_empty_binding` — provider
  entry binding `None`; authenticate with `plan` binding `None` and with
  `plan` binding `Some({issuers: [], audiences: []})`; assert authenticator
  call count `== 2` and `cache.len() == 2` (distinct keys despite empty
  sets).
- `...::absent_plan_binding_against_bound_provider_rejects_before_cache_hit`
  — build registry with `AuthnCache` + `ScopedCountingAuthenticator`; first
  authenticate an unbound plan against provider `idp-a` with entry binding
  `None` (assert `Ok`, call count `1`, `cache.len() == 1`); re-register
  `idp-a` on the SAME registry with binding `Some(binding)`; repeat the
  identical unbound request; assert `Err(Unauthenticated)` naming the
  missing audience binding, call count still `1` (no additional authenticator
  call) and `cache.len() == 1` — proving the guard runs before cache lookup
  (a post-lookup guard would have returned the cached unbound principal).
- `camel-bundles::tests::route_audience_issuer_probe::staged_yaml_native_audiences_rejects_empty_audience_credential`
  and `...::staged_yaml_native_audiences_accepts_matching_audience_credential`
  — fixtures/assertions as in Probe P-28 above.
- `camel-auth::authn_cache` tests stay green unchanged.

## Affected crates

- `camel-auth`: `token_authenticator.rs`, `native_auth.rs`, `kernel.rs`,
  `authn_cache.rs` (key gains `binding_present` + `for_binding`; existing
  key tests stay green) + unit tests.
- `camel-core`: `route_security.rs` (+ `route_compiler_ext_tests.rs`,
  `route_security_tests.rs`).
- `camel-bundles`: `tests/route_audience_issuer_probe.rs` (cfg `security`);
  `security_boot.rs` only if a fixture helper is needed.
- `camel-dsl`: no production change (empty-audience rule already at
  `yaml.rs:817`).
- `camel-ws` (AMENDMENT 1): `src/lib.rs` `AuthSnapshot` uses the plan's
  `audience_binding` as the single binding identity (drops the provider-entry
  fallback; binding presence distinguishes `None` from `Some(empty)`; a
  plan-absent + bound-provider context yields an absent snapshot / fails
  closed); `tests/ws_connection_lifetime_test.rs` fixtures migrated to
  contract-consistent contexts and the tightening test rewritten preserving
  the 1008 assertions. Spec delta added under `specs/ws-component/`.

## Architecture boundaries

Enforcement stays in the Services `camel-auth` kernel; plan compilation stays
in Runtime adapters; `camel-api` types are untouched. No component rule or
DSL surface changes beyond the new compile rejections.

## Alternatives considered

- Rejecting `provider: native` + `audiences` at YAML load: rejected; a native
  credential may carry an audience, failing closed at authentication covers
  every authenticator including third-party ones.
- Keeping the provider-entry binding fallback in `kernel_authenticate`:
  rejected; it gives authentication and dispatch different binding
  identities, and compiled plans already copy the provider binding.
- Forbidding an empty issuer set on every plan binding: rejected; the native
  reservation binding legitimately has no issuers and enforcement is the
  authenticator's contract (JWT replacement refuses incomplete sets).
