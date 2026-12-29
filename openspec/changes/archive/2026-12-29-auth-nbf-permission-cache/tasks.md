# Tasks: auth-nbf-permission-cache

Dispatch order: Task 1.1 then Task 1.2 (both edit `CONTEXT.md`).

## camel-auth

### Task 1.1: Enforce `nbf` on the local JWT validation path

**Files:**
- `crates/services/camel-auth/src/jwt.rs` (modified)
- `crates/services/camel-auth/CONTEXT.md` (modified)

**Steps:**
1. FIRST write the five tests listed below in the `jwt.rs`
   `#[cfg(test)] mod tests` block using the existing `validator`,
   `multi_role_mapper`, `claims_with_defaults`, and `make_token` helpers;
   add `use crate::token_authenticator::{AuthnRequest,
   TokenAuthenticator};`, `use camel_api::CamelError;`, and
   `use camel_api::security_policy::TransportId;` inside `mod tests`.
   Run `cargo test -p camel-auth --lib jwt::tests` and record red evidence:
   `rejects_token_with_future_nbf` and
   `rejects_token_with_future_nbf_on_request_scoped_path` FAIL; the other
   three and all pre-existing tests PASS.
2. In `LocalJwtValidator::validate_signature` (`jwt.rs`), immediately after
   `validation.validate_aud = false;`, add
   `validation.validate_nbf = true;` and a short comment: jsonwebtoken 11
   defaults `validate_nbf = false`; the local path keeps the library default
   leeway (60 s), while introspection rejects `nbf > now` with zero leeway;
   `validate_signature` is shared by fixed and request-scoped validation.
   Do not change `leeway`, do not add config, do not touch the error mapping.
3. Re-run `cargo test -p camel-auth --lib jwt::tests`; all five new tests
   and all pre-existing tests must pass.
4. In `crates/services/camel-auth/CONTEXT.md`, under the
   `### JWT alg/use matching` section, add a short subsection
   `### Local JWT nbf enforcement` stating that `LocalJwtValidator`
   (`validate_signature`, jwt.rs) sets `validate_nbf = true` with the
   jsonwebtoken default 60 s leeway, `nbf` is optional, the check covers the
   shared fixed and request-scoped path, and introspection's zero-leeway
   `nbf > now` check is unchanged.

**Tests:** (executable spec — name, arrange, act, assert)
- `rejects_token_with_future_nbf`: arrange `v = validator(vec!["my-api"],
  multi_role_mapper(vec!["/groups"]))` and claims `sub="user-123"`,
  `iss="http://localhost:8080/realms/test"`, `aud="my-api"`,
  `exp=now+7200`, `iat=now`, `nbf=now+3600`; act `v.validate(&token)`; assert
  `Err(AuthError::TokenInvalid(msg))` with `!msg.contains(&token)`. Command:
  `cargo test -p camel-auth --lib rejects_token_with_future_nbf`. Baseline
  before fix: FAIL.
- `rejects_token_with_future_nbf_on_request_scoped_path`: same validator and
  future-`nbf` token; act
  `TokenAuthenticator::authenticate(&v, AuthnRequest { token: &token,
  audiences: &["my-api".to_string()], accepted_issuers: &[],
  transport: TransportId::Http })`; assert
  `Err(CamelError::Unauthenticated(msg))` with `!msg.contains(&token)`.
  Command: `cargo test -p camel-auth --lib
  rejects_token_with_future_nbf_on_request_scoped_path`. Baseline before fix:
  FAIL.
- `accepts_token_with_nbf_at_or_before_now`: arrange same validator and
  claims from `claims_with_defaults()` plus `nbf = now`; act
  `v.validate(&token)`; assert `Ok(principal)` with
  `principal.subject == "user-123"`. Command:
  `cargo test -p camel-auth --lib accepts_token_with_nbf_at_or_before_now`.
  Baseline before fix: PASS (control).
- `accepts_token_with_nbf_within_leeway`: arrange same validator and claims
  with `nbf = now + 10` (inside the 60 s default leeway); act
  `v.validate(&token)`; assert `Ok(principal)`. Command:
  `cargo test -p camel-auth --lib accepts_token_with_nbf_within_leeway`.
  Baseline before fix: PASS (must stay PASS after fix).
- `accepts_token_without_nbf`: arrange same validator and
  `claims_with_defaults()` (no `nbf` key); act `v.validate(&token)`; assert
  `Ok(principal)`. Command: `cargo test -p camel-auth --lib
  accepts_token_without_nbf`. Baseline before fix: PASS (must stay PASS after
  fix).

**Acceptance:**
- `cargo test -p camel-auth --lib jwt::tests` exits 0 (all pre-existing jwt
  tests plus the five new tests pass).
- `cargo clippy -p camel-auth --all-targets -- -D warnings` exits 0.
- Only the `validate_nbf = true` line, its comment, the new tests/imports,
  and the CONTEXT.md subsection change in these two files.

- [x] 1.1

### Task 1.2: Bind the permission cache key to the full principal

**Files:**
- `crates/services/camel-auth/src/permission_cache.rs` (modified)
- `crates/services/camel-auth/Cargo.toml` (modified)
- `crates/services/camel-auth/CONTEXT.md` (modified)

**Steps:**
1. Add `serde_json = { workspace = true, features = ["preserve_order"] }` to
   `[dev-dependencies]` in `crates/services/camel-auth/Cargo.toml` so focused
   `cargo test -p camel-auth` builds enable `preserve_order` (matching the
   workspace-wide feature unification from `camel-language-rhai`).
2. FIRST write the tests listed below in the `permission_cache.rs`
   `#[cfg(test)] mod tests` block against the CURRENT
   `fn cache_key(request: &PermissionRequest) -> String` signature (call
   `cache_key(&req)` directly, no `.expect()` yet). Add a helper
   `fn request_with_principal(principal: Principal, resource: &str,
   context: serde_json::Value) -> PermissionRequest` that sets
   `action: "read".into()`, `requested_scopes: vec!["read".into()]`.
   Replace the pre-existing `cache_key_stable_for_json_context_with_same_semantics`
   test (its equivalence requirement is revised by plan-bless round 2: object
   key order is now significant) with `cache_key_preserves_context_key_order`.
   Run `cargo test -p camel-auth --lib permission_cache::tests` and record red
   evidence: `evaluate_misses_when_principal_field_differs` FAILS on all four
   pairs, `cache_key_distinguishes_embedded_nul_field_boundaries` FAILS,
   `cache_key_preserves_principal_list_order` FAILS,
   `cache_key_preserves_context_key_order` FAILS,
   `cache_key_preserves_claims_object_key_order` FAILS,
   `order_sensitive_evaluator_does_not_reuse_grant` FAILS,
   `order_sensitive_evaluator_does_not_reuse_grant_across_claims_key_order`
   FAILS, and part (b) of
   `cache_key_preserves_requested_scope_and_claims_array_order` FAILS; part
   (a) of that test, `same_full_principal_hits_cache`,
   `cache_key_and_debug_do_not_leak_claims`, and all remaining pre-existing
   tests PASS.
3. Replace the body of `CachingPermissionEvaluator::cache_key` (`permission_cache.rs`)
   with ONE JSON object with a fixed outer field order and NO shared fallback
   key. Do NOT sort list elements or JSON object keys anywhere (roles, scopes,
   audience, requested_scopes, arrays inside claims/context, or the serialized
   key order of claims/context objects): the wrapped evaluator receives the
   original request and serialized claims/context JSON and may be
   order-sensitive (plan-bless rounds 1 and 2 critical). Define a private
   `#[derive(serde::Serialize)] struct PermissionCacheKey<'a>` with fields in
   this exact declaration order (this is the fixed outer framing, independent
   of `preserve_order`):
   - `subject: &'a str` ← `request.principal.subject`
   - `issuer: &'a str` ← `request.principal.issuer`
   - `resource: &'a str` ← `request.resource`
   - `action: &'a str` ← `request.action`
   - `requested_scopes: &'a [String]` ← `request.requested_scopes`
   - `context: &'a serde_json::Value` ← `request.context`
   - `principal_roles: &'a [String]` ← `request.principal.roles`
   - `principal_scopes: &'a [String]` ← `request.principal.scopes`
   - `principal_audience: &'a [String]` ← `request.principal.audience`
   - `principal_claims: &'a serde_json::Value` ← `request.principal.claims`
   Serialize the struct with `serde_json::to_string` (emits outer fields in
   declaration order and `Value`s in their stored key order), SHA-256 the
   UTF-8 bytes, return `Ok(hex::encode(hasher.finalize()))`. On serialization
   error return `Err(AuthError::ConfigError(format!("permission cache key
   serialization failed: {e}")))`; never fall back to an empty/shared key.
   Change `evaluate` to `let key = Self::cache_key(&request)?;`. Remove the now
   unused `canonicalize_json` helper and its `BTreeMap` import.
4. Update every direct `cache_key` call site in the tests (the new tests and
   the two remaining pre-existing `cache_key_is_deterministic` and
   `cache_key_differs_for_different_resources` tests) to
   `.expect("cache key serializes")`, then re-run
   `cargo test -p camel-auth --lib permission_cache::tests`; all tests must
   pass.
5. Update the `cache_key` doc comment AND the wrapper rustdoc at
   `permission_cache.rs:47-50` (currently says "SHA-256 over the
   canonicalised request fields (null-byte separated)") to describe the fixed
   outer JSON framing, no sorting of list elements or object keys, preserved
   serialized claims/context key order, and that the key stays a SHA-256 hex
   digest with no raw claims stored or logged.
6. In `crates/services/camel-auth/CONTEXT.md`, under
   `**PermissionEvaluator**`, add one sentence: `CachingPermissionEvaluator`
   keys decisions on a SHA-256 digest of one fixed-framing JSON view of the
   full request and full principal with no sorting (list order and serialized
   claims/context key order preserved; no raw claims stored or logged).

**Tests:** (executable spec — name, arrange, act, assert)
Note: in step 2 every `cache_key(&req)` call uses the current `-> String`
signature without `.expect()`; step 4 adds `.expect("cache key serializes")`
to every call after the `Result` signature lands.
- `evaluate_misses_when_principal_field_differs`: `#[tokio::test(start_paused
  = true)]` table-driven async test over FOUR cases, fresh
  `CachingPermissionEvaluator` wrapping a `CountingEvaluator` (decision
  `Granted`) per case with
  `caching.clock = Arc::new(|| tokio::time::Instant::now().into_std())` and
  `default_opts()`; base principal from `test_principal()`. Cases:
  (a) roles `["admin","viewer"]` → `["admin"]`;
  (b) principal scopes `["read","write"]` → `["read"]` while
  `requested_scopes` stays `["read"]`;
  (c) audience `["camel-api"]` → `["other-api"]`;
  (d) claims `{"tenant":"a"}` → `{"tenant":"b"}`.
  For EVERY case (no early `assert!` stop): build req_a and req_b, compute
  both keys, evaluate req_a and req_b, record labeled failures for: keys
  equal (`cache_key(&req_a).expect("cache key serializes")` vs
  `cache_key(&req_b).expect("cache key serializes")`), req_a or req_b not
  `Granted`, or `inner.count != 2`. After the loop, assert the collected
  failure list is empty (message lists every failed case). Command:
  `cargo test -p camel-auth --lib
  evaluate_misses_when_principal_field_differs`. Baseline before fix: all
  four pairs FAIL (old key ignores principal fields: keys equal, count 1).
- `cache_key_distinguishes_embedded_nul_field_boundaries`: request A subject
  `"a\u{0}b"`, issuer `"c"`; request B subject `"a"`, issuer `"b\u{0}c"`
  (all other fields equal); assert keys differ. Command: `cargo test -p
  camel-auth --lib cache_key_distinguishes_embedded_nul_field_boundaries`.
  Baseline before fix: FAIL (old NUL concatenation collides).
- `cache_key_preserves_principal_list_order`: (a) roles `["b","a"]` vs
  `["a","b"]` → keys differ; (b) scopes `["write","read"]` vs
  `["read","write"]` → keys differ; (c) audience `["z","a"]` vs `["a","z"]`
  → keys differ. Command: `cargo test -p camel-auth --lib
  cache_key_preserves_principal_list_order`. Baseline before fix: FAIL
  (old key ignored these fields, so keys were equal and `assert_ne!` fails).
- `cache_key_preserves_context_key_order`: context
  `json!({"b":"2","a":"1"})` vs `json!({"a":"1","b":"2"})` (all else equal);
  assert keys differ. Command: `cargo test -p camel-auth --lib
  cache_key_preserves_context_key_order`. Baseline before fix: FAIL (old key
  canonicalised object keys, so both hashed the same).
- `cache_key_preserves_claims_object_key_order`: claims
  `json!({"b":2,"a":1})` vs `json!({"a":1,"b":2})`; assert keys differ.
  Command: `cargo test -p camel-auth --lib
  cache_key_preserves_claims_object_key_order`. Baseline before fix: FAIL
  (old key ignored claims, so keys were equal).
- `order_sensitive_evaluator_does_not_reuse_grant`:
  `#[tokio::test(start_paused = true)]` with the existing clock seam; a mock
  `PermissionEvaluator` that increments a counter and returns `Granted` only
  when `request.principal.roles == vec!["a","b"]`, else `Denied { reason:
  "role order" }`; wrap in `CachingPermissionEvaluator`; evaluate req_a
  (roles `["a","b"]`) assert `Granted`, then req_b (same request fields, roles
  `["b","a"]`) assert `Denied { reason: "role order" }` and counter == 2.
  Command: `cargo test -p camel-auth --lib
  order_sensitive_evaluator_does_not_reuse_grant`. Baseline before fix: FAIL
  (old key ignored roles → req_b returns cached Granted, counter 1).
- `order_sensitive_evaluator_does_not_reuse_grant_across_claims_key_order`:
  `#[tokio::test(start_paused = true)]` with the existing clock seam; a mock
  `PermissionEvaluator` that increments a counter and returns `Granted` only
  when `serde_json::to_string(&request.principal.claims)` starts with
  `"{\"b\""`, else `Denied { reason: "claims order" }`; req_a claims
  `json!({"b":2,"a":1})` → assert `Granted`; req_b claims
  `json!({"a":1,"b":2})` → assert `Denied { reason: "claims order" }` and
  counter == 2. Command: `cargo test -p camel-auth --lib
  order_sensitive_evaluator_does_not_reuse_grant_across_claims_key_order`.
  Baseline before fix: FAIL (old key ignored claims → req_b returns cached
  Granted, counter 1).
- `cache_key_preserves_requested_scope_and_claims_array_order`: (a) same
  request with `requested_scopes ["a","b"]` vs `["b","a"]`; assert keys
  differ. (b) same request with principal claims `{"ids":[1,2]}` vs
  `{"ids":[2,1]}`; assert keys differ. Command: `cargo test -p camel-auth
  --lib cache_key_preserves_requested_scope_and_claims_array_order`. Baseline
  before fix: (a) PASS, (b) FAIL (old key ignored claims).
- `same_full_principal_hits_cache`: `#[tokio::test(start_paused = true)]`
  with `caching.clock = Arc::new(|| tokio::time::Instant::now().into_std())`;
  `CountingEvaluator` (`Granted`) wrapped in `CachingPermissionEvaluator`;
  evaluate the identical `test_request("/orders/123", json!({}))` twice;
  assert both `Granted` and `inner.count == 1`. Command: `cargo test -p
  camel-auth --lib same_full_principal_hits_cache`. Baseline before fix: PASS
  (control).
- `cache_key_and_debug_do_not_leak_claims`: wrap a `CountingEvaluator` in
  `CachingPermissionEvaluator`, build a request whose `principal.claims`
  contains sentinel `"SENTINEL_CLAIM_VALUE_9kq2"`; evaluate the request
  through the wrapper and assert `Granted` (populating the cache); compute
  `cache_key(&req).expect("cache key serializes")` and format the populated
  wrapper with `format!("{caching:?}")`; assert key length is 64, every char
  is ASCII hex digit, and neither the key nor the Debug string contains
  `SENTINEL_CLAIM_VALUE_9kq2`. Command: `cargo test -p camel-auth --lib
  cache_key_and_debug_do_not_leak_claims`. Baseline before fix: PASS
  (control).
- Command for all: `cargo test -p camel-auth --lib permission_cache::tests`.

**Acceptance:**
- `cargo test -p camel-auth --lib permission_cache::tests` exits 0 (all
  pre-existing cache tests except the replaced context-canonicalisation test,
  plus the new tests pass).
- `cargo clippy -p camel-auth --all-targets -- -D warnings` exits 0 (no
  unused `canonicalize_json` / `BTreeMap` warning).
- `cargo test -p camel-auth` exits 0.
- `cache_key` returns `Result` with no fallback key; no raw claims appear in
  the cache key or Debug output (`cache_key_and_debug_do_not_leak_claims` and
  existing `debug_does_not_leak_inner_state` pass; key is 64 hex chars).

- [x] 1.2

## Conductor-only verification (after Task 1.2)

The conductor — not a worker task — runs and records the mission-852 gate
matrix from the worktree (exit codes; enumerate N/A gates):
`cargo test -p camel-auth`, `cargo clippy -p camel-auth --all-targets -- -D
warnings`, `cargo fmt --check --all`, `cargo build --workspace`,
`cargo test --workspace --lib`,
`cargo test -p camel-core --test hexagonal_architecture_boundaries_test`,
`cargo test -p camel-component-keycloak --test uma` (practical UMA claim-path
regression; Wiremock, no Docker, no out-of-scope edits),
`openspec validate auth-nbf-permission-cache --type change --strict --json`,
and `bash scripts/gates-local.sh` (foreground or polled transient unit).
