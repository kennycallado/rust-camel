# Authentication and authorization

The `camel-auth` crate validates bearer tokens, maps claims into a
`Principal`, and evaluates authorization decisions for route-level
`security_policy`. It is provider-neutral. OIDC presets for specific
providers live in component crates such as `camel-component-keycloak`.

## Architecture

The auth pipeline has three layers:

1. **TokenAuthenticator** validates a bearer or API token and returns a `Principal`. Implementations include `IntrospectionAuthenticator` (RFC 7662), `StaticTokenAuthenticator`, and `LocalJwtValidator`. `LocalJwtValidator` is JWKS-backed.
2. **ClaimsMapper** maps token or introspection claims into `Principal` fields: subject, roles, scopes, issuer, audience. `JsonPointerClaimsMapper` resolves JSON Pointer paths, so any OIDC provider works without code.
3. **PermissionEvaluator** evaluates resource, action, and scope requests and returns a `PermissionDecision`. Route-level `security_policy.permission` calls it.

`RemoteJwksProvider` fetches the signing keys from a remote JWKS endpoint. It caps the response body at 1 MiB. It clamps a parsed `max-age` to the range 60 to 3600 seconds. It resolves DNS with a 5-second timeout and rejects SSRF-blocked IPs. It pins the validated IPs into the HTTP client to close the time-of-check/time-of-use window. It disables redirects and applies 5-second connect and 10-second request timeouts.

The enforcement boundary is `SecurityPolicyLayer` in camel-core. It evaluates BEFORE route steps run. A granted decision stores `Principal` properties on the Exchange. A denied decision returns `Unauthorized` into route error handling.

See [ADR-0010](../adr/0010-security-policy-pre-pipeline-authorization.md) for the pre-pipeline authorization decision.

## Native auth

The native auth pipeline reproduces a Keycloak-style flow without external dependencies. It validates static credentials against a local store and applies role-based policies. The same pipeline works with a real Keycloak through `camel-component-keycloak`.

Register static credentials in `Camel.toml`. Each `[[security.native.credentials]]` entry binds a `subject` to a credential, supplied inline (`secret`) or by environment-variable reference (`secret_env`). Roles and scopes are optional:

```toml
[security.native]
subject = "native-user"
issuer = "native"

[[security.native.credentials]]
subject = "svc-orders"
secret_env = "ORDERS_SECRET"
roles = ["service"]
scopes = ["read:orders", "write:orders"]
```

The CLI builds a `NativeCredentialStore` from these entries and wraps it in a `StaticTokenAuthenticator`. Each entry maps its credential to a `Principal` with the entry's roles and scopes.

The example defines the bearer values it presents to the authenticator:

```rust,ignore
{{#include ../../../examples/security-keycloak/src/main.rs:keycloak-token-issuance}}
```

Validate a bearer value with `StaticTokenAuthenticator`:

```rust,ignore
{{#include ../../../examples/security-keycloak/src/main.rs:keycloak-validation}}
```

Apply a `RolePolicy` that checks for required roles:

```rust,ignore
{{#include ../../../examples/security-keycloak/src/main.rs:keycloak-role-policy}}
```

<details>
<summary>YAML equivalent for the secured route</summary>

The Rust example wraps `RolePolicy` in `BearerInjectingPolicy` to inject a
static demo token. In a YAML route, the bearer token arrives in the transport
`Authorization` header and the policy is declarative.

```yaml
routes:
  - id: admin-only-route
    from: timer:tick?period=2000&repeatCount=2
    security_policy:
      roles: [admin]
      all_required: true
    steps:
      - to: log:info?showHeaders=true
```

YAML `security_policy` accepts one of `roles`, `scopes`, `ref`, `wasm`, or
`permission` as its policy form. An optional `credential_sources` list
declares where the credential comes from (see below). Routes with
`security_policy` do not support the canonical hot-reload path.

</details>

## Credential sources

By default, a route reads its credential from the `Authorization` header
(ADR-0033). A browser cannot set that header on an `<img src>` request. Map
tiles served to Leaflet, MapLibre, or OpenLayers need another transport. The
`credential_sources` key names the extraction sources:

```yaml
routes:
  - id: tile-route
    from: "http://0.0.0.0:8080/tiles"
    security_policy:
      roles: [tile-user]
      credential_sources:
        - cookie: { name: session }
        - authorization_header
    steps:
      - to: "log:info"
```

Each entry names one source:

| Form | Meaning |
|---|---|
| `authorization_header` | Bearer token in the `Authorization` header |
| `query_param: { param: <name> }` | Token in a query parameter |
| `cookie: { name: <name> }` | Token in a cookie |
| `header: { name: <name> }` | API key in a named custom header |

Sources a transport cannot carry are rejected at route load:

| Transport | Rejected sources |
|---|---|
| `http:`; `wasm:` source routes with an HTTP listener | none — all four sources accepted |
| `ws:`, `mcp:` | `query_param` |
| `grpc:` | `query_param`, `cookie` |

On `grpc:`, `authorization_header` maps to the `authorization` metadata key and
`header: { name: <name> }` maps to the same-named metadata key.

Extraction runs in the declared order. The first source that supplies a
credential wins; later sources are fallbacks. When no source supplies a
credential, HTTP-style transports (HTTP, WS, MCP) fail the request with
`401` before policy evaluation, while gRPC returns `Unauthenticated`. Store
lookups run in constant time.

A server-mode `ws://`/`wss://` route whose compiled plan is `Authorized`
evaluates its policy once at the upgrade handshake against an admission
Exchange with an empty body; a denied principal returns `403` at the
upgrade (no connection, no pushes). `Authenticated` and `Public` plans
perform no policy evaluation at upgrade. Because the admission Exchange
has no frame content, a policy that requires frame content can deny the
handshake (fail closed). The per-frame policy layer continues to evaluate
every inbound frame. A per-frame denial in the route policy layer is an
accepted residual: the socket stays open and registered, and it still
receives server pushes.

Each server-mode connection has a lifetime deadline from the principal
integer `exp` claim (Unix seconds) and from `maxConnectionLifetimeMs` or
`max_connection_lifetime_ms` (default `0` = unlimited). The earlier bound
applies. An already-expired connection is not registered. At the deadline
the server removes the registry key at the close decision. An idle sink
that accepts the close frame within the 1 s close deadline gets close code
`1008`; an in-flight application write or a blocked sink is disconnected.

In-place path policy publication uses `WsAppState::publish_path_policy`
under the dispatch write guard. Established connections observe the current
path policy on a 1 s tick. The admitted authentication snapshot holds the
plan `provider_ref`, the retained `ProviderEntry` identity, and the
effective audience binding. An equal-content provider rebuild is a
different entry instance and fails closed: it closes protected sockets with
`1008`. A changed plan is evaluated within one shared 2 s evaluation
episode. Replacements share the budget and stale grants are discarded. A
timeout, error, or denial closes with `1008`; an absent entry or `Public`
plan keeps an established connection open.

The first `publish_path_policy` call or a start with a security context
marks the path managed. A managed path with an absent plan refuses new
admission with `403`. A legacy path that was never managed keeps the
`Public` pass-through. Stop removes the path state.

On a `ws://` route, a `roles` or `scopes` policy authenticates the token
extracted from the declared sources; the removed `trust_upstream_principal`
flag no longer exists, and exchange-property principal evidence never
authorizes.

Long-lived gRPC streaming responses are not re-checked against the token
`exp` after admission. That residual is tracked by `rc-d6rt5` and has no
code change in this work.

Load-time validation rejects malformed declarations: an unknown source form,
an empty cookie name, or a header name that is not a valid RFC 9110 token.

Diagnostic records never render a declared credential value. The 401 reply
body carries a generic reason only (ADR-0051). The operator sets
`SameSite=Lax` (or stricter) and `HttpOnly` on session cookies where the
cookie is issued. Cookie auth on state-changing verbs still requires CSRF
defense.

See [ADR-0059](../adr/0059-auth-extraction-path-divergence.md) for the
extraction architecture.

## WASM authorization policy

A WASM plugin can serve as an authorization policy. The plugin reads `camel.auth.*` properties from the Exchange and returns a grant or denial.

```rust,ignore
{{#include ../../../examples/security-wasm-policy/src/main.rs:wasm-policy-setup}}
```

> **Note:** Service registration is Rust API only. YAML routes compile to
> the same `RouteDefinition`. The service wiring stays in application
> code.

<details>
<summary>YAML equivalent for a production route</summary>

Register the WASM policy in `Camel.toml` under
`[security.policies.wasm.<name>]`, then reference it by name in the route.

```yaml
routes:
  - id: wasm-secured-route
    from: timer:tick?period=1000&repeatCount=5
    security_policy:
      wasm: role-check
    steps:
      - to: log:info?showHeaders=true
```

</details>

For production routes, prefer `Camel.toml` registration through `[security.policies.wasm.<name>]` with YAML `security_policy: wasm: <name>`.

See [ADR-0050](../adr/0050-wasm-sandbox-capability-posture.md) for the WASM sandbox capability posture.

## Security defaults

The startup-validation phase enforces fail-closed security defaults. Routes refuse to start when required configuration is missing. See [ADR-0033](../adr/0033-security-defaults-fail-closed-startup-validation.md) for the full policy.

**Reference**: [camel-auth crate](https://github.com/kennycallado/rust-camel/blob/main/crates/services/camel-auth/CONTEXT.md)
