# Design: auth-nbf-permission-cache

## Approach

### Probe results (current code at dfdb053ce)

**#10 — local JWT `nbf` is not enforced.** Call path:
`LocalJwtValidator::validate` (`crates/services/camel-auth/src/jwt.rs:83`)
calls `validate_signature` (`jwt.rs:103`); after key selection
(`jwt.rs:113-129`), it builds `Validation::new(Algorithm::RS256)`
(`jwt.rs:132`) and sets only `validation.validate_aud = false`
(`jwt.rs:133`), then `decode::<serde_json::Value>` (`jwt.rs:136-142`). In
`jsonwebtoken 11.1.0` (`validation.rs`), `Validation::new_impl` defaults
`leeway: 60` and `validate_nbf: false`; the not-before check only runs when
`validate_nbf` is true (`nbf > now + leeway` → `ImmatureSignature`). The
introspection path checks it with zero leeway: `introspect_principal`
(`introspection_auth.rs:48-66`) compares `result.nbf > now` against
`clock::wall_now()` and returns `AuthError::TokenInvalid("token not yet
valid (introspection nbf check)")`. The paths therefore differ on leeway
(60 s vs 0 s), not just on whether `nbf` is checked. jsonwebtoken 11.1.0
rounds fractional numeric-date `nbf` values to whole seconds before its
whole-second comparison (`validation.rs:289,366-371`), so the local cutoff is
whole-second granularity. Existing jwt tests
(`jwt.rs:151-814`) cover valid/expired/wrong-audience/alg/use/kid rotation,
but none exercise `nbf`. `validate_signature` is the shared decode path for
both `LocalJwtValidator::validate` (constructor-fixed audience/issuer) and
the blanket `TokenAuthenticator::authenticate` request-scoped path
(`token_authenticator.rs:54-56`).

**#8 — permission cache key omits most of the principal.**
`CachingPermissionEvaluator::cache_key` (`permission_cache.rs:78-96`)
hashes subject, issuer, resource, action, `requested_scopes` (in order) and
canonicalized `context` with null separators. It never hashes
`principal.roles`, `principal.scopes`, `principal.audience`, or
`principal.claims`. `KeycloakUmaEvaluator::evaluate`
(`crates/components/camel-component-keycloak/src/uma.rs:141-146`)
serializes `request.principal.claims` into the base64 `claim_token` sent to
Keycloak, so the claims affect the authorization result. The wrapper forwards
the original request unchanged (`permission_cache.rs:194`) and the DSL wraps
any registered evaluator (`camel-dsl/src/compile.rs:231-244`); the WASM
evaluator exposes roles/scopes/audience lists in their original order
(`authorization_policy.rs:43-46`, `security_policy.rs:351-369`), so sorting
those lists in a generic cache key could merge requests an order-sensitive
evaluator distinguishes. Existing cache
tests (`permission_cache.rs:249-505`) cover hits, TTLs, determinism,
resource/context differences, dedup and Debug redaction, but no principal
field differences. `openspec/specs/security-kernel/spec.md:464-478` reserves
`AudienceBinding` for *authentication* cache keys, not the permission cache;
`openspec/specs/security/spec.md` names `LocalJwtValidator` only in the
OIDC-config requirement and has no `nbf` or permission-cache-key requirement.

### Fix #10

In `LocalJwtValidator::validate_signature`, set
`validation.validate_nbf = true` right after `validation.validate_aud = false`,
keeping the jsonwebtoken default `leeway` (60 s). Because `validate_signature`
is shared by the fixed and request-scoped validation paths
(`token_authenticator.rs:54-56`), both enforce `nbf`. No new config. `nbf`
remains optional: jsonwebtoken only evaluates it when the claim is present.
Tokens with `nbf <= now + 60` behave as before; the local path deliberately
does not match introspection's zero-leeway check. `ImmatureSignature` falls
through the existing `_ => TokenInvalid(e.to_string())` arm;
jsonwebtoken's error text is `ImmatureSignature` and embeds no token bytes.
Add a comment explaining the default-false trap and the 60 s leeway.

### Fix #8

Replace the NUL-delimited concatenation in `cache_key` with ONE JSON object
with a fixed outer field order, so embedded NUL bytes in any string field
cannot erase a field boundary. Serialize a private `#[derive(serde::Serialize)]`
struct (field declaration order is the fixed framing, independent of
`preserve_order`) with exactly these fields, preserving existing order
everywhere and sorting nothing:

- `subject`, `issuer`, `resource`, `action`;
- `requested_scopes`: `request.requested_scopes`;
- `context`: `request.context`;
- `principal.roles`: `request.principal.roles`;
- `principal.scopes`: `request.principal.scopes`;
- `principal.audience`: `request.principal.audience`;
- `principal.claims`: `request.principal.claims`.

`serde_json::to_string` over that struct emits the outer fields in declaration
order and serializes the `context`/`claims` `Value`s in their stored key order
(preserved by the workspace-enabled `serde_json/preserve_order` feature via
`camel-language-rhai`). SHA-256 the UTF-8 bytes once. JSON escaping and
quoting make field boundaries unambiguous. Nothing is sorted: the wrapped
evaluator receives the original request and serialized claims/context JSON, so
list order and object-key order are authorization-relevant and must stay
significant. The old `canonicalize_json` helper is removed (unused). Add
`serde_json = { workspace = true, features = ["preserve_order"] }` to
`camel-auth` `[dev-dependencies]` so focused `cargo test -p camel-auth`
builds match workspace-wide feature unification; the pre-existing
`cache_key_stable_for_json_context_with_same_semantics` test is replaced by
`cache_key_preserves_context_key_order` because the equivalence requirement
is revised. `cache_key` returns `Result<String, AuthError>` and propagates
serialization failure as `AuthError::ConfigError`, never a shared fallback
key. It stays a 64-char SHA-256 hex digest; no raw claims are stored, logged,
or placed in `Debug`. TTL, eviction, in-flight dedup, and invalidation
semantics are unchanged. Existing keys change (in-memory only; no persistence
or API change). Add a field-boundary regression test using embedded NUL
characters in subject/issuer and order-sensitive evaluator regressions for
list order and claims key order in `camel-auth`.

### Affected crates

- `camel-auth`: `src/jwt.rs` (nbf), `src/permission_cache.rs` (key),
  `CONTEXT.md` (behavior notes).
- `camel-component-keycloak`: unchanged (consumer of `PermissionRequest`
  already sends `principal.claims`; verified by reading `uma.rs`).

### Architecture boundaries

Pure Services-layer change in `camel-auth`; no Runtime/DSL/Components/
Languages/Functions boundary is crossed, and `camel-api` `Principal` is not
modified. Respects ADR-0032 (untrusted claims never logged raw) and ADR-0010
(the evaluator remains a decision source behind the security kernel).

## Alternatives considered

- **Custom `nbf` check after decode:** duplicates jsonwebtoken validation and
  risks mismatch with leeway/spec-claim handling; rejected in favor of the
  library flag, as the ruling directs.
- **Hashing only roles/claims:** would leave audience and principal scopes
  unbound, contradicting item 4 of the ruling; rejected.
- **Caching per `serde_json::to_string(&principal)` directly:** serializing
  only the principal omits the rest of the request (resource, action,
  requested scopes, context), so two distinct requests for the same principal
  would share a key; the key must cover the full request plus principal.
- **Sorting principal roles/scopes/audience in the key:** rejected after
  plan-bless round 1 (e_gpt critical): the wrapped evaluator receives the
  original lists and an order-sensitive policy (e.g. WASM) can distinguish
  them, so sorting would let a grant be reused for a request it would deny.
- **Sorting claims/context object keys (`canonicalize_json`):** rejected
  after plan-bless round 2 (e_gpt critical): the workspace enables
  `serde_json/preserve_order`, the WASM evaluator receives claims and context
  as serialized JSON in their original key order (`security_policy.rs:363-365`,
  `authorization_policy.rs:43-57`), so key sorting can merge distinct
  authorization inputs. The fixed outer struct framing stays; no sorting.
- **Editing `KeycloakUmaEvaluator`:** unnecessary — its `PermissionRequest`
  already carries the full principal and the cache wraps it in `camel-auth`.
