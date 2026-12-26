# Design: keycloak-public-client-pin

## Approach

All changes inside `camel-component-keycloak`. Two constructors, one
resolver scoped to the public path, one helper hardening. Review rounds 1–2
shaped points 2–5.

1. **`hardened_http_client()` (minimal)** — add `.no_proxy()` between
   `redirect(Policy::none())` and `connect_timeout`. Signature, visibility,
   and every other knob unchanged. Precedent: the LLM component documents
   `no_proxy` as the guard that stops environment proxies from bypassing
   `resolve_to_addrs` pinning (`camel-component-llm/src/lib.rs:146`). The
   helper remains DNS-unpinned (no URL context) — its guarantee is
   env-proxy safety only.
2. **Public `KeycloakEndpointConfig::from_uri` (structural)** — the ticket's
   structural option: the public constructor no longer accepts a
   caller-supplied HTTP client (signature drops the `http` parameter) and
   builds its own:
   - new internal `resolve_validated_addrs(server_url, allow_internal,
     lookup)` — parse, scheme check, ONE lookup call, reject an empty
     answer set ("resolved to zero addresses", framework parity), reject the
     whole set if any address is SSRF-blocked when `allow_internal` is
     false. The lookup is an injectable `Fn(&str, u16) ->
     io::Result<Vec<SocketAddr>>` (real `to_socket_addrs` in production,
     controlled stubs in tests). **This resolver is used ONLY by the public
     constructor** — see 3.
   - **`validate_server_url` stays byte-identical legacy code** (r2 finding
     1): its own parse/scheme/`to_socket_addrs`/blocked-IP loop, unchanged —
     bracketed IPv6 host lookup (`"[::1]"` fails getaddrinfo today and keeps
     failing), empty answer set still tolerated. The framework path keeps
     calling exactly this validator. Empty-answer rejection and normalized
     IPv6 resolution are scoped to the direct public `from_uri` path only;
     the consolidation to one blocking lookup applies to that path only.
   - **IPv6 behavior change on the public constructor path (documented)**:
     today `from_uri("http://[2001:db8::1]:443", false)` errors with
     "failed to resolve keycloak host '[2001:db8::1]'" (bracketed
     getaddrinfo failure — probe-confirmed). After: the resolver normalizes
     the host via `url::Host` (IPv6 without brackets), the lookup succeeds,
     and the policy decides — blocked address → SSRF error; public address
     → accepted and pinned. IPv6 loopback keeps erroring (SSRF), now with
     the SSRF message instead of the resolution message.
   - new internal `pinned_http_client(host, addrs)`:
     `resolve_to_addrs(normalized_host, addrs)` + `.no_proxy()` +
     redirect-none + connect 10s + request 30s — the framework builder
     knobs, sync (the auth helper is async and stays in `camel-auth`). The
     host string is normalized from `url::Host` exactly as the framework
     does (IPv6 without brackets). The validated set is pinned as-is: no
     second lookup.
   - **Pinning-skip contract (r1 finding 2, tightened r2).** Pinning is
     skipped ONLY for direct `from_uri` callers, ONLY when `allow_internal`
     is true, and ONLY on DNS resolution failure OR an empty answer set (a
     validation failure — bad scheme, blocked IP — is always `Err`). On
     skip, the client still disables environment proxies. This preserves
     the internal dev opt-in's no-DNS-requirement contract. Only
     `validate_server_url` stays DNS-free for `allow_internal=true`; the
     public `from_uri` always attempts resolution (best-effort) because
     pinning needs the answer set. Note for operators: the sync lookup
     means a slow resolver can block construction before the fallback
     engages.
   - **Policy level.** The public constructor enforces the
     `validate_server_url` semantics (its pre-existing behavior), now with
     pinning + no-proxy added. It does NOT adopt the framework's stricter
     `validate_uri` rules under `SsrfPolicy::PublicHttpsOnly`
     (HTTPS-required, private/loopback host-string rejection) or the
     `SsrfPolicy::AllowInternal` cleartext-over-public-IP rejection — those
     stay on the component path via `build_ssrf_pinned_client`, which never
     accepted such URLs anyway; nothing weakens.
3. **Component path preserved exactly (r1 finding 1, critical).**
   `KeycloakComponent::new()` KEEPS `build_ssrf_pinned_client` (its guards —
   failed/empty resolution rejection, `SsrfPolicy::PublicHttpsOnly`
   HTTPS-required + private/loopback host rejection,
   `SsrfPolicy::AllowInternal` cleartext-over-public-IP rejection — are all
   retained) and keeps the `http` field. `create_endpoint` calls a new
   `pub(crate) from_uri_with_client(uri, server_url, allow_internal,
   token_provider, http)` that runs the legacy `validate_server_url`
   (unchanged) and uses the provided framework-pinned client.
   Framework-built behavior is byte-identical to today. The claim "DNS
   fail-fast moves to create_endpoint" is withdrawn: `new()` still resolves
   the OAuth token endpoint through `ClientCredentialsProvider`; nothing
   about construction fail-fast moves.
4. **`EventsEndpointConfig::from_params`** keeps its `http` parameter and
   receives whichever client the caller chose (`from_uri`'s built client, or
   the component's framework client via `from_uri_with_client`). It does not
   validate or resolve today and does not start doing so.

## Probe log (red, pre-fix)

Loopback fixture `tests/proxy_no_leak.rs`: fake Keycloak target = harness
`HttpTestServer` on `127.0.0.1:0`; capture proxy = raw loopback listener;
`HTTP_PROXY` set through `EnvGuard` (canonical guard; reqwest snapshots the
proxy env at client-build time).

- `probe_leak_positive` (temporary, removed after evidence): **PASSED**
  pre-fix — proxy capture contains `leaky-admin-bearer-token` and
  `sensitive-body`; the target recorded zero requests. This proves the
  env-proxy leak on the old pair (IP-literal loopback URL); it does not
  speak to DNS pinning, the fallback, or the component policy — those are
  covered by the named tests below.
- The two committed contract tests **FAILED** pre-fix (target got 0
  requests — traffic went to the proxy). Post-fix they must pass: target
  records the bearer-token request and body, proxy records nothing,
  bounded 400 ms quiet window.
- IPv6 probe (r2, expert-confirmed): `(host, port).to_socket_addrs()` with a
  bracketed IPv6 host string fails where the normalized (bracket-free)
  lookup succeeds — motivating the from_uri-scoped normalization.

## Affected crates

- `camel-component-keycloak`: `lib.rs` (helper, resolver, pin builder,
  component wiring), `keycloak_endpoint.rs` (`from_uri` +
  `from_uri_with_client` + test-only resolver seam), in-crate test
  signature updates, `tests/proxy_no_leak.rs` (new). No other crate, no
  manifest change.

## Architecture boundaries

Components layer only. `camel-auth`'s `build_ssrf_pinned_client` and the
JWKS/introspection/UMA paths (which build their own clients inside
`camel-auth`) are untouched. The component path keeps its framework policy
untouched. The timeout policy change (rc-ucneu) stays out; the 30 s request
timeout is preserved as-is.

## Compatibility

ADR-0090 kept-surfaces register has **no entry** for
`KeycloakEndpointConfig::from_uri` or `hardened_http_client` — no
compatibility claim exists, and crate API removals are acceptable in a 0.x
minor release (ADR-0090, bd rc-v6wiz; no shim, no new ADR). The `from_uri`
signature change is the ticket's explicitly named structural option
("from_uri builds the pinned client itself (or becomes pub(crate))"); the
self-building shape is chosen over `pub(crate)` so the public entry point
stays usable and safe by construction. **Recorded for review at the merge
gate: this is a public signature change.**

## Residual risk (documented, not fixed)

- `AdminEndpointConfig` / `EventsEndpointConfig` remain plain structs with
  public `http` fields. The constructor guarantees cover CONSTRUCTION TIME
  only: they do not cover later mutation of the public `http` or
  `server_url` fields. Direct construction with an arbitrary client is
  explicit at the call site — a different surface from the implicit leak
  class this ticket closes. Out of scope here.
- Public-constructor policy stays at `validate_server_url` strength
  (http:// to a public IP with `allow_internal=false` remains accepted, as
  it is today); the component path under `SsrfPolicy::PublicHttpsOnly` /
  `AllowInternal` rules is stricter and unchanged.
- IPv6 literal server URLs change behavior on the public constructor path
  only (see Approach 2); the framework path and `validate_server_url` are
  untouched.

## Test design (r1 finding 3, tightened r2 — named, deterministic)

Proxy regressions (loopback, committed, `tests/proxy_no_leak.rs`):

- `admin_producer_never_sends_credentials_through_configured_proxy`:
  fixture = harness `HttpTestServer` target + raw loopback capture proxy +
  `EnvGuard`-armed `HTTP_PROXY`; action = public `from_uri` (new signature)
  → `KeycloakAdminProducer::call` with a body; assert = producer Ok, target
  recorded exactly one request with `Authorization: Bearer` header and the
  body, capture proxy silent over a bounded 400 ms window
  (`recv_timeout` under `spawn_blocking` — no unbounded waits, no sleeps).
- `hardened_http_client_ignores_environment_proxy`: same fixture style;
  action = direct GET through the helper; assert = target recorded one
  request, proxy silent.
- `from_uri_fallback_ignores_environment_proxy` (committed): fixture =
  capture proxy armed via `EnvGuard`; action = `from_uri` with
  `allow_internal=true` and `server_url = http://nonexistent.invalid:8080`,
  then drive the producer; assert = construction succeeds, the producer
  returns `Err` (the target is unreachable — proving traffic did not reach
  the proxy, which would have answered its canned 200), and the capture
  proxy is silent over the bounded window.

Pinning evidence (separate from the proxy regressions, controlled resolver):

- `pinned_http_client_reaches_target_without_dns` (in-crate unit test):
  fixture = harness target on loopback; action = build
  `pinned_http_client("pin-target.invalid", &[target_addr])` and GET
  `http://pin-target.invalid:port/`; assert = 200 from the target. A
  non-resolvable `.invalid` hostname only succeeds if the pinned address
  set is used — exact pin reuse, deterministic, no DNS control needed.
- `from_uri_pins_controlled_resolution_with_single_lookup` (unit, resolver
  seam): server_url = `http://pin-target.invalid:<target-port>` (a
  NON-resolving hostname — the request can only reach the target through
  the pinned set, eliminating the loopback-IP-literal false positive where
  plain DNS-free IP addressing would succeed even if `from_uri` discarded
  the answer) with `allow_internal=true`; the stub returns exactly the
  harness target's SocketAddr for that host and counts invocations; action
  = the test seam `from_uri_with_resolver` (same `from_uri_resolved` core
  the public constructor uses) → producer call; assert = the stub was
  called EXACTLY once (one lookup, no second resolution) and the target
  records the request (the pinned set from the stub's answer was reused).
- `resolve_validated_addrs_rejects_blocked_mixed_set` (unit, resolver
  seam): stub returns one allowed address and one SSRF-blocked address;
  assert = `Err` naming SSRF — the whole set is rejected, NOT filtered down
  to the allowed address (this is what distinguishes rejection from
  filtering).
- `resolve_validated_addrs_rejects_empty_answer_set` (unit, resolver
  seam): stub returns an empty set with `allow_internal=false`; assert =
  `Err` "resolved to zero addresses".
- `resolve_validated_addrs_rejects_failed_resolution` (unit, resolver
  seam): stub returns an IO error with `allow_internal=false`; assert =
  `Err` (DNS failure is a validation failure; no unpinned fallback for the
  public policy).

Framework-path coverage: existing suites (`admin_producer`,
`event_consumer`, `uma`, `introspection`, in-crate unit tests) pass
unchanged; in-crate `from_uri` call sites move to `from_uri_with_client` or
drop the client argument per the signature split. In-crate
`validate_server_url` tests keep passing unchanged (legacy code untouched).
