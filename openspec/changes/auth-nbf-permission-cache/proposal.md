# Proposal: auth-nbf-permission-cache

## Why

Two confirmed P2 security findings in `camel-auth` (GitHub AI Scan alerts
#10 and #8, ruling 2026-12-28):

- **#10 (CWE-287):** `LocalJwtValidator` builds `Validation::new(RS256)` and
  leaves `validate_nbf` at the jsonwebtoken 11 default (`false`). A correctly
  signed token with a future `nbf` is accepted immediately, while the
  introspection path rejects any `nbf > now`.
- **#8 (CWE-863):** the permission cache key covers subject, issuer, resource,
  action, requested scopes and context, but omits the principal's roles,
  scopes, audience and claims. `KeycloakUmaEvaluator` sends `principal.claims`
  to the authorization server, so a grant obtained for a privileged token can
  be reused for a weaker token with the same subject/issuer until the positive
  cache entry expires (default 30 s).

## What Changes

- Enable `validation.validate_nbf = true` on the local JWT validation path,
  keeping jsonwebtoken's default leeway (60 s); `nbf` remains optional and
  `nbf <= now` behavior is unchanged (cutoff is whole-second because
  jsonwebtoken rounds fractional numeric dates).
- Replace `CachingPermissionEvaluator::cache_key` with a single canonical JSON
  digest (fixed outer field order) of the full request and full principal:
  roles, scopes, audience, claims, plus the existing fields. No list elements
  and no JSON object keys are sorted: list order and serialized
  claims/context key order are preserved (evaluators receive the original
  request and may be order-sensitive under `serde_json/preserve_order`).
- Add deterministic tests for both fixes (red first, no sleeps/free ports).
- Add a minimal `security` spec delta covering both requirements and update
  `crates/services/camel-auth/CONTEXT.md` for the changed behavior wording.

Explicitly excluded: Keycloak evaluator changes, config options, cache TTL or
invalidation semantics, other crates, ADRs, canonical/archive spec edits.

## Acceptance criteria

- A local JWT with `nbf > now + 60s` is rejected as `TokenInvalid`; a token
  with `nbf <= now` or within the 60 s leeway is accepted; missing `nbf` is
  accepted; the error embeds no token bytes.
- Requests differing in principal roles, principal scopes, audience, claims,
  list order, or serialized claims/context object-key order do not share a
  cached permission decision; the same full principal still hits;
  embedded-NUL field boundaries stay distinct.
- `cargo test -p camel-auth`, `cargo clippy -p camel-auth --all-targets -- -D
  warnings`, `cargo fmt --check --all`, and `openspec validate
  auth-nbf-permission-cache --type change --strict` pass.
- All mission-852 gates recorded with exit codes, N/A gates enumerated.

## Risk budget

Acceptable: cache key changes invalidate only in-memory entries on upgrade (no
persistence, no API change). No new config, no log/Debug changes (cache key is
a SHA-256 hex digest; raw claims are not rendered). Out of bounds: changes
outside `crates/services/camel-auth/**` and the change directory.
