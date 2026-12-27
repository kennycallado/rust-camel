# Design: oidc-allow-internal

## Approach

Add one opt-in boolean to the `[security.oidc]` config block and use it to
select the SSRF policy of the SSRF/TLS-validating JWKS provider, which the
configured authenticator uses for every `jwks_uri` request (startup prefetch
and runtime refreshes) — the same shape `[security.keycloak]` already uses
(`allow_internal` → `KeycloakRealmConfig::with_allow_internal`).

1. **Config** (`crates/camel-config/src/config.rs`):
   `OidcSecurityConfig` gains
   ```rust
   /// Allow internal/private/loopback addresses and HTTP. Default: false.
   /// Set to true only for local development.
   #[serde(default)]
   pub allow_internal: bool,
   ```
   (the struct uses `#[serde(deny_unknown_fields)]`, so without this field
   `allow_internal` in TOML fails load). The manual `Debug` impl gains
   `.field("allow_internal", &self.allow_internal)`. `client_secret` stays
   `[REDACTED]`.
2. **Policy selection** (`crates/camel-bundles/src/security_boot.rs`): add a
   pure helper next to `oidc_authenticator`:
   ```rust
   fn oidc_ssrf_policy(oidc: &OidcSecurityConfig) -> camel_api::SsrfPolicy {
       if oidc.allow_internal {
           camel_api::SsrfPolicy::AllowInternal
       } else {
           camel_api::SsrfPolicy::PublicHttpsOnly
       }
   }
   ```
   `resolve_authenticators` computes `let policy = oidc_ssrf_policy(oidc);`
   and passes `&policy` to `oidc_authenticator(oidc, &policy)`. The
   authenticator signature and its prefetch/validation behaviour are
   unchanged.
3. **Docs** (`docs/src/configuration/schema.md`): add the `allow_internal`
   row to the `[security.oidc]` table. It states the flag applies to every
   OIDC `jwks_uri` request (startup prefetch and runtime refreshes) and
   permits addresses otherwise blocked by the SSRF policy; HTTP is allowed
   only when **all** resolved addresses are classified as internal (public
   HTTP stays rejected); and it warns that a cleartext JWKS fetch has no
   transport integrity, so use it only for local development.
4. **Spec delta** (`specs/security/spec.md`): ADDED requirement "OIDC JWKS
   egress policy" with scenarios for the default rejection, the opt-in
   success, and public-cleartext rejection. No canonical requirement title is
   modified or removed.
5. **Test struct literal**: `crates/camel-cli/src/commands/job/job_effective_config_tests.rs`
   adds `allow_internal: false`.

## Tests (executable specs)

Config (`crates/camel-config/src/config_tests/security_config_tests.rs`):

- `oidc_allow_internal_defaults_false` — arrange: TOML `[security.oidc]`
  with `issuer` and `jwks_uri`, no `allow_internal`; act: `toml::from_str`;
  assert: `config.security.oidc.unwrap().allow_internal == false`.
- `oidc_allow_internal_true_parses` — arrange: same TOML plus
  `allow_internal = true`; act: `toml::from_str`; assert:
  `allow_internal == true`.
- `oidc_debug_includes_allow_internal_and_redacts_secret` — arrange:
  `OidcSecurityConfig` literal with `client_secret: Some("super-secret-oidc")`,
  `allow_internal: true`; act: `format!("{oidc:?}")`; assert: contains
  `allow_internal: true`, contains `[REDACTED]`, does not contain
  `super-secret-oidc`.

Bundles (`crates/camel-bundles/src/security_boot.rs`, `security` feature):

- `oidc_policy_selection` (sync) — arrange: two `OidcSecurityConfig` values
  differing only in `allow_internal`; act: `oidc_ssrf_policy(&oidc)`; assert:
  `false` → `SsrfPolicy::PublicHttpsOnly`, `true` → `SsrfPolicy::AllowInternal`.
- `oidc_default_rejects_loopback_http_jwks` — arrange: local
  `camel_component_api::test_support::http::HttpTestServer` serving the JWKS
  JSON; TOML `[security.oidc]` with
  `jwks_uri = "http://127.0.0.1:<port>/certs"` and `audience = ["api"]`
  (no `allow_internal`); act: `resolve_authenticators(&cfg.security)`; assert:
  `Err(CamelError::Config(_))` whose text contains the rejected
  `jwks_uri` (`http://127.0.0.1:<port>/certs`) and `HTTPS` (the SSRF/HTTPS
  guard, not a connection error) and `server.recorded().is_empty()` (zero
  HTTP requests).
- `oidc_allow_internal_resolves_loopback_http_jwks` — arrange: same stub and
  TOML plus `allow_internal = true`; act: `resolve_authenticators`; assert:
  `Ok((providers, bindings))` with one provider named `"oidc"`, a present
  `"oidc"` binding, and `server.recorded().len() == 1` (one JWKS fetch, keys
  prefetched). Teardown: `server.shutdown().await` (bounded).
- `oidc_allow_internal_still_rejects_public_http` — arrange:
  `OidcSecurityConfig` with `jwks_uri = Some("http://93.184.216.34/certs")`,
  `allow_internal = true`; act: `oidc_authenticator(&oidc, &SsrfPolicy::AllowInternal)`;
  assert: `Err` whose text contains `public IP` and `HTTP not permitted`
  (the public-cleartext policy error, not merely any failure).

The two loopback cases run through `resolve_authenticators` under
`cargo test -p camel-bundles --features security`; the stub uses loopback
only, no external network, no Docker, and the existing 5s/10s SSRF client
timeouts bound the fetch. Record the honest limitation: the stub is plain
HTTP on 127.0.0.1, so the TLS handshake path is not exercised by these
tests (the public-IP case proves the policy rejection without network).

## Probe evidence (red, at `main` 7e4fd6dc1)

- `crates/camel-bundles/src/security_boot.rs:448` hardcodes
  `oidc_authenticator(oidc, &camel_api::SsrfPolicy::PublicHttpsOnly).await?`.
- `crates/camel-config/src/config.rs:1634-1651`: `OidcSecurityConfig` has no
  `allow_internal` field and carries `#[serde(deny_unknown_fields)]`; a TOML
  block setting `allow_internal = true` therefore fails config load today
  with an unknown-field error.
- `camel-auth` `jwks.rs` tests reproduce the two rejected shapes:
  `https_enforcement_rejects_http` (HTTP scheme → `"JWKS must use HTTPS (got
  scheme 'http')"`) and `ssrf_guard_rejects_localhost` (loopback host →
  `"private or loopback"`), both green on `main`
  (`cargo test -p camel-auth --features remote --lib remote_tests::...`),
  and `camel-bundles --features security --lib
  oidc_unreachable_jwks_fails_closed_at_startup` passes (loopback rejected).
- `camel-auth` `http_client.rs::validate_uri` is the sync validator behind
  `RemoteJwksProvider::new`: `PublicHttpsOnly` rejects non-HTTPS and
  private/loopback hosts; `AllowInternal` accepts http/https at the URL
  layer and defers the IP check to `build_ssrf_pinned_client`, which still
  rejects plain HTTP when any resolved IP is public
  (`crates/services/camel-auth/src/http_client.rs:80-115,136-160`).
- `KeycloakSecurityConfig.allow_internal` (`config.rs:1773-1776`, Debug at
  `:1790`, wiring at `security_boot.rs:242`) is the parity reference.
- Audience-binding tests comment (`security_boot.rs:916-921`) notes the OIDC
  and Keycloak JWKS fetches are SSRF-gated so local-mock tests were deferred;
  the new `allow_internal = true` path with a local `HttpTestServer` closes
  that gap for OIDC.

## Affected crates

- **camel-config** (`config.rs`, `config_tests/security_config_tests.rs`):
  `OidcSecurityConfig.allow_internal` field + Debug + parse/debug tests.
- **camel-bundles** (`security_boot.rs`): `oidc_ssrf_policy` helper, wiring in
  `resolve_authenticators`, OIDC test fixture update and new tests.
- **camel-cli** (test-only, `job_effective_config_tests.rs`): struct literal
  gains `allow_internal: false` if compilation requires it.
- **docs** (`docs/src/configuration/schema.md`): `[security.oidc]` table row.

## Architecture boundaries

Config schema lives in `camel-config`; SSRF policy type lives in `camel-api`
(uses the existing `SsrfPolicy` variants, no new type); composition-root
wiring stays in `camel-bundles` (`security_boot.rs`), exactly as the Keycloak
flag is wired. No Runtime, DSL, Component, Language or Function surface is
touched. Fail-closed default preserved (ADR-0033): unset/false keeps
`PublicHttpsOnly`; `AllowInternal` keeps the public-HTTP rejection rule.

## Alternatives considered

- **Hardcode `AllowInternal` for OIDC**: rejected — reopens SSRF default for
  all deployments and violates the fail-closed default policy.
- **Per-URI host allowlist**: broader surface, more config and validation;
  out of scope for a parity fix. The single boolean matches Keycloak.
- **Separate `allow_http` and `allow_private` flags**: splits one operator
  intent ("local development provider") into two, diverges from the Keycloak
  config shape and its docs wording. Rejected.
- **No spec delta**: rejected by spec review — the flag changes which JWKS
  endpoints startup accepts, so a new `security` requirement records the
  default, opt-in, and public-cleartext boundary.
