# Tasks: auth-route-audience-issuer

Single phase (4 defects in one subsystem: auth constraint enforcement).

## camel-auth

### Task 1.1: #28 — trait-default fail-closed `authenticate` and `StaticTokenAuthenticator` override

**Files:**
- `crates/services/camel-auth/src/token_authenticator.rs` (modified)
- `crates/services/camel-auth/src/native_auth.rs` (modified)
- `crates/services/camel-auth/src/authn_cache.rs` (modified — test fixture only)

**Steps:**
1. In `token_authenticator.rs`, change the `TokenAuthenticator::authenticate`
   trait default body: when `!req.audiences.is_empty() || !req.accepted_issuers.is_empty()`
   return `Err(CamelError::Unauthenticated("authenticator does not support request-scoped audience/issuer constraints".to_string()))`;
   otherwise delegate to `self.authenticate_bearer(req.token).await`.
1b. In `authn_cache.rs` tests, add
   `ScopedCountingAuthenticator { count: AtomicUsize, principal: Principal }`
   whose `TokenAuthenticator::authenticate` override increments `count` and
   enforces the request-scoped sets against `principal` (issuer match when
   `accepted_issuers` non-empty, audience intersection when `audiences`
   non-empty, empty sets accept), returning `Ok(principal.clone())` on a match
   and `Err(CamelError::Unauthenticated)` naming the mismatching set on a
   mismatch. Migrate `cache_separates_providers` (principal issuer
   `"https://a"`, audience `["api"]`) and `cache_separates_bindings` (principal
   issuer `"https://a"`, audiences `["api-a", "api-b"]`) to it now so this
   task's acceptance run stays green; leave `CountingAuthenticator` for the
   unbound-plan tests.
2. In `native_auth.rs`, add `use crate::token_authenticator::AuthnRequest;` and
   in `impl crate::TokenAuthenticator for StaticTokenAuthenticator` add
   `async fn authenticate(&self, req: AuthnRequest<'_>) -> Result<Principal, CamelError>`:
   if `req.audiences.is_empty() && req.accepted_issuers.is_empty()` return
   `self.authenticate_bearer(req.token).await`; else
   `let principal = self.authenticate_bearer(req.token).await?;` then if
   `!req.accepted_issuers.is_empty() && !req.accepted_issuers.iter().any(|i| i == &principal.issuer)`
   return `Err(CamelError::Unauthenticated(format!("token issuer {:?} not in accepted set", principal.issuer)))`;
   then if `!req.audiences.is_empty() && !principal.audience.iter().any(|a| req.audiences.contains(a))`
   return `Err(CamelError::Unauthenticated(format!("token audience {:?} not in accepted set", principal.audience)))`;
   else `Ok(principal)`.
3. In `token_authenticator.rs` tests, replace `default_delegation_backcompat`
   (it asserts the old fail-open delegation with non-empty sets) with
   `trait_default_rejects_request_scoped_constraints` and
   `trait_default_delegates_when_sets_empty` (same `OnlyBearer` fixture).
4. In `native_auth.rs` tests add a helper `req(token, audiences, issuers)` and
   the four tests below.

**Tests:** (executable spec; command `cargo test -p camel-auth --lib`)
- `trait_default_rejects_request_scoped_constraints`: fixture `OnlyBearer`
  implementing only `authenticate_bearer` (returns `test_principal()`);
  action `authenticate(req("tok", &["api".into()], &[]))` and
  `authenticate(req("tok", &[], &["https://a".into()]))`; assert both
  `Err(CamelError::Unauthenticated(msg))` with
  `msg == "authenticator does not support request-scoped audience/issuer constraints"`.
- `trait_default_delegates_when_sets_empty`: same fixture; action
  `authenticate(req("tok", &[], &[]))`; assert `Ok` with
  `principal.subject == "user1"`.
- `static_authenticator_rejects_empty_principal_audience`: fixture
  `NativeCredentialStore` with plaintext `"native-token"` and principal
  issuer `"native"`, audience `[]`; action `authenticate` with audiences
  `["x"]`, accepted_issuers `[]`; assert `Err(CamelError::Unauthenticated(msg))`
  with `msg.contains("audience")`.
- `static_authenticator_accepts_matching_principal_audience`: fixture
  principal audience `["x"]`; action `authenticate` with audiences `["x"]`
  then `["y"]`; assert first `Ok`, second `Err(CamelError::Unauthenticated)`.
- `static_authenticator_enforces_accepted_issuers`: fixture principal issuer
  `"native"`; action `authenticate` with accepted_issuers `["native"]` then
  `["other"]` (audiences empty); assert first `Ok`, second
  `Err(CamelError::Unauthenticated(msg))` with `msg.contains("issuer")`.
- `static_authenticator_empty_constraints_delegate_to_bearer`: fixture
  principal audience `[]`; action `authenticate` with both sets empty; assert
  `Ok` with `subject == "svc-account"`.

**Acceptance:**
- `cargo test -p camel-auth --lib` exits 0.
- `cargo test -p camel-auth` (declared local lane) exits 0.
- `cargo clippy -p camel-auth --all-targets -- -D warnings` exits 0.
- `cargo fmt --check` on touched files exits 0.

- [x] 1.1

### Task 1.2: #30b — `JwtValidator` replacement mode fails closed on one empty dimension before signature validation

**Files:**
- `crates/services/camel-auth/src/token_authenticator.rs` (modified)

**Steps:**
1. In `impl<T: JwtValidator> TokenAuthenticator for T::authenticate`, after
   the both-sets-empty delegation and BEFORE `validate_signature`, add:
   `if req.audiences.is_empty() || req.accepted_issuers.is_empty()` → return
   `Err(CamelError::Unauthenticated("JWT request-scoped authentication requires both audiences and accepted issuers".to_string()))`.
2. Replace the existing `empty_issuers_accepts_any` test (it asserts the old
   fail-open issuer-wildcard behavior) with the
   `jwt_replacement_one_empty_dimension_fails_closed_without_signature_validation`
   test below. Keep the other existing JWT replacement tests unchanged
   (`issuer_not_accepted_rejects`, `audience_mismatch_rejects`,
   `request_audience_overrides_constructor_default`,
   `empty_constructor_audience_fails_closed`,
   `empty_constructor_issuer_fails_closed`,
   `empty_constructor_audience_replaced_by_request_audiences`).
3. Add fixture `CountingValidator` in the test module: implements
   `JwtValidator`; `validate` returns `Ok(counting_principal())` where
   `counting_principal()` is a `Principal` with issuer `"https://a"`,
   audience `["api"]`, subject `"svc-user"`; `validate_signature` increments
   an `AtomicUsize` and returns `Ok(counting_principal())`.

**Tests:** (executable spec; command `cargo test -p camel-auth --lib`)
- `jwt_replacement_one_empty_dimension_fails_closed_without_signature_validation`:
  fixture `CountingValidator`; action `authenticate` with (audiences
  `["api"]`, issuers `[]`) and separately (audiences `[]`, issuers
  `["https://a"]`); assert both `Err(CamelError::Unauthenticated(_))` whose
  message contains `"both audiences and accepted issuers"`, and
  `validate_signature` call counter `== 0` in both cases.
- `jwt_replacement_validates_when_both_dimensions_present`: fixture
  `CountingValidator`; action `authenticate` with audiences `["api"]` and
  issuers `["https://a"]`; assert `Ok(principal)` with
  `principal.subject == "svc-user"` and `principal.issuer == "https://a"`,
  and `validate_signature` call counter `== 1`.
- `jwt_replacement_empty_sets_delegate_to_full_validation`: fixture
  `MockValidator`; action `authenticate` with empty sets; assert the result
  equals `authenticate_bearer` (`Ok`).

**Acceptance:**
- `cargo test -p camel-auth --lib` exits 0.
- `cargo test -p camel-auth` (declared local lane) exits 0.
- `cargo clippy -p camel-auth --all-targets -- -D warnings` exits 0.
- `cargo fmt --check` on touched files exits 0.

- [x] 1.2

### Task 1.3: #26 — single binding identity in kernel + binding-presence cache key

**Files:**
- `crates/services/camel-auth/src/kernel.rs` (modified)
- `crates/services/camel-auth/src/authn_cache.rs` (modified)

**Steps:**
1. In `kernel.rs`: extend `AuthenticatedPrincipal` with
   `audience_binding: Option<AudienceBinding>` (import `AudienceBinding` from
   `camel_api::security_policy`); change `mint` to
   `fn mint(principal: Principal, provider_id: String, audience_binding: Option<AudienceBinding>)`;
   add `pub fn audience_binding(&self) -> Option<&AudienceBinding>`.
2. In `kernel_authenticate`, after resolving `entry` and BEFORE the authn
   cache lookup: match `(&plan.audience_binding, &entry.audience_binding)`;
   if `(None, Some(_))` return
   `Err(CamelError::Unauthenticated(format!("plan for provider '{provider_ref}' has no audience binding but the provider declares one")))`.
   Then derive `audiences`/`issuers` only from `plan.audience_binding`
   (remove the `.or(entry.audience_binding.as_ref())` fallback), build the
   cache key with `AuthnCacheKey::for_binding(provider_ref, plan.audience_binding.as_ref(), plan.transport, &credentials.token)`
   (both lookup and insert), and call
   `AuthenticatedPrincipal::mint(principal, provider_ref.to_string(), plan.audience_binding.clone())`.
3. In `enforce_dispatch`: after the provider equality check, compare
   `carrier.audience_binding() != plan.audience_binding.as_ref()` and return
   `Err(CamelError::Unauthenticated(format!("principal audience binding {:?} does not satisfy route audience binding {:?}", carrier.audience_binding(), plan.audience_binding)))`.
4. In `authn_cache.rs`: add `binding_present: bool` to `AuthnCacheKey`;
   keep `new(provider, audiences, issuers, transport, token)` with
   `binding_present: true`; add
   `pub fn for_binding(provider: &str, binding: Option<&AudienceBinding>, transport: TransportId, token: &str) -> Self`
   (present=true and binding's audiences/issuers when `Some`; present=false
   and empty sets when `None`); add `.field("binding_present", &self.binding_present)`
   to the manual `Debug`.
5. In `authn_cache.rs` tests use the `ScopedCountingAuthenticator` fixture
   added in Task 1.1 (which already migrated `cache_separates_providers` /
   `cache_separates_bindings`) for the warm-hit test below; leave
   `CountingAuthenticator` for the unbound-plan tests. Keep all existing cache
   assertions.

**Tests:** (executable spec; command `cargo test -p camel-auth --lib`)
- `warm_cache_hit_carries_minted_binding_identity`: registry with
  `AuthnCache` + `ScopedCountingAuthenticator` (principal issuer
  `"https://a"`, audience `["aud-a"]`), provider `idp-a` binding
  `{issuers: ["https://a"], audiences: ["aud-a"]}`; action call
  `kernel_authenticate(&plan_a, &registry, &credentials("tok"))` twice where
  `plan_a` carries the same binding; assert authenticator call count `== 1`,
  returned carrier's `audience_binding() == Some(&binding_a)`,
  `enforce_dispatch(&plan_a, &exchange_with_carrier)` `Ok`, and
  `enforce_dispatch(&plan_b, &exchange_with_carrier)` with `plan_b` binding
  audiences `["aud-b"]` returns `Err(CamelError::Unauthenticated(msg))` with
  `msg.contains("audience binding")`.
- `cache_key_distinguishes_absent_binding_from_empty_binding`: provider
  `idp-a` with `audience_binding: None`; action authenticate `plan` with
  binding `None` and `plan` with binding `Some({issuers: [], audiences: []})`;
  assert authenticator call count `== 2` and `cache.len() == 2`.
- `absent_plan_binding_against_bound_provider_rejects_before_cache_hit`:
  registry with `AuthnCache` + counting authenticator, provider `idp-a`
  binding `None`; first `kernel_authenticate(unbound_plan, "tok")` → assert
  `Ok`, call count `== 1`, `cache.len() == 1`; then `registry.register("idp-a", ProviderEntry { authenticator: auth.clone(), audience_binding: Some(binding) })`;
  repeat the identical `kernel_authenticate(unbound_plan, "tok")`; assert
  `Err(CamelError::Unauthenticated(msg))` with
  `msg.contains("no audience binding")`, call count still `== 1`,
  `cache.len() == 1`.
- Existing `cache_key_debug_redacts_token`, `cache_separates_providers`,
  `cache_separates_bindings`, `cache_separates_transports`,
  `denials_not_cached` all pass unchanged in assertions.

**Acceptance:**
- `cargo test -p camel-auth --lib` exits 0.
- `cargo test -p camel-auth` (declared local lane) exits 0.
- `cargo clippy -p camel-auth --all-targets -- -D warnings` exits 0.
- `cargo fmt --check` on touched files exits 0.

- [x] 1.3

## camel-core

### Task 2.1: #27 + #30a + audience-only declaration in plan compilation

**Files:**
- `crates/camel-core/src/lifecycle/adapters/route_security.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_compiler_ext_tests.rs` (modified)

**Steps:**
1. In `compile_route_security_plan`: read
   `let route_audiences = definition.security_audiences();` and include
   `route_audiences.is_some()` in `declared`.
2. If `route_audiences == Some([])` return
   `Err(CamelError::RouteError(format!("route '{route_id}': security audiences override must not be empty")))`.
3. Replace the `audience_binding` match with:
   `Some(audiences)` → match `entry.audience_binding.as_ref()`:
   `None` → `Err(CamelError::RouteError(format!("route '{route_id}': audience override requires a provider audience binding")))`;
   `Some(provider_binding)` → `Ok(Some(AudienceBinding { issuers: provider_binding.issuers.clone(), audiences: audiences.to_vec() }))`;
   `None` (no override) → `Ok(entry.audience_binding.clone())`.
4. Add the four tests below to `route_compiler_ext_tests.rs` using the
   existing `http_def` / `providers` / `allow_policy_config` fixtures.

**Tests:** (executable spec; command `cargo test -p camel-core --lib compile_route_security`)
- `compilation_empty_route_audiences_override_fails`: fixture
  `http_def("empty-aud-override")` with `with_security_policy(allow_policy_config())`,
  `with_security_provider("idp-a")`, `with_security_audiences(vec![])`, registry
  `providers(1, Some(AudienceBinding { issuers: vec!["https://a".into()], audiences: vec!["api".into()] }))`;
  action `compile_route_security_plan`; assert `Err(CamelError::RouteError(msg))`
  with `msg.contains("empty-aud-override") && msg.contains("audiences")`.
- `compilation_route_audiences_override_without_provider_binding_fails`:
  fixture `http_def("no-binding-override")` with policy + provider `idp-a` +
  `with_security_audiences(vec!["x".into()])`, registry `providers(1, None)`;
  assert `Err(CamelError::RouteError(msg))` with
  `msg.contains("no-binding-override") && msg.contains("audience binding")`.
- `compilation_audience_override_alone_is_not_public`: fixture
  `http_def("aud-only").with_security_audiences(vec!["x".into()])` (no
  provider field, no policy) against `providers(1, Some(AudienceBinding {
  issuers: vec!["https://a".into()], audiences: vec!["api".into()] }))`; assert
  `Ok(Some(plan))` with `matches!(plan.access_mode, AccessMode::Authenticated)`,
  `plan.provider_ref.as_deref() == Some("idp-a")`, and
  `plan.audience_binding == Some(AudienceBinding { issuers: vec!["https://a".into()], audiences: vec!["x".into()] })`;
  then the same definition against `providers(0, None)` returns
  `Err(CamelError::RouteError(msg))` with `msg.contains("aud-only")`.
- `compilation_route_audiences_override_preserves_native_empty_issuers`:
  fixture `http_def("native-override")` with policy + provider `idp-a` +
  `with_security_audiences(vec!["x".into()])`, registry
  `providers(1, Some(AudienceBinding { issuers: vec![], audiences: vec![] }))`;
  assert `Ok(Some(plan))` with
  `plan.audience_binding == Some(AudienceBinding { issuers: vec![], audiences: vec!["x".into()] })`.
- Existing `compilation_route_audiences_override_provider` and the other
  compilation tests remain green.

**Acceptance:**
- `cargo test -p camel-core --lib compile_route_security` exits 0.
- `cargo test -p camel-core --lib --features test-support` (declared local lane row) exits 0.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` (declared local lane row) exits 0.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- `cargo fmt --check` on touched files exits 0.

- [x] 2.1

### Task 2.2: #26 cross-binding dispatch test + staged YAML native probe green

**Files:**
- `crates/camel-core/src/lifecycle/adapters/route_security_tests.rs` (modified)
- `crates/camel-bundles/tests/route_audience_issuer_probe.rs` (new)

**Steps:**
1. Leave `StubAuth` untouched in `route_security_tests.rs` (unbound only; it
   keeps implementing only `authenticate_bearer`). Add a scoped counting
   fixture (import `AuthnRequest` from `camel_auth::token_authenticator` for
   the override):
   `struct ScopedCountingStubAuth { count: AtomicUsize, principal: Principal }`
   with `fn new() -> Self` initializing `count: AtomicUsize::new(0)` and
   `principal` = `Principal { subject: "tester", issuer: "https://a",
   audience: vec!["aud-a"], scopes: vec![], roles: vec![], claims: Null }`;
   implement BOTH `authenticate_bearer` (increments `count`, returns
   `principal.clone()`) and `authenticate` (increments `count`, then enforces
   `req.accepted_issuers` against `principal.issuer` and `req.audiences`
   intersection against `principal.audience` when non-empty, returning
   `Ok(principal.clone())` on match and
   `Err(CamelError::Unauthenticated)` on mismatch). Add
   `fn bound_providers(auth: Arc<dyn TokenAuthenticator>, cache: Option<Arc<camel_auth::AuthnCache>>) -> Arc<ProviderRegistry>`
   registering `idp-a` with `auth` and binding
   `AudienceBinding { issuers: ["https://a"], audiences: ["aud-a"] }`
   (attaching `cache` via `with_authn_cache` when `Some`), and
   `fn bound_def(route_id: &str, audiences_override: Option<Vec<String>>, calls: &Arc<AtomicUsize>, providers: Arc<ProviderRegistry>, auth: Arc<dyn TokenAuthenticator>) -> RouteDefinition`
   building `http://127.0.0.1:0/aud` with
   `with_security_authenticator(auth)`, `with_security_provider("idp-a")`,
   `with_provider_registry(providers)`; when `audiences_override` is `Some`,
   apply `with_security_audiences`; `calls` is the recording step counter
   (reuse `recording_first_step`).
2. Add the cross-binding test below. `camel-bundles/tests/route_audience_issuer_probe.rs`
   already exists in the worktree (staged server YAML + captured
   `SecurityContext`); verify it compiles and both tests pass after tasks
   1.1-1.3 and 2.1, and keep its explicit
   `Err(CamelError::Unauthenticated(msg))` variant matches at both denial
   sites (tidy unused imports only, never weaken assertions).

**Tests:** (executable spec)
- `compile_route_definition_two_pipelines_same_provider_different_audiences_denies_cross_binding_carrier`
  (`cargo test -p camel-core --lib route_security`): fixture
  `Arc<AuthnCache>` + `Arc<ScopedCountingStubAuth>` (counter starts at 0)
  attached to a registry via `bound_providers`; two defs compiled via
  `DefaultRouteController::compile_route_definition` — `def_a` (provider
  binding `aud-a`) and `def_b` (`with_security_audiences(vec!["aud-b".into()])`)
  both using the same `ScopedCountingStubAuth`;
  `plan_a` is `RouteSecurityPlan { Authenticated, provider_ref: Some("idp-a"), transport: Http, credential_sources: [AuthorizationHeader], audience_binding: Some(AudienceBinding { issuers: vec!["https://a".into()], audiences: vec!["aud-a".into()] }) }`.
  Action: call `kernel_authenticate(&plan_a, &registry, &credentials("tok"))`
  TWICE; assert `scoped.count.load(Ordering::SeqCst) == 1` (second call is a
  warm cache hit) and the second carrier's `audience_binding()` equals `plan_a`'s.
  Install the first (cold) carrier on a fresh exchange and oneshot pipeline
  A: assert `Ok` and A's step counter `== 1`. Install the first carrier on a
  fresh exchange and oneshot pipeline B: assert
  `Err(CamelError::Unauthenticated(msg))` with
  `msg.contains("audience binding")` and B's step counter `== 0`. Install
  the second (warm-hit) carrier on a fresh exchange and oneshot pipeline B:
  assert `Err(CamelError::Unauthenticated(msg))` with
  `msg.contains("audience binding")` and B's step counter still `== 0`.
- `staged_yaml_native_audiences_rejects_empty_audience_credential`
  (`cargo test -p camel-bundles --features security --test route_audience_issuer_probe`):
  staged server YAML parsed+staged; captured plan `Authorized`,
  `provider_ref == Some("native")`, binding `{issuers: [], audiences: ["x"]}`;
  `kernel_authenticate` with `dev-token` → explicit match
  `Err(CamelError::Unauthenticated(msg))` with `msg.contains("audience")`.
- `staged_yaml_native_audiences_accepts_matching_audience_credential`
  (same command): captured plan binding `{issuers: [], audiences: ["x"]}`;
  `kernel_authenticate("match-token")` → `Ok` subject `match-user`;
  `kernel_authenticate("empty-token")` → explicit match
  `Err(CamelError::Unauthenticated(msg))` with `msg.contains("audience")`.

**Acceptance:**
- `cargo test -p camel-core --lib route_security` exits 0.
- `cargo test -p camel-core --lib --features test-support` (declared local lane row) exits 0.
- `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering` (camel-core declared local lane row) exits 0.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` (declared local lane row) exits 0.
- `cargo test -p camel-bundles` (declared local lane) exits 0.
- `cargo test -p camel-bundles --features security` (declared local lane) exits 0.
- `cargo test -p camel-bundles --features security --test route_audience_issuer_probe` exits 0.
- `cargo test -p camel-test --test master_wrapped_security_test` exits 0.
- `cargo clippy -p camel-core -p camel-bundles --all-targets -- -D warnings` exits 0.

- [x] 2.2

## camel-ws

### Task 3.1: align WS AuthSnapshot to plan-only binding identity; migrate fixtures; fail-closed inconsistent context

**Files:**
- `crates/components/camel-ws/src/lib.rs` (modified)
- `crates/components/camel-ws/tests/ws_connection_lifetime_test.rs` (modified)

**Steps:**
1. In `crates/components/camel-ws/src/lib.rs` `AuthSnapshot` (around lines
   1131-1178): add `binding_present: bool`; in `from_context`, remove the
   provider-entry fallback (`plan.audience_binding.as_ref().or(entry.audience_binding.as_ref())`).
   If `plan.audience_binding.is_none() && entry.audience_binding.is_some()`,
   return `None` (inconsistent plan-absent + bound-provider fails closed; the
   upgrade path's `kernel_authenticate` also rejects it). Otherwise derive
   `audiences`/`issuers` from `plan.audience_binding` only and set
   `binding_present = plan.audience_binding.is_some()`. `equivalent` compares
   `binding_present` in addition to `provider_ref`, `Arc::ptr_eq(entry)`,
   `audiences`, `issuers`.
2. In `lib.rs` tests: rewrite `auth_snapshot_normalizes_audience_and_issuer_sets`
   to the plan-only contract — fixture plan binding `Some({audiences:
   ["web","api","web"], issuers: ["iss2","iss1","iss2"]})` with a matching
   provider binding → snapshot sets `{api,web}` / `{iss1,iss2}`; a context
   with plan binding `None` and provider binding `Some({issuers: ["iss"],
   audiences: ["api"]})` → `AuthSnapshot::from_context` returns `None`;
   `None` vs `Some(empty)` with the SAME unbound provider → snapshots are
   not equivalent (binding presence distinguishes them);
   `None`/plan-less/Public → `None`.
   Update `auth_snapshot_pointer_identity` fixtures to pass the same `Some`
   binding to `snapshot_ctx` as the provider registry holds.
3. In `ws_connection_lifetime_test.rs`: change `principal_with_claims` and
   `principal_with_role` to `issuer: "iss"`, `audience: vec!["api".into(),
   "web".into()]` (unbound-binding tests ignore these values; bound fixtures
   need them to satisfy the static authenticator's new request-scoped checks).
4. Migrate every fixture that paired a plan with `audience_binding: None`
   against a bound provider so it is contract-consistent (plan carries the
   binding) and preserve each test's assertions:
   - `ws_effective_audience_binding_tightening_closes_1008` (around line
     1536): rewrite — initial fixture `sec_ctx(plan_with_provider(PROVIDER,
     Some(audience(&["api","web"], &["iss"]))), r1{api,web/iss}, policy)` →
     101; swap to `sec_ctx(plan_with_provider(PROVIDER, Some(audience(&["api"],
     &["iss"]))), r1, policy)` (SAME `r1` registry Arc — the provider entry is
     unchanged, only the plan binding tightens) → close 1008, registry len 0.
     Paired keep-open case: initial plan `Some(audience(&["api","web"],
     &["iss"]))` + r1, swap to a plan with the BYTE-IDENTICAL raw binding
     `Some(audience(&["api","web"], &["iss"]))` and the SAME `r1` Arc →
     `PolicyFingerprint` is unchanged and the snapshot is equivalent (entry
     Arc unchanged), so connection stays registered and the broadcast is
     delivered. Do not vary the raw audience vector in the keep-open case
     (`PolicyFingerprint` compares the raw binding and re-evaluation calls
     `enforce_dispatch` with exact binding equality); set normalization is
     covered separately by `auth_snapshot_normalizes_audience_and_issuer_sets`.
   - `GatedTokenAuthenticator` fixture (around line 556) implements only
     `authenticate_bearer`; add an `authenticate` override that preserves the
     enter/release gate (signal entered, await release) and then enforces the
     request-scoped sets against its `principal` (issuer match and audience
     intersection when non-empty, empty sets accept), returning the principal
     or `Err(CamelError::Unauthenticated)`.
   - `ws_provider_only_change_identical_plan_closes_1008` (around line 1866):
     both contexts use the identical plan `plan_with_provider(PROVIDER,
     Some(audience(&["api","web"], &["iss"])))`; case (a) r1{api,web/iss} →
     r2{api/iss} (entry replacement behind identical plan) → 101 then 1008;
     case (b) r1 initial then in-place `register` with `audience_binding:
     Some(audience(&["api"], &["iss"]))` → 1008.
   - `ws_provider_change_during_auth_refuses_registration` (around line
     1974): initial plan `plan_with_provider(PROVIDER,
     Some(audience(&["api","web"], &["iss"])))` with gated provider binding
     `Some(audience(&["api","web"], &["iss"]))`; during auth re-register with
     `Some(audience(&["api"], &["iss"]))`; assertions stay 101 then 1008 and
     refused registration inserts nothing.
   - `ws_policy_admission_snapshot_mismatch_refuses_registration` (around line
     2173): keep initial plan `None` with unbound provider; the swapped
     stricter plan `Some(audience(&["api"], &["iss"]))` over the same unbound
     provider must remain a snapshot mismatch → 1008 (no change expected;
     re-run to confirm).
   - `ws_provider_change_while_eval_pending_closes_1008` (around line 2555):
     change the in-place provider re-register `audience_binding` from
     `Some(audience(&["api"], &["iss"]))` to `None` so it stays consistent
     with the `authorized_role_plan` (plan binding `None`); the entry Arc
     replacement still triggers the provider-changed 1008 close.
5. In `crates/components/camel-ws/src/lib.rs`, add the admission-snapshot
   gate as a testable helper next to `WsPolicyGate`:
   `fn require_admission_snapshot(ctx: Option<&camel_component_api::SecurityContext>, snapshot: Option<&AuthSnapshot>) -> Result<(), CamelError>`
   returning `Err(CamelError::Unauthenticated("security binding inconsistent".to_string()))`
   when `ctx` has a protected plan (`Authenticated` or `Authorized`) and
   `snapshot` is `None`, and `Ok(())` otherwise (Public plan, plan-less
   context, or a present snapshot). Call it in the upgrade handler after
   computing `auth_snapshot` and BEFORE kernel authentication and any
   registration, mapping `Err` through `ws_upgrade_auth_error` (401), so a
   provider change between snapshot resolution and kernel authentication can
   never admit a `(None, None)` snapshot pair. Public plans and legacy
   plan-less pass-through keep their existing behavior.
6. Add the fail-closed coverage tests below to the `lib.rs` test module
   (the admission check is tested directly, before HTTP error mapping, so
   the test fails when the gate logic is removed; Task 1.3 would otherwise
   reject the same inconsistent context inside the authenticator and mask
   the gate).

**Tests:** (executable spec; command `cargo test -p camel-component-ws`)
- `auth_snapshot_normalizes_audience_and_issuer_sets` (in-src lib test):
  fixture plan binding `Some({["web","api","web"], ["iss2","iss1","iss2"]})`
  with matching provider binding → action `AuthSnapshot::from_context` →
  assert `audiences == BTreeSet{"api","web"}`, `issuers ==
  BTreeSet{"iss1","iss2"}`; fixture plan binding `None` + provider binding
  `Some({issuers: ["iss"], audiences: ["api"]})` → assert
  `AuthSnapshot::from_context` is `None`; `None` vs `Some(empty)` with the
  same unbound provider → assert `!equivalent` both directions (binding
  presence distinguishes them); `None`/plan-less/Public context → assert
  `None`.
- `auth_snapshot_pointer_identity`: fixture two registries with binding
  `Some({audiences: ["api"], issuers: ["iss"]})` and `snapshot_ctx("idp-id",
  providers, Some(binding()))` passing the same binding;
  assert snapshots from distinct registries are not equivalent, clone is
  equivalent.
- `require_admission_snapshot_rejects_protected_plan_without_snapshot` (in
  `crates/components/camel-ws/src/lib.rs` tests): fixture a protected
  `SecurityContext` (`snapshot_ctx("idp-gate", snapshot_providers("idp-gate",
  None), None)`); action `require_admission_snapshot(Some(&protected_ctx),
  None)`; assert `Err(CamelError::Unauthenticated(msg))` with
  `msg.contains("security binding inconsistent")`. Paired cases: same call
  with a Public context (or `None` ctx) and `None` snapshot → assert
  `Ok(())`; protected context with
  `Some(&AuthSnapshot::from_context(Some(&protected_ctx)).expect("consistent snapshot"))`
  → assert `Ok(())`. Removing the gate logic makes the first assertion fail
  (returns `Ok`).
- `ws_inconsistent_plan_absent_with_bound_provider_fails_closed`: fixture
  `sec_ctx(plan_with_provider(PROVIDER, None), provider_registry_with_audience(TOKEN,
  principal_with_claims(Null), Some(audience(&["api","web"], &["iss"]))),
  Arc::new(authorized_role_policy(&["otro"])))`; action
  `connect_with(&h.uri, &[("Cookie", &cookie_header(TOKEN))])`; assert returned
  status is `401` (not 101) and `h.path_registry.len() == 0`.
- `ws_in_place_audience_reorder_closes_1008`: fixture established
  connection under `sec_ctx(plan_with_provider(PROVIDER,
  Some(audience(&["api","web"], &["iss"]))), r1{api,web/iss}, Arc::new(
  authorized_role_policy(&["otro"])))` → upgrade 101, registry len 1;
  action `swap_policy(&h.state, PATH, sec_ctx(plan_with_provider(PROVIDER,
  Some(audience(&["web","api"], &["iss"]))), same r1, Arc::new(
  authorized_role_policy(&["otro"]))))` under paused time +
  `advance_paused(Duration::from_millis(1200))`; assert registry len 0 and
  close code `1008` (set normalization applies only to AuthSnapshot, not to
  the raw plan fingerprint / `enforce_dispatch` equality).
- `ws_reload_to_inconsistent_context_closes_1008`: fixture established
  connection under `sec_ctx(plan_with_provider(PROVIDER,
  Some(audience(&["api","web"], &["iss"]))), provider_registry_with_audience(TOKEN,
  principal_with_claims(Null), Some(audience(&["api","web"], &["iss"]))),
  Arc::new(authorized_role_policy(&["otro"])))` → upgrade 101, registry len 1;
  action `swap_policy(&h.state, PATH, sec_ctx(plan_with_provider(PROVIDER,
  None), same providers, Arc::new(authorized_role_policy(&["otro"]))))` under
  paused time + `advance_paused(Duration::from_millis(1200))`; assert registry
  len 0 and close code `1008`.
- `ws_effective_audience_binding_tightening_closes_1008` (rewritten): initial
  consistent fixture upgrade → status 101, registry len 1; swap to tighter
  consistent binding → registry len 0 and close code 1008; paired
  byte-identical raw-binding keep-open case (same registry Arc) → registry
  len 1 and broadcast text received.
- All other `ws_connection_lifetime_test` tests (including the migrated
  1866/1974/2173/2555) pass unchanged in their assertions.

**Acceptance:**
- `cargo test -p camel-component-ws` (declared local lane) exits 0.
- `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.
- `cargo fmt --check` on touched files exits 0.

- [x] 3.1
