# security Specification

## Purpose
The security kernel's runtime surface. Principals redact untrusted claims in
`Debug`, routes declare credential sources with ordered precedence,
credentials compare in constant time and never appear in diagnostics, named
providers register authenticators, and URL redaction has one canonical helper.
## Requirements
### Requirement: Principal Debug redaction of untrusted claims

The system SHALL NOT render the raw `claims` payload of `Principal` through the
`Debug` formatting path. The `claims` field SHALL render as the literal
`[REDACTED]` under any `{:?}` formatting. The retained fields (`subject`,
`issuer`, `audience`, `scopes`, `roles`) are an intentional operator-visible
allowlist of identity descriptors; only the free-form untrusted `claims` blob is
suppressed, because claims carry provider-mapped identity data (ADR-0032) that
may include personally identifiable information.

Note on achievable contract: a claim value may coincidentally equal a retained
descriptor (for example a `sub` claim equal to `subject`). The contract therefore
targets the claims payload itself: the `claims` field renders as `[REDACTED]`,
and any value that appears ONLY in `claims` (not in a retained descriptor) is
absent from the Debug output. It does not require the absence of strings that
also appear in the retained allowlist.

#### Scenario: Debug output redacts claims payload (compact formatting)

- **GIVEN** a `Principal` whose `claims` is a JSON object containing a sentinel
  key `piid` with value `SENTINEL_CLAIM_VALUE_9kq2` (a value that appears in no
  retained descriptor), and whose retained fields are populated
- **WHEN** the principal is formatted with `format!("{principal:?}")` (compact
  Debug)
- **THEN** the formatted string contains `claims: "[REDACTED]"`, does NOT
  contain `SENTINEL_CLAIM_VALUE_9kq2`, and DOES contain the retained descriptor
  values (`subject`, `issuer`, `audience`, `scopes`, `roles`)

#### Scenario: Debug output redacts claims payload (pretty formatting)

- **GIVEN** the same `Principal` as above
- **WHEN** the principal is formatted with `format!("{principal:#?}")` (pretty
  Debug)
- **THEN** the formatted string contains `[REDACTED]` for the `claims` field and
  does NOT contain `SENTINEL_CLAIM_VALUE_9kq2`

#### Scenario: serialization is unaffected

- **GIVEN** a `Principal` with populated `claims`
- **WHEN** the principal is serialized with serde (`Serialize`)
- **THEN** the serialized output contains the full `claims` value, because
  claims are the principal's legitimate data payload crossing the auth boundary

### Requirement: Route-declared credential sources

The route `security_policy` block SHALL accept an optional
`credential_sources` list. Each entry SHALL name one extraction source:
`authorization_header`, a query parameter, a cookie, or a custom header.
When the key is absent, the effective list SHALL be
`[authorization_header]` only (ADR-0033 fail-closed default). Unknown or
malformed source forms SHALL be rejected at route load time, not at request
time. Every transport consumer (HTTP, WS, MCP, gRPC) SHALL extract tokens
according to this declaration via the shared extraction helper. Sources the
transport cannot carry SHALL be rejected at route load time with an error
naming the source and the transport. Non-carryable sources by transport:
`ws:` and `mcp:` cannot carry `query_param`; `grpc:` cannot carry
`query_param` or `cookie` (`authorization_header` maps to the
`authorization` metadata key and `{header: {name}}` to the same-named
metadata key); `http:` and a `wasm:` source route with an http-listener
carry all four sources.

#### Scenario: default is header-only when key absent

- **GIVEN** a `from: http://` route with `security_policy: {roles: [...]}`
  and no `credential_sources` key
- **WHEN** the route is loaded and a request arrives with a valid Bearer
  token in the `Authorization` header
- **THEN** authentication succeeds exactly as before the change

#### Scenario: absent key rejects cookie-transported token

- **GIVEN** the same route without `credential_sources`
- **WHEN** a request arrives with no `Authorization` header and a valid token
  in a cookie
- **THEN** authentication fails with `Unauthenticated` (HTTP 401)

#### Scenario: malformed source form rejected at load

- **GIVEN** a route declaring `credential_sources: [{cookie: {}}]` (missing
  `name`)
- **WHEN** the route is loaded
- **THEN** loading fails with a parse error naming the field

#### Scenario: empty list and empty names rejected at load

- **GIVEN** routes declaring `credential_sources: []`, or
  `[{query_param: {param: ""}}]`, or `[{cookie: {name: ""}}]`
- **WHEN** each route is loaded
- **THEN** loading fails with an error naming the invalid entry

#### Scenario: invalid custom-header name rejected at load

- **GIVEN** a route declaring `credential_sources: [{header: {name:
  "Bad Header:"}}]` (not a valid HTTP header token)
- **WHEN** the route is loaded
- **THEN** loading fails with an error naming the header source

#### Scenario: sources on non-authenticating policy variant rejected at load

- **GIVEN** a route whose `security_policy` block declares only `ref`, only
  `wasm`, or only `permission` — no `roles` and no `scopes` — with a
  `credential_sources` key present
- **WHEN** the route is loaded
- **THEN** loading fails with an error naming the policy block, because
  `credential_sources` is supported only on the authenticating variants
  (`roles`, `scopes`)

#### Scenario: custom header source authenticates API key

- **GIVEN** a route declaring `credential_sources:
  [{header: {name: X-API-Key}}]` with the native credential store holding the
  key
- **WHEN** a request arrives with `X-API-Key: <valid key>` and no
  `Authorization` header
- **THEN** authentication succeeds and maps the stored principal

#### Scenario: gRPC honors declared custom-header source

- **GIVEN** a `from: grpc://` route declaring
  `credential_sources: [{header: {name: X-API-Key}}]` with the native
  credential store holding the key
- **WHEN** a gRPC request carries the token in the `x-api-key` metadata key
- **THEN** the request authenticates against the configured provider,
  matching HTTP behavior for the same declaration

#### Scenario: gRPC default remains authorization bearer

- **GIVEN** a `from: grpc://` route with no declared `credential_sources`
- **WHEN** a request presents `authorization: Bearer <token>` metadata
- **THEN** the request authenticates (existing default preserved)

#### Scenario: uncarryable source on gRPC rejected at load

- **GIVEN** a `from: grpc://` route declaring
  `credential_sources: [{query_param: {param: ticket}}]` or
  `[{cookie: {name: session}}]`
- **WHEN** the route is loaded
- **THEN** loading fails with an error naming the source and the transport,
  because gRPC metadata cannot carry query parameters or cookies

#### Scenario: uncarryable source on WS rejected at load

- **GIVEN** a `from: ws://` route declaring
  `credential_sources: [{query_param: {param: ticket}}]`
- **WHEN** the route is loaded
- **THEN** loading fails with an error naming the source and the transport,
  because a WebSocket route cannot carry a query-parameter credential source

#### Scenario: uncarryable source on MCP rejected at load

- **GIVEN** a `from: mcp://` route declaring
  `credential_sources: [{query_param: {param: ticket}}]`
- **WHEN** the route is loaded
- **THEN** loading fails with an error naming the source and the transport,
  because an MCP route cannot carry a query-parameter credential source

### Requirement: Multi-source extraction precedence

When multiple credential sources are declared, extraction SHALL try them in
declared order and use the first source that yields a value. A miss on every
declared source SHALL produce `Unauthenticated`. A source miss SHALL NOT
trigger the `trust_upstream_principal` path; that path stays gated on the
explicit flag.

#### Scenario: first-match-wins order

- **GIVEN** a route declaring `[{authorization_header}, {cookie:
  {name: session}}]`
- **WHEN** a request carries both a valid Bearer header and a session cookie
  holding a different (invalid) token
- **THEN** the `Authorization` header value is used and authentication
  succeeds

#### Scenario: fallback to second source

- **GIVEN** the same route declaration
- **WHEN** a request carries no `Authorization` header and a valid token in
  the `session` cookie
- **THEN** the cookie value is used and authentication succeeds

#### Scenario: all sources miss maps to 401

- **GIVEN** a route declaring `[{authorization_header}, {cookie:
  {name: session}}]`
- **WHEN** a request carries neither an `Authorization` header nor a
  `session` cookie, and `trust_upstream_principal` is not set
- **THEN** the response is HTTP 401, not 500

#### Scenario: source miss with preloaded principal and trust disabled

- **GIVEN** a route whose declared sources all miss, where the exchange
  carries a preloaded principal (component-owned extraction path), and
  `trust_upstream_principal: false` or absent
- **WHEN** the security policy evaluates
- **THEN** authentication fails with `Unauthenticated` (HTTP 401); the
  preloaded principal is not consulted

#### Scenario: explicit trust permits the fallback

- **GIVEN** the same route with `trust_upstream_principal: true` set
  explicitly
- **WHEN** the declared sources all miss and the exchange carries a
  preloaded principal
- **THEN** the policy evaluates against the preloaded principal

#### Scenario: WS activation does not silently enable trust

- **GIVEN** a `from: ws://` route with declared `credential_sources` and no
  `trust_upstream_principal` key
- **WHEN** a connection presents no credential in any declared source
- **THEN** the connection is rejected with 401 before policy evaluation;
  the activation mechanism itself never sets the trust flag

### Requirement: Credential redaction for non-header sources

Diagnostic output on the HTTP consumer path SHALL NOT render credential
values extracted from query parameters, cookies, or custom headers,
following ADR-0051. The contract covers every diagnostic boundary the
request-handling path emits — error-context logs and error replies — and any
access or diagnostic log added later inherits the same obligation.

#### Scenario: query-parameter token absent from diagnostic output

- **GIVEN** a route declaring `credential_sources: [{query_param:
  {param: token}}]`
- **WHEN** a request arrives with `?token=SENTINEL_QRY_42` and
  authentication fails
- **THEN** no tracing record emitted while handling the request contains
  `SENTINEL_QRY_42`, and the 401 reply body does not contain it

#### Scenario: cookie value absent from diagnostic output

- **GIVEN** a route declaring `credential_sources: [{cookie: {name:
  session}}]`
- **WHEN** a request arrives with `Cookie: session=SENTINEL_CKY_7` and
  authentication fails
- **THEN** no tracing record emitted while handling the request contains
  `SENTINEL_CKY_7`, and the 401 reply body does not contain it

#### Scenario: custom-header token absent from diagnostic output

- **GIVEN** a route declaring `credential_sources: [{header: {name:
  X-API-Key}}]`
- **WHEN** a request arrives with `X-API-Key: SENTINEL_HDR_9` and
  authentication fails
- **THEN** no tracing record emitted while handling the request contains
  `SENTINEL_HDR_9`, and the 401 reply body does not contain it

#### Scenario: credential value absent from the 401 error path

- **GIVEN** a route declaring any non-header source
- **WHEN** a request presents an invalid credential value in that source and
  authentication fails
- **THEN** neither the error reply body nor the error-context log contains
  the presented credential value

### Requirement: Constant-time comparison for every source

Token values extracted from any declared credential source SHALL be verified
through the shared constant-time credential store comparison. No source
SHALL introduce a comparison path with an early exit on length or content
mismatch.

#### Scenario: prefix credential does not authenticate

- **GIVEN** the native store holds credential `SENTINEL_FULL_9kq2` and a
  request presents `SENTINEL_FULL` (a strict prefix) in any declared source
- **WHEN** authentication runs
- **THEN** it fails with `Unauthenticated`, through the same store lookup
  used by every other source

### Requirement: WS parity for declared sources

The WS consumer SHALL resolve the same route-declared `credential_sources`
when authenticating inbound connections. When no sources are declared, WS
behavior SHALL remain unchanged (header-only default).

#### Scenario: WS authenticates cookie source with explicit trust

- **GIVEN** a `from: ws://` route with `security_policy` (`roles`),
  `trust_upstream_principal: true` declared on the route, and
  `credential_sources: [{cookie: {name: session}}]`
- **WHEN** a client connects presenting the `session` cookie with a valid
  token and no `Authorization` header
- **THEN** the connection authenticates and the policy evaluates against the
  principal the component verified from the cookie

#### Scenario: WS without the explicit flag rejects even valid tokens

- **GIVEN** a `from: ws://` route with `security_policy` (`roles`) and no
  `trust_upstream_principal` key
- **WHEN** a client connects with a valid Bearer token
- **THEN** the connection is rejected as unauthenticated (fail-closed;
  resolving declared or default sources never implies the flag)

#### Scenario: WS default unchanged

- **GIVEN** a `from: ws://` route with `security_policy` and no
  `credential_sources`
- **WHEN** a client connects as before the change
- **THEN** authentication behavior is identical to the pre-change default

### Requirement: Native multi-credential authentication

The runtime SHALL accept multiple native credentials declared as
`[[security.native.credentials]]` entries (each with `subject`, an env-based or
plaintext secret, `roles`, `scopes`) and authenticate each declared principal
through the existing `NativeCredentialStore`. Scalar `bearer_token` and
`api_key` fields SHALL keep working as single-entry equivalents.

#### Scenario: Two principals both authenticate

- **GIVEN** a Camel.toml with two `[[security.native.credentials]]` entries (subject `ops` with role `admin`, subject `svc` with role `service`) and a route requiring role `admin`
- **WHEN** a request presents the `ops` credential and another presents the `svc` credential
- **THEN** `ops` authenticates and passes the role check, `svc` authenticates but fails the role check with 403, and an unknown token value is rejected with 401

#### Scenario: api_key-only config starts

- **GIVEN** a Camel.toml with `[security.native]` declaring a credential consumed only via a non-bearer `credential_sources` entry (e.g. `{header: {name: X-API-Key}}`)
- **WHEN** the CLI starts
- **THEN** startup succeeds without requiring `bearer_token`, and the route enforces against the declared credential store

#### Scenario: Legacy scalar bearer_token still works

- **GIVEN** a Camel.toml with `[security.native]` using only scalar `bearer_token` + `subject` + `roles`
- **WHEN** the CLI starts and a request presents that token
- **THEN** behavior is identical to v0.29.0 single-credential enforcement

### Requirement: Native secrets from environment variables

Credentials declared via `[[security.native.credentials]]` with `secret_env`
SHALL be constructed using the store's env-var secret variant, failing closed
with a `ConfigError` when the variable is unset or empty.

#### Scenario: Env-based credential resolves at startup

- **GIVEN** `[[security.native.credentials]]` with `secret_env = "AUTH_SVC_TOKEN"` and `AUTH_SVC_TOKEN` set
- **WHEN** the CLI starts
- **THEN** the credential authenticates via the environment value, and no plaintext token appears in the Camel.toml

#### Scenario: Missing env var fails closed

- **GIVEN** `secret_env = "AUTH_SVC_TOKEN"` with `AUTH_SVC_TOKEN` unset
- **WHEN** the CLI starts
- **THEN** startup fails with a `ConfigError` naming the variable

### Requirement: Security credential placeholder resolution

ALL `[security.*]` string leaves SHALL be resolved through the shared `interpolate_env`
engine (`${env:NAME}` / `${env:NAME:-default}` syntax) under the strict gate — credential
leaves (`native.bearer_token`, `native.api_key`, every `native.credentials[]` entry's
`secret`/`secret_env`/`subject`/`roles`/`scopes`, `keycloak.client_secret`,
`oidc.client_secret`) and non-credential leaves (samples: `subject`, `issuer`,
`keycloak.realm`, `oidc.jwks_uri`; the walk is structural over every string leaf under
`[security.*]`, not an enumerated allowlist) — plus `[datasources.*]` connection leaves
(`db_url`, `provider`, the `ssl_mode`/`ssl_root_cert`/`ssl_cert`/`ssl_key` TLS fields, every
string under `extra` including SurrealDB `password`) and `[idempotent_repo]`/`[cache_repo]` leaves (`url` — a connection URL that may carry userinfo — and `sentinel_password`), which are treated as credential-class. Strict-class criterion: a
section is strict iff its string leaves reach an external authenticator or connection
secret; the prefix set (`security`, `datasources`, `idempotent_repo`, `cache_repo`) is declared once
(`STRICT_PREFIXES`) and consumed by both dispatch and tests.
EVERY leaf covered by the strict gate SHALL keep uniform fail-closed semantics: an unset env
var without a default yields `ConfigError`; a residual unresolved marker (legacy `{{`, or a
malformed/unconsumed `${` such as truncated `${env:` or `${notenv:x}`) after resolution
yields `ConfigError`; an escaped `$${env:...}` on a strict-gate leaf yields `ConfigError`
(the `:-` separator is NATIVE syntax under `${env:}` and resolves normally). The authenticator boundary guard (`NativeCredentialStore` construction
via `ensure_no_placeholder_markers`) SHALL carry forward unchanged as defense-in-depth.

#### Scenario: Placeholder resolves to real secret

- **Given** Camel.toml with `[security.native] bearer_token = "${env:APP_TOKEN}"` and env `APP_TOKEN=real-secret`
- **When** the config loads
- **Then** the native credential store accepts `real-secret` as the static token and rejects the literal `${env:APP_TOKEN}`

#### Scenario: Unset env var on a covered leaf fails closed

- **Given** `[security.native] bearer_token = "${env:APP_TOKEN}"` with `APP_TOKEN` unset
- **When** the config loads
- **Then** `load_config` returns `Err` (`ConfigError`) naming the field — the literal placeholder string is never installed as a live credential

#### Scenario: Single-colon default resolves normally

- **Given** `[security.native] bearer_token = "${env:APP_TOKEN:-fallback-tok}"` with `APP_TOKEN` unset
- **When** the config loads
- **Then** the credential resolves to `fallback-tok` without error

#### Scenario: credentials array secret resolves and fails closed

- **Given** `[[security.native.credentials]] secret = "${env:CRED_SECRET}"` with `CRED_SECRET` set (resp. unset, no default)
- **When** the config loads
- **Then** the entry's secret equals the env value (resp. `load_config` returns `Err` naming the entry)

#### Scenario: legacy braces rejected in security fields

- **Given** `[security.native] bearer_token = "{{env:APP_TOKEN}}"` (legacy syntax)
- **When** the config loads
- **Then** `load_config` returns `Err` with an actionable message naming the field and the `${env:}` replacement — regardless of whether `APP_TOKEN` is set

#### Scenario: Dash-prefixed default fails closed on any covered leaf

- **Given** `[security.native] bearer_token = "{{env:X:-changeme}}"` (legacy braces with shell separator)
- **When** the config loads
- **Then** `ConfigError` via the legacy pre-scan — never `-changeme`; whereas `[security.native] bearer_token = "${env:X:-changeme}"` (native syntax) resolves successfully to `changeme`

#### Scenario: malformed dollar marker rejected after resolution

- **Given** a security field whose resolved value still contains an unconsumed `${` marker (e.g. truncated `${env:` or `${notenv:x}`)
- **When** the config loads
- **Then** `load_config` returns `Err` naming the field (residual-marker strictness preserved)

#### Scenario: valid new-syntax security config passes the strict gate

- **Given** `[security.keycloak] client_secret = "${env:KC_SECRET}"` with `KC_SECRET` set
- **When** the config loads
- **Then** the resolved secret equals the env value — the residual check does not fire on consumed `${env:}` placeholders

#### Scenario: keycloak client secret fails closed when missing

- **Given** `[security.keycloak] client_secret = "${env:KC_SECRET}"` with `KC_SECRET` unset and no default
- **When** the config loads
- **Then** `load_config` returns `Err` (`ConfigError`) naming the field

#### Scenario: escaped placeholder rejected on strict-gate leaves

- **Given** `[security.native] bearer_token = "$${env:APP_TOKEN}"` (escape form)
- **When** the config loads
- **Then** `load_config` returns `Err` via residual-marker rejection — the literal placeholder text never reaches a credential store

#### Scenario: oidc client secret resolves

- **Given** `[security.oidc] client_secret = "${env:OIDC_SECRET}"` with `OIDC_SECRET` set
- **When** the config loads
- **Then** the resolved secret equals the env value

#### Scenario: Non-credential security leaf resolves

- **Given** `[security.keycloak] realm = "${env:KC_REALM:-main}"` with `KC_REALM` unset
- **When** the config loads
- **Then** the realm resolves to `main` and load succeeds (non-credential leaf, declared default)

#### Scenario: Datasource leaves resolve

- **Given** `[datasources.main] db_url = "${env:DB_URL}"` with `DB_URL=postgres://u:p@h/db`, `[datasources.main.extra] password = "${env:SUR_PASS}"` with `SUR_PASS=sur-secret`, `provider = "surrealdb"`, and TLS fields unset
- **When** the config loads
- **Then** `db_url` resolves to `postgres://u:p@h/db`, `extra.password` to `sur-secret`, and the provider/TLS leaves resolve through the same strict gate when placeholders are present

#### Scenario: Authenticator boundary guard rejects marker secrets

- **Given** a `NativeCredentialStore::try_new` call whose plaintext secret contains `{{` or an unconsumed `${env:` marker
- **When** the store constructs
- **Then** construction returns `Err` (defense-in-depth independent of config resolution)

#### Scenario: repository leaves resolve under the strict gate

- **Given** `[idempotent_repo] url = "${env:REDIS_URL}"` and `[cache_repo] sentinel_password = "${env:SENTINEL_PASS}"` with both vars set
- **When** the config loads
- **Then** both resolve to their env values; with `SENTINEL_PASS` unset and no default, load fails closed naming `sentinel_password`; an escaped `$${env:SENTINEL_PASS}` on either leaf is rejected (strict-class full-form rule)

### Requirement: OIDC-only configuration registers an authenticator or fails

An `[security.oidc]`-only configuration with a valid `issuer` and reachable
`jwks_uri` SHALL register a functioning JWT authenticator (issuer validation via
`LocalJwtValidator`). Malformed configuration (missing `jwks_uri`) or an
unreachable JWKS endpoint at startup SHALL fail with an explicit `ConfigError`.
Silent resolution to no authenticator is not a permitted outcome.

#### Scenario: Valid OIDC-only config protects routes

- **GIVEN** a Camel.toml with only `[security.oidc]` (issuer, jwks_uri, audience) and a route declaring `security_policy`
- **WHEN** the CLI starts and a request presents a valid JWT for that issuer
- **THEN** the request authenticates and reaches the route

#### Scenario: Missing jwks_uri fails closed

- **GIVEN** `[security.oidc]` without `jwks_uri`
- **WHEN** the CLI starts
- **THEN** startup fails with a `ConfigError` naming `security.oidc.jwks_uri` (no implicit Keycloak-style default)

#### Scenario: Unreachable JWKS at startup fails closed

- **GIVEN** `[security.oidc]` with a `jwks_uri` that does not respond at startup
- **WHEN** the CLI starts
- **THEN** startup fails with a `ConfigError` describing the unreachable JWKS endpoint

### Requirement: Named authentication providers

`SecurityCompileContext` SHALL hold authenticators keyed by provider name
(`keycloak`, `oidc`, `native`). Route `security_policy` MAY declare a `provider`
name. When exactly one provider is configured, an omitted `provider` SHALL select
it (back-compatible). When more than one provider is configured, a route SHALL
name one; route load SHALL fail otherwise, naming the available providers. An
unknown `provider` name SHALL fail route load.

#### Scenario: Mixed providers with explicit selection

- **GIVEN** a Camel.toml with both `[security.keycloak]` (human JWTs) and `[[security.native.credentials]]` (m2m), and two routes declaring `provider: keycloak` and `provider: native` respectively
- **WHEN** requests present a valid Keycloak JWT and a valid native credential
- **THEN** each route authenticates against its named provider

#### Scenario: Sole provider works without a provider key

- **GIVEN** a single-provider Camel.toml and routes without `provider` in `security_policy`
- **WHEN** the CLI starts
- **THEN** routes authenticate against the sole provider, exactly as pre-change single-provider configs

#### Scenario: Ambiguous provider fails at load

- **GIVEN** a multi-provider Camel.toml and a route whose `security_policy` omits `provider`
- **WHEN** the route is loaded
- **THEN** loading fails with an error naming the configured providers and the missing `provider` key

#### Scenario: Unknown provider fails at load

- **GIVEN** a route declaring `provider: saml` when no such provider is configured
- **WHEN** the route is loaded
- **THEN** loading fails with an error naming the unknown provider and the available ones

### Requirement: JWKS forced-refresh coalescing and cooldown

The camel-auth JWKS provider SHALL bound unknown-kid-triggered forced
refreshes such that at most one outbound JWKS request STARTS per provider per
forced-refresh interval (default 5 seconds), regardless of the number of
concurrent validation requests or the cardinality of unknown key IDs;
concurrent forced misses SHALL coalesce so that only one outbound request is
started per interval. Successful, failed, and cancelled forced refresh
attempts SHALL each consume the interval. When the interval has elapsed, the next unknown-kid request SHALL
be eligible to trigger a new forced refresh (key-rotation recovery bound — the
cooldown SHALL NOT permanently lock out rotation). Ordinary TTL-driven refresh
behavior (fresh-cache fast path, single-flight fetch, Cache-Control TTL
clamping) SHALL remain unchanged.

#### Scenario: Concurrent distinct unknown kids do not amplify fetches

- **GIVEN** a mock JWKS endpoint serving one key set, and a provider whose cache is primed and TTL-fresh but older than the forced-refresh interval
- **WHEN** 32 concurrent JWTs with syntactically valid headers, distinct unknown kids, and invalid signatures are validated
- **THEN** exactly one forced outbound JWKS request is started (prime fetch plus one forced fetch in total), and every token is rejected with a token-invalid error

#### Scenario: Failing provider honors cooldown

- **GIVEN** a primed, TTL-fresh cache and a mock JWKS endpoint that now returns HTTP 500
- **WHEN** a first unknown-kid token triggers a forced refresh that fails, followed by a second unknown-kid token within the forced-refresh interval
- **THEN** the first attempt performs one outbound request and returns a provider-unavailable error, and the second attempt starts no outbound request

#### Scenario: Cancelled forced refresh consumes the interval

- **GIVEN** a primed, TTL-fresh cache older than the forced-refresh interval
- **WHEN** a forced refresh is started and its future is dropped while the outbound request is in flight, then another unknown-kid token arrives within the interval
- **THEN** the follow-up attempt starts no new outbound request within the interval

#### Scenario: Rotated key is refresh-eligible after the interval

- **GIVEN** a cache primed with key set containing kid1, one forced attempt consumed, and the mock endpoint now serving a key set containing kid2
- **WHEN** the forced-refresh interval elapses and a correctly signed token with kid2 is validated
- **THEN** a new forced refresh is started, kid2 is found, and the token validates successfully

#### Scenario: TTL-driven refresh unchanged

- **GIVEN** a provider whose cached key set has exceeded its TTL
- **WHEN** signing keys are requested
- **THEN** the fresh-cache fast path misses, a single-flight fetch is performed, and concurrent requests coalesce on it exactly as before this change

### Requirement: Canonical URL redaction helper

The workspace SHALL provide one canonical string-based URL redactor,
`camel_api::redact`, for diagnostic surfaces that render URL text
(ADR-0051). The module SHALL expose a strict variant, a fail-closed
variant, and a query-allowlist variant, all built on one authority-window
scan. An authority window is the substring that begins immediately after
a maximal run of `/` and `\` characters and ends at the next `/`, `?`,
or `#`. A run made only of slashes opens a window when it is two or
more characters long. A run that contains a backslash opens a window
only when an RFC 3986 scheme prefix (alpha first character, then
alphanumeric, `+`, `.`, or `-`, then `:`) sits immediately before the
run: a backslash run of two or more characters needs any such prefix; a
single-backslash run needs a prefix of at least two characters, or a
one-character prefix when the candidate window content carries `:`
before its last `@` (credential-shaped content — `x:\user:pass@evil`
opens a window, `C:\Users\x@corp\file` does not).

The strict variant SHALL mask userinfo in every authority window (the
bytes from window start through the last `@` render as `***`), SHALL
truncate at the earliest `?` or `#`, SHALL append one `?[redacted]`
and/or `#[redacted]` sentinel per distinct introducer present, in
first-occurrence order, and SHALL cap the result at 256 bytes on a UTF-8
character boundary, reserving the sentinel byte budget before the cap so
a sentinel never renders split. The fail-closed variant SHALL return the
constant sentinel `[redacted]` and no other content when any authority
window contains `@`; otherwise it SHALL behave as the strict variant.
The query-allowlist variant is specified in the `jms` capability
(broker URL redaction).

Every diagnostic surface that renders URL text in camel-config,
camel-jms, and camel-http SHALL render byte-identical output for the
same input through the same variant, because all three consume this one
implementation.

#### Scenario: strict variant masks every window and composes sentinels

- **GIVEN** `https://user:pass@h/p?a=1#t=x` and
  `https://h//u2:p2@evil/` (later-window credentials parked in the path)
- **WHEN** each string passes through the strict variant
- **THEN** the first renders `https://***@h/p?[redacted]#[redacted]` and
  the second masks the later window's userinfo bytes (`u2:p2` never
  renders; `***@evil` does)

#### Scenario: fail-closed variant suppresses any window that carries credentials

- **GIVEN** a string whose any authority window contains `@`, such as
  `http://u:secretpw@host:99999/x`
- **WHEN** it passes through the fail-closed variant
- **THEN** the output is exactly `[redacted]`

#### Scenario: backslash authority runs window only when scheme-prefixed

- **GIVEN** `foo:\\user:pass@evil/` (non-special scheme, backslash
  authority), `http:\user:pass@evil\path` (single backslash after a
  two-character scheme), `x:\user:pass@evil` (single backslash after a
  one-character scheme, credential-shaped content), `C:\Users\x@corp\file`
  (drive path), and `\\server\x@y` (UNC path)
- **WHEN** each passes through the strict variant
- **THEN** the first three mask their userinfo (`***@`); the drive and UNC
  strings render unchanged — no qualifying scheme-prefixed backslash run
  windows them

#### Scenario: sentinel never splits at the byte cap

- **GIVEN** a URL whose pre-sentinel bytes exceed 245 bytes and whose
  query and fragment both exist
- **WHEN** it passes through the strict variant
- **THEN** the output is at most 256 bytes, ends with the complete
  `?[redacted]#[redacted]` sequence, and cuts on a UTF-8 character
  boundary

#### Scenario: cross-surface redaction identity

- **GIVEN** `http://h:99999/p?token=secret` (fails `url::Url::parse` on
  the port; no authority window carries `@`) rendered through the
  camel-config cache Debug path, the camel-jms broker log path, and the
  camel-http failure arm
- **WHEN** all three render diagnostics for it
- **THEN** every surface renders exactly `http://h:99999/p?[redacted]` —
  byte-identical, no query byte, no credential byte

#### Scenario: masking is idempotent on the composition path

- **GIVEN** `https://***@host/p?a=1#f` — a render that already carries
  an accessor-masked window
- **WHEN** it passes through the strict variant
- **THEN** the output is exactly `https://***@host/p?[redacted]#[redacted]`
  — the masked window rewrites to itself and each sentinel appends once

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

### Requirement: Local JWT not-before enforcement

The local JWT validation path (`LocalJwtValidator`) SHALL enforce the optional
`nbf` claim using `jsonwebtoken` validation with `validate_nbf = true` and the
library default leeway (60 seconds). `nbf` remains optional: a token without
`nbf` SHALL pass this check. A correctly signed token whose `nbf` is greater
than the current time plus the 60-second leeway SHALL be rejected as
`AuthError::TokenInvalid`; a token whose `nbf` is at or before the current
time, or within the leeway, SHALL be accepted when all other checks pass.
`jsonwebtoken` 11.1.0 rounds fractional numeric-date `nbf` values to whole
seconds before its whole-second comparison (`validation.rs:289,366-371`), so
the cutoff is whole-second granularity rather than sub-second precise. The
check applies to the shared signature-validation path used by both
constructor-fixed validation and request-scoped issuer/audience validation.
The introspection path's zero-leeway `nbf > now` check is unchanged; the
local path does not claim leeway parity with it. The rejection error SHALL NOT
include token bytes.

#### Scenario: future nbf beyond leeway is rejected

- **GIVEN** a correctly signed RS256 token with valid issuer, audience and
  expiry, and `nbf` one hour in the future
- **WHEN** `LocalJwtValidator::validate` is called on the token
- **THEN** validation fails with an `AuthError::TokenInvalid` error and the
  error message does not contain the token string

#### Scenario: nbf at or before now is accepted

- **GIVEN** a correctly signed RS256 token with valid issuer, audience and
  expiry, and `nbf` equal to or earlier than the current time
- **WHEN** `LocalJwtValidator::validate` is called on the token
- **THEN** validation succeeds and returns the mapped principal

#### Scenario: nbf within the default leeway is accepted

- **GIVEN** a correctly signed RS256 token with valid issuer, audience and
  expiry, and `nbf` ten seconds in the future (inside the 60-second leeway)
- **WHEN** `LocalJwtValidator::validate` is called on the token
- **THEN** validation succeeds and returns the mapped principal

#### Scenario: missing nbf is accepted

- **GIVEN** a correctly signed RS256 token with valid issuer, audience and
  expiry and no `nbf` claim
- **WHEN** `LocalJwtValidator::validate` is called on the token
- **THEN** validation succeeds and returns the mapped principal

### Requirement: Permission cache key binds the full principal

The permission decision cache SHALL derive its key from one canonical JSON
representation with a fixed outer field order over the full request and full
principal: subject, issuer, resource, action, requested scopes, request
context, principal roles, principal scopes, audience, and claims. The
representation SHALL NOT sort list elements or JSON object keys anywhere:
principal roles, principal scopes, audience, requested scopes, and arrays
inside claims/context preserve their list order, and claims/context objects
preserve their serialized key order, because the wrapped evaluator receives
the original request (and serialized claims/context JSON) and may be
order-sensitive under `serde_json/preserve_order`. Canonical JSON framing
SHALL make field boundaries unambiguous even when string fields contain NUL
bytes. Requests that differ in principal roles, principal scopes, audience,
claims, or any list or serialized object-key order SHALL NOT share a cached
decision, even when subject and issuer match. Cache keys SHALL remain SHA-256
hex digests and SHALL NOT store or log raw claims.

#### Scenario: fewer roles misses the cache

- **GIVEN** a cached grant for a principal with roles `["admin", "viewer"]`
- **WHEN** a request arrives with the same subject, issuer, resource, action,
  requested scopes, context, principal scopes, audience and claims but roles
  `["admin"]`
- **THEN** the cache key differs and the inner evaluator is invoked again

#### Scenario: different principal scopes miss the cache

- **GIVEN** a cached grant for a principal with scopes `["read", "write"]`
- **WHEN** a request arrives with the same subject, issuer, resource, action,
  `requested_scopes`, context, roles, audience and claims but principal
  scopes `["read"]`
- **THEN** the cache key differs and the inner evaluator is invoked again

#### Scenario: different audience misses the cache

- **GIVEN** a cached decision for a principal with audience `["camel-api"]`
- **WHEN** a request arrives with the same subject, issuer and remaining
  fields but audience `["other-api"]`
- **THEN** the cache key differs and the inner evaluator is invoked again

#### Scenario: different claims miss the cache

- **GIVEN** a cached decision for a principal whose claims object carries
  `{"tenant": "a"}`
- **WHEN** a request arrives with the same subject, issuer and remaining
  fields but claims `{"tenant": "b"}`
- **THEN** the cache key differs and the inner evaluator is invoked again

#### Scenario: same full principal hits the cache

- **GIVEN** a cached decision for a principal
- **WHEN** a second request repeats the same principal and request fields
- **THEN** the cached decision is returned and the inner evaluator is invoked
  once

#### Scenario: embedded NUL field boundaries stay distinct

- **GIVEN** two requests whose subject/issuer strings place a NUL byte on
  opposite sides of the field boundary (for example subject `"a\u{0}b"`,
  issuer `"c"` versus subject `"a"`, issuer `"b\u{0}c"`)
- **WHEN** the cache keys are computed
- **THEN** the keys differ

#### Scenario: reordered principal lists produce different keys

- **GIVEN** a principal whose roles, scopes, or audience are in one order
- **WHEN** the cache key is computed for an otherwise identical principal
  with any of those lists reordered
- **THEN** the keys differ

#### Scenario: order-sensitive evaluator cannot reuse a grant across reordered roles

- **GIVEN** a cached grant produced by an evaluator that distinguishes
  `roles = ["a", "b"]` from `roles = ["b", "a"]`
- **WHEN** a request with the same subject and request fields but the
  reordered roles arrives
- **THEN** the cache misses, the inner evaluator is invoked again, and its
  distinct decision is returned

#### Scenario: reordered claims or context object keys produce different keys

- **GIVEN** a request whose claims object (or context object) keys are in one
  serialized order, with `serde_json/preserve_order` enabled
- **WHEN** the cache key is computed for an otherwise identical request with
  those object keys in a different serialized order
- **THEN** the keys differ

#### Scenario: order-sensitive evaluator cannot reuse a grant across reordered claims keys

- **GIVEN** a cached grant produced by an evaluator that distinguishes
  serialized claims `{"b":2,"a":1}` from `{"a":1,"b":2}`
- **WHEN** a request with the same subject and request fields but the
  reordered claims object arrives
- **THEN** the cache misses, the inner evaluator is invoked again, and its
  distinct decision is returned

#### Scenario: request and claims array order stays significant

- **GIVEN** a cached request with requested scopes `["a", "b"]` and claims
  array `[1, 2]`
- **WHEN** the cache key is computed for the same request with requested
  scopes `["b", "a"]` or with claims array `[2, 1]`
- **THEN** the keys differ

