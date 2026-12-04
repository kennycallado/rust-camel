# Egress security contract: native rust-camel HTTP producer vs Cloudflare Worker producer

Date: 2026-12-04. Read-only research. Repo: `cf-workers-spike` worktree (HEAD `7bc0afe5c`). No cargo run.
Evidence tags: **[STABLE-DOC]** official Cloudflare docs read 2026-12-04; **[EXPERIMENTAL-BETA]** documented beta/new feature; **[OSS-SOURCE]** workerd/Rust source, not a production promise; **[UNVERIFIED]** not documented or not tested.
Paths below are relative to the repo root. `http/ssrf.rs` = `crates/components/camel-http/src/ssrf.rs`; `http/lib.rs` = `.../camel-http/src/lib.rs`.

**Bottom line.** A Worker `http` producer cannot honestly claim SSRF parity with the native producer. The native producer resolves DNS itself, classifies every resolved IP, and pins the socket to those IPs (G6-G8, G11). `fetch()` takes a URL, resolves it on Cloudflare's side, and offers no pinning hook. What the Worker can offer is **destination confinement by construction**: an operator-authored fixed destination, or a Service Binding, with exchange data never reaching the URL. That is a different guarantee (reduced attacker choice), not an equivalent one.

---

## Part A: native contract

### A.1 Principles (ADRs)

- ADR-0032 (`docs/adr/0032-exchange-data-trust-boundary.md:10-14`): operator config is trusted; exchange headers/body/properties are untrusted. Nothing untrusted may drive a control-plane, resource or interpretable-sink decision without validation, bounding or a capability check. The outbound URL is named a "resource decision" in ADR-0071.
- ADR-0033 (`docs/adr/0033-...fail-closed-startup-validation.md:10-18`): fail-closed defaults, per-item escape hatches, no global "disable hardening" switch.
- ADR-0071 (`docs/adr/0071-http-outbound-url-policy.md`): `CamelHttpUri`/`CamelHttpPath`/`CamelHttpQuery` composition. The `allowedUriHosts` fence is **opt-in** (§4 compatibility exception). By default inbound `CamelHttpPath`/`CamelHttpQuery` are reflected into the outbound URL (§2).
  - Stale text: ADR-0071 "Consequences" says redirect hops are NOT fence-checked. The code does check them (`http/ssrf.rs:443-455`, rc-sxe1x).
- ADR-0081 (`docs/adr/0081-...cleartext-egress-policy.md:50-62`): cleartext `http://` to a PUBLIC target needs per-endpoint `allowCleartext=true`, independent of `allowInternal`, for the initial URL, override and every redirect hop. The flag "approves a transport, it does not confine hosts".
- ADR-0102 §7 (`docs/adr/0102-sse-consumer-scheme.md:223-236`): every SSE connect/reconnect re-runs SSRF validation, fresh DNS + pinned client, TLS config incl. expired-cert allowlist, and the redirect seam (redirects only inside the connect phase).
- `SsrfPolicy` (`crates/camel-api/src/ssrf.rs:25-38`): `PublicHttpsOnly` (default) and `AllowInternal`. camel-auth uses it for JWKS/introspection/OAuth2. In the spike worktree `build_ssrf_pinned_client` already has a wasm32 twin that returns `AuthError::ConfigError("... unsupported on wasm32")` (`crates/services/camel-auth/src/http_client.rs:53-62`).

### A.2 Numbered guarantees of the native `http`/`https` producer

Tags: **[PURE]** pure string/URL logic, portable to wasm; **[PIN]** depends on in-process DNS resolution + connect-to-validated-IP; **[LOCAL]** depends on local socket/TLS/client-builder control.

| # | Guarantee | Where | Depends on |
|---|---|---|---|
| G1 | Only `http`/`https` schemes; others rejected before any I/O | `http/ssrf.rs:39-48` | PURE |
| G2 | IP-literal hosts (after WHATWG normalisation: decimal/hex/octal/short forms fold to dotted IPv4) are rejected unless `allowInternal`. Classifier: private, loopback, link-local, broadcast, multicast, unspecified, `0/8`, CGN `100.64/10`, `198.18/15`, `240/4`; v6 loopback/ULA/link-local/site-local/multicast; v4-mapped, NAT64 `64:ff9b::/96`, 6to4 `2002::/16` and Teredo `2001::/32` recursed or blocked | `http/ssrf.rs:73-109`; `camel-api/src/ssrf.rs:60-144` | PURE (but the parser used must match the one that sends: same `url` crate through reqwest) |
| G3 | Public IP literal over cleartext `http://` rejected unless `allowCleartext` (ADR-0081) | `http/ssrf.rs:84-91,102-108` | PURE |
| G4 | Domains `localhost`, `127.0.0.1`, `0.0.0.0`, `local` rejected unless `allowInternal`. Exact match only; `foo.localhost` is not caught here | `http/ssrf.rs:110-121` | PURE (hygiene, not a security boundary) |
| G5 | Operator `blockedHosts` denylist: case/trailing-dot normalised, covers subdomains. Default empty | `http/ssrf.rs:55-70`; default `config.rs:210` | PURE |
| G6 | Hostname resolved in-process (5 s timeout); **every** resolved IP classified; blocked IPs filtered; zero left or zero resolved = error (fail-closed) | `http/ssrf.rs:133-169`, `273-317` | **PIN** |
| G7 | Cleartext `http://` to a hostname that resolves to a public IP rejected unless `allowCleartext` (also under `allowInternal`) | `http/ssrf.rs:304-314` | **PIN** |
| G8 | **DNS pinning**: client built with `resolve_to_addrs(host, validated_addrs)`, so the connection goes only to the addresses that were validated. Closes the validate-then-connect rebinding TOCTOU | `http/lib.rs:3329-3353`; `camel-http/src/tls.rs:52-54`; ADR comment `http/ssrf.rs:257-259` | **PIN + LOCAL** |
| G9 | Env/system proxies disabled (`no_proxy()`: "env proxies bypass resolve_to_addrs"); configured `proxy_url` rejected at config validation | `tls.rs:42`; `config.rs:232-236` | LOCAL |
| G10 | reqwest auto-redirect disabled; `followRedirects` default **false**; if enabled, `maxRedirects` default 10 and `HttpConfig` rejects >20 | `tls.rs:47-50`; `http/lib.rs:407-421`; `config.rs:202,220-226` | LOCAL (disable) + PURE (limits) |
| G11 | With `followRedirects=true`, **each hop** is re-validated: `allowedUriHosts` fence, SSRF classification, fresh DNS resolve, pinned client from cache | `http/ssrf.rs:443-481` | **PIN** (the DNS part); fence is PURE |
| G12 | Cross-origin redirect strips `Authorization`, `Cookie`, `X-API-Key`, `X-ApiKey`, `X-Auth-Token`, `Api-Key`, `ApiKey`; https→http additionally strips `Proxy-Authorization`. Same-origin hops keep all headers | `http/ssrf.rs:14-30,406-434` | PURE |
| G13 | Redirect method rewrite (303 and POST+301/302 become GET) and body drop on rewrite. Only 301/302/303/307/308 are followed; a missing `Location` is an error | `http/ssrf.rs:379-403,411-441` | PURE |
| G14 | `bridgeEndpoint=true`: exchange `CamelHttpUri`/`CamelHttpPath`/`CamelHttpQuery` ignored; URL = authored base + endpoint query. Default is **false** | `http/lib.rs:2869-2890`; `369-374` | PURE |
| G15 | Non-bridge: `CamelHttpUri` replaces the base URL (**unfenced unless `allowedUriHosts` is set**), then `CamelHttpPath` is appended and `CamelHttpQuery` merged. Operator query wins collisions | `http/lib.rs:2892-2995`; ADR-0071 §1-4 | PURE |
| G16 | `allowedUriHosts` fence (opt-in): exact host (+ optional port, default 80/443), IPv6 bracket form, case-insensitive. Fails closed on parse error or no host. Malformed or empty option fails **endpoint creation** (load time). Never matched on IPs resolved from the name | `http/lib.rs:3021-3050,3062-3084,423-426,2901-2908` | PURE |
| G17 | Query bytes validated: forbidden bytes (space, `#`, non-ASCII, `'`) are a resolve error, never silently re-encoded. Authored bytes are emitted verbatim (no dot-segment collapse); the `url` parse is validation only | `http/lib.rs:3172-3195,2873-2889` | PURE |
| G18 | Outbound header filter: drops `Camel*` namespace, `skipRequestHeaders`, hop-by-hop (`connection, keep-alive, proxy-authenticate, proxy-authorization, te, trailer, transfer-encoding, upgrade, proxy-connection`), `host`, `content-length`, and headers named in `Connection:`. **Not dropped by default: exchange `Authorization`, `Cookie`, `X-*`** | `http/lib.rs:4140-4189`; `header_policy.rs:13-23,110-116` | PURE |
| G19 | Endpoint credentials (`authMethod=Basic/Bearer`) are attached to **whatever URL results** when not bridged (skipped under `bridgeEndpoint`). With an unarmed fence plus an untrusted `CamelHttpUri`, endpoint credentials go to the attacker-chosen host (HTTPS public is allowed) | `http/lib.rs:3446-3484` | PURE (a **weakness** to disclose) |
| G20 | Credential redaction in logs/errors: userinfo, query and fragment masked; unparseable URLs fail-closed to a sentinel (ADR-0051) | `http/lib.rs:3245-3271` | PURE |
| G21 | Request body cap `maxBodySize` (default 10 MiB) for materialised bodies. **Stream bodies are not capped** | `http/lib.rs:3515-3516,338-344`; stream arm `3496-3513,3565-3573`; `config.rs:184` | PURE |
| G22 | Response cap `maxResponseBytes` (default 10 MiB): `Content-Length` pre-check plus running total on the stream; error response body truncated to 4096 bytes in `HttpOperationFailed` | `http/lib.rs:3606-3646,3279-3287` | PURE (stream chunk loop) |
| G23 | Timeouts: connect 5 s (client builder), per-request `responseTimeout` (default 30 s via `from_uri_with_defaults`), body read `readTimeout` (default 30 s), DNS 5 s | `tls.rs:43`; `http/lib.rs:307-313,3557,3606-3646`; `http/ssrf.rs:138-143` | LOCAL (connect/DNS) + PURE (read) |
| G24 | TLS: verification on by default (platform verifier, webpki fallback). `insecure`/`verifyPeer=false` is an explicit logged opt-in. `tls.strict` fails endpoint creation if CA/mTLS material cannot load. Pinned expired-cert allowlist (host + SHA-256 of leaf DER) | `tls.rs:37-110,779-814,824-887`; `tls_allowlist.rs:1-30`; `config.rs:41-123` | LOCAL |
| G25 | Pinned-client cache: 64 entries, 60 s TTL; a changed resolution builds a new pinned client | `client_cache.rs:37-47`; spec `http-emission-correctness` "Pinned DNS client reuse" | **PIN** |
| G26 | Cookies unsupported (`cookieHandling` rejected at load) | `http/lib.rs:363-366` | PURE |
| G27 | `throwExceptionOnFailure` default true (non-2xx becomes an error with redacted URL) | `http/lib.rs:3648-3674` | PURE |
| G28 | SSE consumer re-runs G1-G11 and G24 on every connect | ADR-0102 §7; `sse.rs:821-843` | **PIN** |

### A.3 What is validated at load time vs run time (native today)

- **Load time (`create_endpoint` / `from_components`)**: scheme is http/https, bool and number option parsing, `allowedUriHosts` parse, `cookieHandling` rejected, `authMethod` completeness (`http/lib.rs:279-480,620-650`), `HttpConfig::validate` (`config.rs:219-243`), strict-TLS material (`tls.rs:824`).
- **Run time only**: base-URL parse, G1-G8, redirect checks. I found no load-time `Url::parse` of `base_url` and no load-time SSRF check (`validate_url_for_ssrf` is called only at `http/lib.rs:3327` and `sse.rs:821`). So even natively, a bad static host is a first-request failure.

### A.4 Dependence summary

- **Cannot be reproduced on a Worker (needs DNS pinning or in-process resolution):** G6, G7, G8, G11 (DNS part), G25, G28. These are exactly the rebinding and hostname-resolves-to-private defences.
- **Needs local socket/client-builder control:** G9 (moot on Workers: there is no env proxy, but also no control over the egress path), G24 (no custom CA, no `insecure`, no expired-cert allowlist; mTLS only via an mTLS binding), the connect and DNS timeouts of G23.
- **Portable pure logic:** G1-G5, G10 (limits), G12-G18, G20-G22, G26-G27. They remain true on a Worker only as long as the code that builds the request is the sole path to `fetch()`.

---

## Part B: Cloudflare Workers `fetch` semantics (official docs, 2026-12-04)

### B.1 Redirects, headers, subrequests, timeouts

1. `redirect` is `'follow' | 'manual' | 'error'`. If you pass a URL, the default is `follow`. [STABLE-DOC] https://developers.cloudflare.com/workers/runtime-apis/fetch/
2. `redirect: 'error'` rejects with `TypeError` **without contacting the destination**. It needs the `fetch_redirect_error` flag for compatibility dates before **2026-12-22**, and is the default on or after that date. Without support, `fetch(url,{redirect:"error"})` rejects before sending. [STABLE-DOC] https://developers.cloudflare.com/workers/configuration/compatibility-flags/#reject-redirects-in-fetch . Today is 2026-12-04, so any Worker we ship must set the flag explicitly or use `manual`.
3. `manual` returns the real status and headers (not an opaque redirect), so the adapter can see `Location`. [STABLE-DOC] https://developers.cloudflare.com/workers/runtime-apis/request/#redirect-handling
4. With `follow`, `Cookie`, `X-API-Key` and application headers are forwarded to the redirect target **across origins**. `Authorization` is stripped cross-origin only with `strip_authorization_on_cross_origin_redirect` (default for compatibility date ≥ 2025-09-01). Same-origin hops keep everything. [STABLE-DOC] https://developers.cloudflare.com/workers/runtime-apis/request/#properties (header caution) + compatibility-flags page. This is weaker than native G12.
5. Maximum redirect count for `follow`: not stated in the Workers docs. [UNVERIFIED] Each hop counts as a subrequest. [STABLE-DOC] https://developers.cloudflare.com/workers/platform/limits/#subrequests
6. Subrequest limits: 50/invocation Free, 10,000 default Paid (configurable). Six simultaneous connections waiting for headers (a 7th queues). Service-binding Workers share the connection limit. [STABLE-DOC] https://developers.cloudflare.com/workers/platform/limits/
7. **No default timeout and no time limit on individual subrequests** while the client stays connected. Work may be cancelled when the client disconnects or the response completes unless passed to `waitUntil` (30 s). The adapter must impose its own deadline. [STABLE-DOC] limits page, "Duration" and "Subrequests".
8. `AbortSignal` is accepted by `fetch` (`signal` option). `AbortSignal.timeout()` works but needs an active request context. `request.signal` fires on client disconnect for compatibility date ≥ 2026-11-17 (flag `enable_request_signal` before). Passing `request.signal` into `fetch` is manual. [STABLE-DOC] https://developers.cloudflare.com/workers/runtime-apis/request/ ; https://developers.cloudflare.com/changelog/post/2026-08-19-abort-signal-global-scope/ . workers-rs exposes `RequestInit::with_redirect(RequestRedirect::{Follow,Manual,Error})`; the exact name of its signal-taking send API was not verified. [UNVERIFIED]
9. Headers: Workers imposes very few restrictions (`Cookie` is an ordinary header). `Content-Length` is set by the runtime and user values are ignored. A non-`FixedLengthStream` body is sent chunked. [STABLE-DOC] Request/Response pages. Behaviour for `Host` and hop-by-hop headers on `fetch` is not documented. [UNVERIFIED]
10. A subrequest into Cloudflare-proxied origins that carries `CF-Connecting-IP`, a second `X-Forwarded-For`, or an `X-Forwarded-For` over 100 chars is rejected with Cloudflare error 1000. The header allowlist should drop `cf-*` and `x-forwarded-*`. [STABLE-DOC] https://developers.cloudflare.com/support/troubleshooting/http-status-codes/cloudflare-1xxx-errors/error-1000/
11. Body sizes: response body has **no enforced limit**; isolate memory is 128 MB shared. Buffering an oversized body gives `Memory limit would be exceeded before EOF`. Inbound body limits are plan-based; an outbound Worker request-body cap is not documented for plain Workers (DO/containers: 100 MiB). [STABLE-DOC] limits page. So the adapter must cap while streaming (native G22 logic is portable).
12. Cache: only `no-store`/`no-cache` accepted. `cf.*` properties (`cacheEverything`, `cacheTtl`, `resolveOverride`...) exist; unknown keys are silently ignored. [STABLE-DOC] Request page. Do not set `cacheEverything`/`cacheTtl` on egress carrying credentials.

### B.2 Where requests go, and what the platform blocks

13. **Known issue: "For Workers subrequests, requests can only be made to URLs, not to IP addresses directly"**; use an A/AAAA record in your zone. [STABLE-DOC] https://developers.cloudflare.com/workers/platform/known-issues/#fetch-to-ip-addresses . The doc does not say what happens (error vs allowed) for arbitrary public IP literals. [UNVERIFIED]
14. Error 1003 "Direct IP Access Not Allowed" is about direct access to a **Cloudflare** IP. It is not a general private-range policy. [STABLE-DOC] https://developers.cloudflare.com/support/troubleshooting/http-status-codes/cloudflare-1xxx-errors/error-1003/
15. **TCP `connect()`**: outbound to Cloudflare IP ranges is blocked; the error `proxy request failed, cannot connect to the specified address` is documented for "Cloudflare IPs, `localhost`, and private network IPs". Port 25 blocked. Sockets must be created inside handlers. [STABLE-DOC] https://developers.cloudflare.com/workers/runtime-apis/tcp-sockets/#considerations . This is a documented platform backstop for `connect()` only.
16. **For `fetch()` to private/loopback ranges, I found no official production statement.** What exists:
    - workerd (open source) documents `Network{allow=["public"]}` as the default `globalOutbound`. It exists "to prevent SSRF" and filters the **addresses returned by DNS lookup**; if none is permitted the host behaves as if the DNS entry did not exist ("exactly the format supported by `kj::Network::restrictPeers()`"). [OSS-SOURCE] https://github.com/cloudflare/workerd/blob/main/src/workerd/server/workerd.capnp (struct Network); Cloudflare engineer confirmation in workerd discussion #1523 ("By default, Workers are only allowed to fetch from the public internet ... to protect against SSRF"). Production-edge parity is **[UNVERIFIED]**; the docs do not promise it for the hosted platform.
    - Do not cite this as a Camel guarantee. It is useful as "defense-in-depth we expect but cannot document".
17. **Same-zone behaviour.** Without `global_fetch_strictly_public`, a global `fetch()` to a hostname in the Worker's own zone is "routed to the zone's origin server, ignoring any Workers mapped to the URL and also bypassing Cloudflare security settings". With the flag, it loops through the front door like an Internet request. The flag affects only global `fetch()`, not bindings, and has no effect in local `workerd`. [STABLE-DOC] https://developers.cloudflare.com/workers/configuration/compatibility-flags/#global-fetch-strictly-public ; https://developers.cloudflare.com/workers/runtime-apis/fetch/#fetch-a-hostname-in-a-partial-cname-zone . Consequence: an exchange-controlled host in the operator's own zone can reach the origin with WAF/Access bypassed. The worker profile should set `global_fetch_strictly_public` (to be tested on a deployed Worker).
18. `cf.resolveOverride` can redirect only between hostnames **within your zone**; it is not a general IP-pinning primitive. [STABLE-DOC] Request page.
19. DNS resolution for `fetch()` happens inside Cloudflare's stack. The Worker has no resolver API and cannot choose or pin the connected IP. A Worker can query DoH over `fetch` (a normal subrequest), but that answer is independent of the later `fetch` resolution, so it cannot be pinned. [UNVERIFIED as a negative; consistent with all docs read. Third-party analyses agree: nearvic.com "Three Ways Past My SSRF Guard", dev.to fecklesspleb.]

### B.3 Bindings and outbound control

20. **Service bindings**: configured statically in the caller's Wrangler config (`[[services]] binding=..., service=...`), exposed on `env`; "without going through a publicly-accessible URL"; a Worker can be unreachable from the Internet except via an explicit binding. `env.X.fetch(request)` needs a valid fully-qualified URL, but "the binding selects the target Worker". [STABLE-DOC] https://developers.cloudflare.com/workers/runtime-apis/bindings/service-bindings/ and `/http/`. An attacker-influenced Camel exchange can therefore only influence what goes **inside** the request (path, query, headers, body, and the URL host string the target Worker may read), never which Worker is called.
    - Confused-deputy residual: the target Worker sees `request.url`/headers verbatim, so it must not trust them. Cloudflare Access context is not propagated. [STABLE-DOC]
    - Cancellation propagates caller→callee; the status alone does not tell who cancelled. [STABLE-DOC]
    - Redirect semantics for a binding `fetch` follow the same init option. Set `manual` or `error` regardless. [UNVERIFIED for bindings specifically]
21. **mTLS certificate bindings**: `env.CERT.fetch(url)` has the same signature as global `fetch` but always presents the client certificate. It cannot be used to reach a Cloudflare-proxied zone (520). The destination is still the URL, so this is credential binding, not confinement. [STABLE-DOC] https://developers.cloudflare.com/workers/runtime-apis/bindings/mtls/
22. **Outbound Workers (Workers for Platforms)** intercept a user Worker's global `fetch()`. Use cases: allow/block lists, logging, credential injection. When enabled, user Workers lose `connect()`. They do **not** intercept service bindings, Workers VPC, Hyperdrive, mTLS bindings, other bindings or Durable Objects; "control which bindings you attach". Requires the Workers-for-Platforms dispatch-namespace setup. [STABLE-DOC] https://developers.cloudflare.com/cloudflare-for-platforms/workers-for-platforms/configuration/outbound-workers/
23. **Dynamic Workers `globalOutbound`** (`null` = block all network; or a `WorkerEntrypoint` gateway receiving every `fetch()` and `connect()`). Paid-plan only per the pricing page; no beta label seen, but it is new and Rust has no `LOADER` type. [STABLE-DOC] for the API, maturity [UNVERIFIED]. https://developers.cloudflare.com/dynamic-workers/usage/egress-control/
24. **Workers VPC** (`vpc_services`, `vpc_networks`; Cloudflare Tunnel/Mesh/WAN). The docs say beta. [EXPERIMENTAL-BETA] https://developers.cloudflare.com/workers-vpc/
    - **VPC Service**: destination (host+port, TLS settings) is fixed in the service definition. The host/port in the `fetch()` URL are **not** used for routing (host only fills `Host`/SNI; port ignored). Docs state it "prevents SSRF".
    - **VPC Network**: "the URL or address you pass at runtime determines the destination", so passing an untrusted URL is SSRF into your private network. It can also egress to the public Internet through Gateway (`cf1:network`) with Zero Trust DNS/HTTP/Network policies; only calls on the binding (not global `fetch`) go through Gateway. Efficacy against DNS rebinding is **[UNVERIFIED]**.
25. Env/secrets: secrets are environment variables whose values are not visible after creation; plaintext vars live in Wrangler config. Both arrive on `env`. `env` can also be imported from `cloudflare:workers` at global scope. [STABLE-DOC] https://developers.cloudflare.com/workers/configuration/secrets/ , /environment-variables/ , /runtime-apis/bindings/#importing-env-as-a-global

### B.4 URL parsing

26. Workers use a WHATWG-style `URL`; the docs name the WHATWG parser explicitly only for `Response.redirect()` (`response_redirect_url_standard`) and `WebSocket` URLs. The parser used internally by `fetch()` is not documented. [UNVERIFIED]
27. The Rust `url` crate (used by `validate_url_for_ssrf`) is a WHATWG implementation, but two implementations may differ on edge cases (IDNA/UTS46 version, unusual host forms, backslashes, tabs/newlines). Mitigation: validate on the **serialised** `Url::as_str()` and hand exactly that string to `fetch`; compare host/port after WHATWG normalisation; reject any input whose `Url::parse(x).as_str()` is not what the operator wrote (userinfo, backslash, `%2e%2e`, tab/newline, trailing dot).

### B.5 What the platform does not guarantee (checklist)

- Pinning the connected IP to the checked IP. [UNVERIFIED as impossible; no API exists.]
- Blocking private/loopback targets for `fetch()` in production. [UNVERIFIED; documented only for `connect()`. workerd source says default public-only.]
- Redirect-hop header stripping beyond `Authorization` (flagged). [STABLE-DOC]
- Any request, response or time cap on subrequests. [STABLE-DOC]
- Same-zone fetch going through WAF (needs `global_fetch_strictly_public`). [STABLE-DOC]
- Behaviour of `fetch()` against IP literals. [UNVERIFIED]

---

## Part C: contract options

### C.1 Concrete DNS-rebinding scenario

Native (what G6-G8 stop): the attacker controls the authoritative DNS of `evil.example` (TTL 0). Check #1 resolves it to `93.184.x.x` (public), so validation passes. The connect then re-resolves to `10.0.0.5`, and the request hits the internal service. Native resolves once, validates, and pins the socket to the validated addrs, so the second answer is never used.

Worker: the adapter can only see the hostname string. `fetch("https://evil.example/")` resolves inside Cloudflare. A hostname allowlist or blocklist sees no IP. Whether the second answer is blocked depends on a platform filter that the docs do not promise for `fetch()` in production (workerd's OSS default filters the resolved addresses; the hosted edge is [UNVERIFIED]).

Is it exploitable on Workers? **Cannot be ruled out from public docs, and its blast radius differs.** A Worker does not sit inside the operator's RFC1918 network. "Private" reaches Cloudflare-internal address space, which the platform is designed to refuse. [OSS-SOURCE, UNVERIFIED in prod] The more realistic damage paths on Workers are:
1. credential/exfil to an attacker-chosen *public* host (the same as native, and not stopped by IP policy anyway);
2. a same-zone hostname that bypasses WAF/Workers (B.2 #17);
3. a hostname the operator allowlisted whose DNS is later attacker-controlled (dangling CNAME, subdomain takeover, compromised DNS);
4. Workers VPC Network bindings (private network reachable by URL, B.3 #24).

**A hostname allowlist is NOT a substitute for DNS-level protection.** It narrows the choice to names the operator trusts, so the attack reduces to "someone controls the DNS of an allowlisted name". Native with `allowedUriHosts` plus pinning also defeats that case (the resolved IP of an allowlisted name is still classified); the Worker cannot. This must be disclosed as a residual.

### C.2 Option comparison

Columns: attack surface (URL normalisation, rebinding, redirects, credentials, sizes, timeouts, cancellation), residual guarantee, disclosure.

**Option 1: static operator-authored destination (absolute URL fixed in route/config; no exchange-derived URL components)**
- URL normalisation: operator-authored and validated at load; one parser path. No attacker-supplied string.
- Rebinding: attacker cannot choose the name. Residual = DNS of the operator's own host being compromised or taken over. Not defended (no pin). Disclose.
- Redirects: `manual`/`error`; any 3xx is an error. Otherwise forwarded `Cookie`/`X-API-Key` leak cross-origin (B.1 #4).
- Credentials: operator secret bound to the fixed origin. No credential leaves to an attacker host.
- Sizes/timeouts/cancel: adapter-imposed (cap while streaming; `AbortSignal.timeout`; link `request.signal`). Not platform-provided.
- Residual: "destination = what the operator wrote", not "destination is public/safe". Equals native `bridgeEndpoint=true` + static base (G14), minus G6-G8/G11.

**Option 2: exact origin allowlist (scheme+host+port), exchange supplies path only**
- Adds a path-injection surface: dot-segments, encoded slashes, `?`/`#`, backslash, `@`, double slashes, Unicode normalisation differences between Rust `url` and the platform parser (B.4). Needs strict path grammar and a post-parse equality check.
- Rebinding: same as Option 1, plus several allowlisted names to trust. Wildcards would widen it (do not allow).
- Credentials: bind credentials per origin entry, never per exchange.
- Residual: attacker chooses path/query on a trusted origin. Open-redirect or path-traversal on that origin can still re-route inside it.
- Native analogue: `allowedUriHosts` (G15/G16), but native additionally classifies the resolved IPs.

**Option 3: Service Binding transport (binding name from operator config; no URL)**
- URL normalisation and rebinding: no DNS or public-network step (B.3 #20). The attacker cannot choose the target Worker.
- Attacker controls only path/headers/body (what the Camel route lets through). The callee must authenticate and validate; request URL host is a dummy constant.
- Redirects: not a network hop in the usual sense; still set `manual`/`error` and treat 3xx as an error.
- Credentials: none forwarded by default. Inter-Worker auth is the callee's job (Access context is not propagated).
- Sizes/timeouts: connection limit shared with the caller (B.1 #6); apply the same size/time caps because the callee is untrusted from Camel's view.
- Residual: only reaches Workers in the same account. It does not give a way to call arbitrary external HTTP unless a gateway Worker is added (Option 4). Not an HTTP-component replacement; a new component or scheme (e.g. `cf-service:BINDING/path`, **proposal**).

**Option 4: trusted outbound gateway Worker (Camel Worker → service binding → gateway that does egress)**
- Moves egress policy into one small reviewed Worker (allowlist, header filter, size/time caps, `redirect:manual`, credential injection from its own secrets). The Camel Worker carries no external credentials.
- The gateway still does global `fetch`, so it inherits B.2 (no pin, no documented private-range block). It can add DoH resolution + classification as a **best-effort pre-check only** (rebinding remains possible between its check and the platform's connect). Do not call that pinning.
- To make egress **mandatory** (not just offered), the Camel Worker's own `fetch`/`connect` must be blocked: only via Workers-for-Platforms Outbound Worker or Dynamic Workers `globalOutbound: null` (B.3 #22-23). Otherwise the Camel Worker code can still call global `fetch`; the gateway is a convention, not an enforced boundary. This only matters if the threat model includes bugs in Camel's own Worker code; the current threat (untrusted exchange data) is covered by not putting data into URLs.
- Residual: extra hop, extra subrequests (counts against limits), and the gateway is a new trust root.

**Option 5: platform egress restrictions**
- Block everything: `globalOutbound: null` (Dynamic Workers [UNVERIFIED maturity]) or a WfP Outbound Worker. Neither protects bindings. Only for a Camel deployment run as a loaded user Worker, not for a normal Worker.
- Gateway egress policy: VPC Network binding `cf1:network` [EXPERIMENTAL-BETA]. Real DNS/HTTP/Network policies and logs, but URL-driven. Never pass exchange data into it.
- No account-wide "deny private" knob found for a normal Worker; `global_fetch_strictly_public` is the only relevant flag found (it addresses same-zone routing, not DNS).
- Residual: depends on beta/paid features; cannot be asserted from inside the Rust code.

**Option 6: native SSRF policy parity**
- Not achievable: G6, G7, G8, G11, G25, G28 need DNS pinning. Any wording like "same SSRF protection as native" is false. Offer instead a named profile (below) and an explicit non-equivalence notice.

### C.3 Native-guarantee coverage per option

`Y` = holds, `P` = holds only if the adapter code is the sole path to `fetch`, `-` = not available or not applicable.

| Native guarantee | 1 static | 2 origin allowlist | 3 service binding | 4 gateway | 6 native parity |
|---|---|---|---|---|---|
| G1 scheme | P | P | n/a | P | - |
| G2-G5 literal/hostname checks | P (load) | P | n/a | P | - |
| G6-G8, G11 resolve + classify + pin | - | - | n/a (no DNS) | - | **impossible** |
| G10/G12/G13 redirect policy | P (reject all) | P (reject all) | P | P | - |
| G14/G15/G16 URL from exchange | Y (forbidden) | P (path only) | Y (no URL) | P | - |
| G17 query validation | P | P | P | P | - |
| G18 header filter | P (use allowlist) | P | P | P | - |
| G19 credential binding | Y (fixed origin) | P (per origin) | Y (none) | P | - |
| G21/G22 size caps | P | P | P | P | - |
| G23 timeouts | P (adapter) | P | P | P | - |
| G24 TLS options (CA, insecure, expired allowlist) | - (platform TLS only) | - | n/a | - | - |
| G25/G28 pinned cache, SSE re-validation | - | - | n/a | - | impossible |

### C.4 Recommended first minimal contract ("worker-egress-v0")

Offer **Option 3 (Service Binding transport)** and **Option 1 (static operator-authored `https://` URL)** under one explicit worker profile. Ship Option 2 later, and only with the strict path grammar below. Do not offer Option 6.

Run-time behaviour:
1. Destination comes only from operator config: a binding name resolved from `Env`, or an absolute `https://host[:port]/path?query` fixed at load. `CamelHttpUri`, `CamelHttpPath`, `CamelHttpQuery`, `CamelHttpMethod` overrides are ignored (equivalent to forcing native `bridgeEndpoint=true`, G14), and the producer logs a debug drop. No exchange-derived URL component in v0.
2. `redirect: "manual"` (or `"error"` once the flag/compat date is in place); any 301/302/303/307/308 is a hard error. No redirect following in v0. Replace native `followRedirects` with a load-time rejection.
3. Request body: materialised only, cap `maxBodySize` (default 10 MiB in native; recommend lower on a 128 MB isolate); stream bodies rejected in v0.
4. Response: `Content-Length` pre-check plus running cap while streaming; `maxResponseBytes` default lower than native's 10 MiB (e.g. 5 MiB) given the 128 MB isolate. Cancel the body (`response.body.cancel()`) on overflow.
5. Deadline: `AbortSignal.timeout(responseTimeout)` combined (`AbortSignal.any`) with `request.signal`; mandatory (no platform timeout). Default 30 s, hard max configurable, not 0.
6. Headers: explicit **allowlist** (Content-Type, Accept, Accept-Language, operator-listed names), not a denylist. Always drop `Camel*`, `authorization`, `cookie`, `proxy-*`, `host`, `cf-*`, `x-forwarded-*`, `x-real-ip`, hop-by-hop (reuse `header_policy::excluded_outbound`, G18).
7. Credentials: only operator-configured, from Env secrets, attached only to the fixed origin. No forwarding of exchange `Authorization`/`Cookie`. Never in the URI.
8. Redaction: keep `redact_url_for_diagnostics` behaviour (G20). Log destination as origin+path only.
9. Compatibility flags for the Worker: `global_fetch_strictly_public`; `strip_authorization_on_cross_origin_redirect` (default ≥2025-09-01); `fetch_redirect_error` (explicit before 2026-12-22); no `cf` cache properties on egress.
10. Metrics keep bounded labels (ADR-0032 amendment): never the host or path.

Disclosure text for the worker profile (verbatim minimum):
- "Hosted `fetch()` resolves DNS outside this process. The producer cannot pin the connection to a validated IP and cannot classify resolved IPs. The native private-IP/DNS-rebinding protections (SSRF policy) do **not** apply."
- "Destination safety rests on operator-authored configuration. If DNS for the configured host is compromised or taken over, requests follow it."
- "Redirects are rejected. Request/response size and time limits are enforced by the adapter, not by the platform."
- "Custom CA, `insecure`, expired-certificate allowlist and proxy settings are not available; TLS is the platform's."
- "Same-zone destinations require `global_fetch_strictly_public`; otherwise they bypass Cloudflare security settings."

### C.5 Load time vs run time for the Worker profile

**Load time (route/endpoint validation; no I/O, no DNS)**
- Scheme is `https` only (or a binding scheme). `http://` rejected unless `allowCleartext=true` is present, preserving ADR-0081 consent; for a Workers VPC *service* binding plain `http` is encrypted to the tunnel (B.3 #24), so it can be allowed there. [EXPERIMENTAL-BETA]
- URL parses with `url::Url::parse` and the serialised form equals what the operator wrote; no userinfo, no fragment, no backslash or tab/newline, no `%2e`/`%2f` in the path, no trailing-dot or empty host.
- Host is a DNS name (not an IP literal: B.2 #13 says IP fetch is unsupported; also reject any literal that `is_ssrf_blocked_ip` flags, via the existing pure function). Reject `localhost`, single-label names, and `.local`, `.internal`, `.localhost` suffixes (hygiene, not security).
- Host and port equal a configured origin (Option 1: the one origin; Option 2: a member of the exact origin list; no wildcards). Reject `allowInternal`, `blockedHosts` (a denylist is meaningless here), `followRedirects=true`, `maxRedirects`, `tls.*`, `proxy`.
- Credentials: reject literal `authPassword`/`authBearerToken`/`authUsername` and URL-embedded secrets. Require an Env reference; the pre-interpolation provenance from `camel_dsl::env_interpolation` already marks which leaves came from `${env:}`.
- `${env:}` unresolved or empty after substitution: fail load. After interpolation re-run the URL checks on the **final** string (env values only strip control characters in `sanitize_env_value`, `camel-config/src/properties.rs:15-25`; `@`, `/`, `?` pass).
- Option bounds: `responseTimeout` present and ≤ max; `maxResponseBytes`/`maxBodySize` ≤ profile ceilings; `bridgeEndpoint` forced true; `allowedUriHosts` allowed only as the Option 2 origin list; the endpoint query must pass `validate_raw_query_span` (G17) and contain no keys from the consumed-option set.
- Binding scheme: binding name matches `^[A-Z][A-Z0-9_]*$` and must exist on `Env` as a service binding. Existence can only be confirmed when `Env` is available at start.
- Required compatibility flags present for the deployed Worker (deploy-time lint, not Camel).

**Run time (per request)**
- Deadline, size caps (stream), `redirect` mode, header allowlist, redirect = error, status gate, response body cancellation on overflow, redacted logging, bounded metric labels.
- If Option 2 ever lets the exchange supply a path: re-validate the path grammar per request (`[A-Za-z0-9._~!$&'()*+,;=:@/-]`, no `..` or `.` segments, no empty segment, no `%` except `%20`-style with uppercase hex of unreserved bytes, no `?`/`#`/`\`, max length), and recompose `origin + path` from validated parts. Never concatenate onto an exchange-chosen origin.
- Nothing about DNS or IPs can be checked at run time. State that in the contract; do not add a DoH "validation" and call it equivalent.

### C.6 `${env:}`, `Camel.toml` and secrets on Workers

Repo facts:
- `${env:NAME}` in route sources resolves through `interpolate_env_with(src, lookup)` (`crates/camel-dsl/src/env_interpolation.rs:112-124`); the default closure is `std::env::var`.
- `Camel.toml` leaves resolve through `resolve_tree_with(root, lookup)` (`crates/camel-config/src/config.rs:3385-3410`) and `CamelConfig::from_toml_value_with_env(value, lookup)` (`config.rs:2740-2750`), "Only deployment-time `${env:}` resolution runs, through `lookup`... no file is read: an embedded configuration is self-contained". `from_file_*` loaders use `ambient_lookup()` = `std::env::var` (`config.rs:3406`). Legacy `{{env:}}` uses `env::var` directly (`properties.rs:65-72`).
- On `wasm32-unknown-unknown` the Rust std environment backend is the "unsupported" one: `getenv` returns `None` (https://raw.githubusercontent.com/rust-lang/rust/master/library/std/src/sys/env/unsupported.rs). [OSS-SOURCE] So every `${env:X}` without a default fails (or takes its default) unless a custom lookup is injected.

Mapping for the Worker profile:
- Inject the lookup from `Env` at boot: `lookup(name) = env.var(name)` falling back to `env.secret(name)`; both are plain strings on `env`. Secrets are env vars whose values are not displayed after creation; plaintext vars live in Wrangler config and are visible. [STABLE-DOC] So the profile needs a name convention (e.g. `*_SECRET`/`*_TOKEN`) or a Camel-side marker (`${secret:NAME}` as a **proposal**), so lint can reject a secret read from a plaintext var and reject a URL `host` coming from a secret.
- Load lazily on first request or when `Env` is first available. Module-global access to `env` via `cloudflare:workers` is documented for JS; its Rust (`workers-rs`) equivalent was not verified. [UNVERIFIED]
- Use `from_toml_value_with_env` (virtual/embedded store seam) with `Camel.toml` embedded at build time. Do not embed secrets (ADR-0075 `--embed-secrets` is a native artifact decision). Binding names (service/KV/R2) come from Wrangler, not from Camel config. Camel config only references them by name.
- Per-environment variation (staging/prod) is Wrangler `vars`/`env.*`, not Camel profiles at runtime.
- Env values are operator-trusted (ADR-0032), but validate the **final** URL after substitution (load-time check list above).

### C.7 How an `http://host/path?...` endpoint URI is validated at load for the worker profile

1. Parse with the component's `UriConfig::from_uri` (existing). Reject unknown options (ADR-0033 `deny_unknown_fields` spirit) and the denied option set above.
2. Build the final URL string from `base_url` plus the authored raw query (`resolve_endpoint_query`, G17) and run: `Url::parse` → require `url.as_str()` normalisation-stable and equal to the authored string modulo scheme/host case and default port; scheme `https` (or `http` with `allowCleartext` and the cleartext disclosure); `host()` is `Host::Domain`; host matches the origin allowlist or the single static origin; no userinfo or fragment.
3. Bind the destination into a typed immutable value (`EgressTarget { origin, path, query }`) produced once at load. The producer receives only that value, never a raw string, so run-time code has no way to build another URL.
4. Fail load with a message naming the remedy (use a binding or fix the URL), never echoing credentials (`redact_url_for_diagnostics`).
5. Emit an explicit profile notice at load: "worker egress: no DNS pinning, destination confined by configuration" (warn once per endpoint, `log-policy: handler-owned`).

---

## Open questions and verification items

1. Does production `fetch()` refuse private/loopback ranges and filter DNS answers, as workerd's `Network` default does? Needs a deployed-Worker test or an official statement. [UNVERIFIED]
2. Maximum redirect hops for `redirect: "follow"`. [UNVERIFIED]
3. `fetch` to IP literals: error or allowed (known-issues page only says "URLs, not IPs"). [UNVERIFIED]
4. Redirect semantics for service-binding `fetch`. [UNVERIFIED]
5. workers-rs exact API for passing an `AbortSignal` to `Fetch` (`abort` module exists in `worker/src/lib.rs`). [UNVERIFIED]
6. Rust `Env` access outside handlers in workers-rs; ties to when the Camel context can load config. [UNVERIFIED]
7. Whether Gateway policies via `cf1:network` stop DNS-rebinding style targets; Workers VPC is beta. [EXPERIMENTAL-BETA, UNVERIFIED]
8. Whether the hosted `fetch()` parser differs from the Rust `url` crate on edge hosts (IDNA, backslash, tab/newline). [UNVERIFIED]
