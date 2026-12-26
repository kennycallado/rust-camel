# keycloak-public-client Specification

## Purpose
TBD - created by archiving change keycloak-public-client-pin. Update Purpose after archive.
## Requirements
### Requirement: Public Keycloak endpoint construction builds its own pinned no-proxy client

The public `KeycloakEndpointConfig::from_uri` SHALL NOT accept a
caller-supplied HTTP client. It SHALL construct the endpoint's HTTP client
itself after validating the server URL with semantics equivalent to the
legacy `validate_server_url` (scheme check; DNS resolution with
SSRF-blocked-IP rejection of the whole answer set when `allow_internal` is
disabled), pinning the normalized host to exactly the validated answer set
with no second lookup, disabling environment proxies, disabling redirects,
and keeping the hardened connect and request timeouts. The legacy
`validate_server_url` function SHALL stay byte-identical (bracketed IPv6
lookup and empty-answer tolerance included); empty-answer rejection and
normalized IPv6 resolution SHALL apply to the public constructor path only.
The public constructor SHALL enforce the `validate_server_url` policy
level; it SHALL NOT adopt the stricter `SsrfPolicy::PublicHttpsOnly`
`validate_uri` rules or the `SsrfPolicy::AllowInternal` cleartext-over-
public-IP rejection, which stay on the component path. The component path
(`KeycloakComponent::create_endpoint`) SHALL keep building its client with
`build_ssrf_pinned_client` and SHALL route through a private
`from_uri_with_client` constructor whose observable behavior is unchanged.

Pinning SHALL be skipped only for the public constructor, only when
`allow_internal` is enabled, and only on DNS resolution failure or an empty
answer set; validation failures are always errors. A skipped-pinning client
SHALL still disable environment proxies. Only `validate_server_url` stays
DNS-free for the internal opt-in; the public constructor always attempts
resolution best-effort because pinning needs the answer set. The
constructor guarantees cover construction time; they do not cover later
mutation of public config fields.

#### Scenario: from_uri routes admin credentials direct with HTTP_PROXY set

- **GIVEN** `HTTP_PROXY` points at a loopback capture listener and the
  Keycloak server URL is a loopback target with `allow_internal` enabled
  (test `admin_producer_never_sends_credentials_through_configured_proxy`)
- **WHEN** the public `from_uri` constructs the admin endpoint and the
  admin producer executes a `createUser` request carrying an exchange body
- **THEN** the target records exactly one request with the
  `Authorization: Bearer` header and the exchange body, and the capture
  proxy records nothing over a bounded quiet window

#### Scenario: from_uri rejects an SSRF-blocked answer set without filtering

- **GIVEN** a controlled resolver stub returning one allowed address and
  one SSRF-blocked address, with `allow_internal` disabled (unit test
  `resolve_validated_addrs_rejects_blocked_mixed_set`)
- **WHEN** the validated resolution is computed
- **THEN** it fails with the SSRF-blocked-address error — the whole answer
  set is rejected, NOT filtered down to the allowed address

#### Scenario: empty answer set is rejected for the public policy

- **GIVEN** a controlled resolver stub returning an empty answer set with
  `allow_internal` disabled (unit test
  `resolve_validated_addrs_rejects_empty_answer_set`)
- **WHEN** the validated resolution is computed
- **THEN** it fails with a "resolved to zero addresses" error (framework
  parity; this rejection is scoped to the public constructor path — the
  legacy `validate_server_url` stays byte-identical)

#### Scenario: failed DNS resolution is a validation error when internal is disallowed

- **GIVEN** a controlled resolver stub returning an IO error with
  `allow_internal` disabled (unit test
  `resolve_validated_addrs_rejects_failed_resolution`)
- **WHEN** the validated resolution is computed
- **THEN** it fails with a resolution error (DNS failure is a validation
  failure; no unpinned fallback occurs for the public policy)

#### Scenario: internal-opt-in fallback client still ignores environment proxies

- **GIVEN** `HTTP_PROXY` points at a loopback capture listener,
  `allow_internal` is enabled, and the server URL is
  `http://nonexistent.invalid:8080` (test
  `from_uri_fallback_ignores_environment_proxy`)
- **WHEN** `from_uri` constructs the endpoint and the producer executes a
  request
- **THEN** construction succeeds, the producer returns an error (the
  unresolvable target cannot be reached — the proxy would have answered its
  canned 200 had the traffic been sent there), and the capture proxy
  records nothing over a bounded quiet window

#### Scenario: from_uri resolves once and pins the controlled answer set

- **GIVEN** a controlled resolver stub that returns exactly the harness
  target's SocketAddr for the host `pin-target.invalid`, counts its
  invocations, with server_url `http://pin-target.invalid:<target-port>`
  and `allow_internal` enabled (unit test
  `from_uri_pins_controlled_resolution_with_single_lookup`)
- **WHEN** the public constructor's resolution path is exercised through
  the test resolver seam (`from_uri_with_resolver`, which delegates to the
  same internal path the public `from_uri` uses) and the producer executes
  a request
- **THEN** the stub was called exactly once (one lookup, no second
  resolution) and the target records the request — since the hostname
  cannot resolve through DNS, the request can only have reached the target
  through the pinned set reused from the stub's answer

#### Scenario: pinned client reaches its target without DNS

- **GIVEN** a harness HTTP target bound to loopback and a non-resolvable
  `.invalid` hostname (unit test
  `pinned_http_client_reaches_target_without_dns`)
- **WHEN** the internal pin builder pins that hostname to the target's
  address and a GET is issued to `http://<hostname>:<port>/`
- **THEN** the target records the request and the response is a success —
  exact pin reuse, since the hostname cannot resolve through DNS

### Requirement: Keycloak hardened HTTP client disables environment proxies

The `hardened_http_client` helper SHALL construct clients that ignore proxy
configuration from the process environment, in addition to its existing
redirect-disabled posture and bounded connect (10 s) and request (30 s)
timeouts. Its signature and visibility SHALL NOT change. The helper remains
DNS-unpinned; its guarantee is environment-proxy safety only.

#### Scenario: hardened client ignores HTTP_PROXY

- **GIVEN** `HTTP_PROXY` points at a loopback capture listener (test
  `hardened_http_client_ignores_environment_proxy`)
- **WHEN** a request is made through `hardened_http_client` to a loopback
  HTTP target
- **THEN** the target records the request and the capture proxy records
  nothing over a bounded quiet window

