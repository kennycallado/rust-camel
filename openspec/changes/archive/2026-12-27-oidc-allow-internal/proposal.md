# Proposal: oidc-allow-internal

## Why

A self-hosted OIDC provider on localhost or a private network cannot be booted
through `[security.oidc]`. Startup fails at the JWKS step with
`invalid OIDC jwks_uri http://localhost:18480/auth/v1/oidc/certs: Config error: JWKS must use HTTPS (got scheme 'http')`;
an HTTPS URL on a loopback/private host fails the SSRF guard for the same
reason. `crates/camel-bundles/src/security_boot.rs` hardcodes
`camel_api::SsrfPolicy::PublicHttpsOnly` for OIDC, while
`KeycloakSecurityConfig` already carries `allow_internal` for exactly this
parity case. Found with camel 0.75.0 and Rauthy 0.36.0 (bd `rc-dyrgt`).

## What Changes

- `OidcSecurityConfig` (`crates/camel-config/src/config.rs`) gains
  `allow_internal: bool` (`#[serde(default)]`, default `false`), included in
  its manual redacting `Debug` impl.
- `resolve_authenticators` (`crates/camel-bundles/src/security_boot.rs`)
  derives the OIDC SSRF policy from that flag through a small pure helper:
  `false` → `SsrfPolicy::PublicHttpsOnly`, `true` →
  `camel_api::SsrfPolicy::AllowInternal`. `oidc_authenticator` itself is
  unchanged. Default behaviour is unchanged, and `AllowInternal` still rejects
  plain HTTP to a public IP.
- A test struct literal in
  `crates/camel-cli/src/commands/job/job_effective_config_tests.rs` gains
  `allow_internal: false` so it compiles.
- `docs/src/configuration/schema.md` `[security.oidc]` table gains the
  `allow_internal` row, stating it applies to every OIDC `jwks_uri` request
  (startup prefetch and runtime refreshes), permits addresses otherwise
  blocked by the SSRF policy, allows HTTP only when every resolved address
  is internal, and warns that a cleartext JWKS fetch has no transport
  integrity.
- Spec delta: a new `security` requirement "OIDC JWKS egress policy" records
  the default, the opt-in, public-HTTP rejection, and fail-closed prefetch.

Explicitly excluded: configurable role claim paths (Rauthy top-level `roles`)
and RS256-only acceptance documentation or EdDSA support — recorded as
follow-up notes only.

## Acceptance criteria

- Config parse: `oidc_allow_internal_defaults_false` (no key → `false`) and
  `oidc_allow_internal_true_parses` (`allow_internal = true` → `true`);
  `oidc_debug_includes_allow_internal_and_redacts_secret` (Debug shows
  `allow_internal: true` and `[REDACTED]`, never the secret).
- Policy: `oidc_policy_selection` maps `false` → `PublicHttpsOnly`, `true` →
  `AllowInternal`.
- Loopback JWKS through `resolve_authenticators` under
  `--features security`: `oidc_default_rejects_loopback_http_jwks` asserts a
  `Err(CamelError::Config(_))` whose text names the rejected `jwks_uri` and
  contains `HTTPS` and the local stub receives zero requests;
  `oidc_allow_internal_resolves_loopback_http_jwks` asserts `Ok` with a
  registered `"oidc"` provider and exactly one JWKS fetch.
- Public cleartext: `oidc_allow_internal_still_rejects_public_http` asserts a
  `ConfigError` containing `public IP` and `HTTP not permitted` for
  `http://93.184.216.34/certs` under `AllowInternal`.
- Docs updated; named gates and `openspec validate oidc-allow-internal --type
  change --json` pass.

## Risk budget

- One opt-in boolean on an existing security config block; the fail-closed
  default (`false`, `PublicHttpsOnly`) is untouched (ADR-0033). Cleartext
  JWKS lacks transport integrity — documented as local-development only.
- No new dependencies, no other crates/docs/CI/ADRs. Any discovered need for
  broader SSRF semantics is a separate change.
