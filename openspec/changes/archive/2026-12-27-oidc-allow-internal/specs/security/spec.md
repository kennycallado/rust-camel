## ADDED Requirements

### Requirement: OIDC JWKS egress policy

The `[security.oidc]` block SHALL accept an optional boolean `allow_internal`
(default `false`). It governs every OIDC `jwks_uri` request made by the
configured provider, including the startup prefetch and runtime refreshes.
When `allow_internal` is `false` or absent, the provider SHALL use
`SsrfPolicy::PublicHttpsOnly`: the `jwks_uri` MUST be HTTPS; a blocked IP
literal or recognized loopback hostname (for example `localhost`) SHALL be
rejected at URL validation before DNS resolution; for other hostnames the
DNS answers SHALL be filtered to remove SSRF-blocked addresses, and the
request SHALL proceed when a permitted address remains, failing closed when
none remains. A URL-validation or DNS rejection SHALL fail closed with a
`ConfigError` naming the invalid `jwks_uri` before any JWKS HTTP request is
sent; a prefetch failure after acceptance fails closed with its own error.
When `allow_internal` is `true`, the
provider SHALL use `SsrfPolicy::AllowInternal`: addresses otherwise blocked
by the SSRF policy are permitted, and plain HTTP is permitted only when every
resolved address is classified as internal. `AllowInternal` SHALL still
reject plain HTTP to any public IP. Startup SHALL still prefetch JWKS and
fail closed when the endpoint fails. The flag does not change validation of
route requests.

#### Scenario: Default rejects a loopback HTTP JWKS URI

- **GIVEN** `[security.oidc]` with `allow_internal` absent or `false` and
  `jwks_uri = "http://127.0.0.1:<port>/certs"`
- **WHEN** the security compile context is built at startup
- **THEN** resolution fails with a `ConfigError` naming the rejected
  `jwks_uri` (HTTPS required), and the local JWKS endpoint receives zero
  HTTP requests

#### Scenario: allow_internal allows an internal HTTP JWKS URI

- **GIVEN** `[security.oidc]` with `allow_internal = true` and
  `jwks_uri = "http://127.0.0.1:<port>/certs"` served by a local JWKS stub
- **WHEN** the security compile context is built at startup
- **THEN** resolution succeeds, the `oidc` provider is registered, and the
  stub has served exactly one JWKS HTTP request whose keys were prefetched

#### Scenario: allow_internal does not permit public cleartext

- **GIVEN** `[security.oidc]` with `allow_internal = true` and
  `jwks_uri = "http://93.184.216.34/certs"` (public IP, plain HTTP)
- **WHEN** the OIDC authenticator is constructed
- **THEN** construction fails with a `ConfigError` stating the host resolves
  to a public IP and HTTP is not permitted
