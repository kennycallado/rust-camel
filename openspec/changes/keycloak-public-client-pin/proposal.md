# Proposal: keycloak-public-client-pin

## Why

The public Keycloak client path leaks credentials through an
environment-configured proxy (bd **rc-0awot**, hardening, low severity).
`hardened_http_client()` (`camel-component-keycloak/src/lib.rs:225`) builds a
reqwest client without `.no_proxy()` or DNS pinning, and the public
`KeycloakEndpointConfig::from_uri` accepts any caller-supplied client after a
separate `validate_server_url` resolution. With `HTTP_PROXY` set, the
`from_uri` + `hardened_http_client()` pair sends the admin bearer token and
the exchange body to the proxy. Framework-built paths (JWKS, introspection,
UMA, `KeycloakComponent`) use `build_ssrf_pinned_client` and are not affected.
Reproduced with loopback fixtures in this mission's probe: the capture proxy
records `leaky-admin-bearer-token` and the request body while the target
records nothing. Same code shipped in v0.71.0–v0.75.0.

## What Changes

- `hardened_http_client()` gains `.no_proxy()` (LLM-component precedent,
  `camel-component-llm/src/lib.rs:146`); signature and visibility unchanged.
- `KeycloakEndpointConfig::from_uri` stops accepting a caller-supplied HTTP
  client (signature change, ticket-sanctioned structural option) and builds
  its own client: existing SSRF validation unchanged, then the client is
  pinned to the validated DNS resolution (`resolve_to_addrs`), no-proxy,
  redirect-disabled, hardened timeouts — the framework pattern, sync.
- `KeycloakComponent` is unchanged: it keeps `build_ssrf_pinned_client` and
  its pinned client; `create_endpoint` routes through a private
  `from_uri_with_client` constructor so framework-built behavior stays
  byte-identical.
- Regression tests: loopback-only, `HTTP_PROXY` pointed at a local capture
  listener; the bearer token and body must never reach the proxy.
- Excluded: rc-ucneu (per-caller timeout policy) stays out of scope; JWKS,
  introspection, UMA, and `camel-auth` are untouched; no manifest changes.

## Acceptance criteria

- Public API cannot issue Keycloak requests through an unpinned or env-proxy
  client on the `from_uri` path (construction-time guarantee; it does not
  cover later mutation of public config fields), with one explicit
  exception: the internal development opt-in (`allow_internal=true`) falls
  back to a no-proxy unpinned client when DNS resolution fails or returns
  an empty answer set. The helper gains `.no_proxy()` and remains
  DNS-unpinned — its guarantee is env-proxy safety only.
- A regression test with `HTTP_PROXY` set proves the proxy receives nothing
  while the direct target records the request.
- Existing SSRF validation semantics are preserved: `validate_server_url`
  stays byte-identical legacy code (framework path untouched); the new
  resolver used only by the public constructor adds empty-answer rejection
  (framework parity) and normalized IPv6 resolution (documented behavior
  change on that path only).
- `cargo test -p camel-component-keycloak` and the local gates pass.

## Risk budget

- API break: `from_uri` loses one parameter — no ADR-0090 register entry
  exists for it, crate API removals are acceptable in 0.x (ADR-0090).
- Residual (documented, not fixed): `AdminEndpointConfig`/`EventsEndpointConfig`
  remain plain data structs with public `http` fields — explicit
  caller-supplied clients are visible at the construction site, not the
  implicit leak class this ticket targets.
- Internal development opt-in (`allow_internal=true`) keeps its
  no-DNS-requirement contract: pinning is best-effort there.
