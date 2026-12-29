# Design: http-blocked-hosts-redirect

## Approach

### Probe: confirmed in current code (main `4cfe8420d`)

- Initial URL path: `HttpProducer::call` (`lib.rs:3359`) calls
  `ssrf::validate_url_for_ssrf(&url, &config)`. That function checks
  `config.blocked_hosts` at `ssrf.rs:55-70`, then IP literals / internal
  domains, and returns. `resolve_initial_url_for_ssrf` then resolves DNS and
  pins addresses. The effective `blocked_hosts` field includes inherited
  global defaults (`blockedHosts` option; `lib.rs:359-364, 689-701`).
- Redirect hop path: `send_with_ssrf_safe_redirects` (`ssrf.rs:331`) parses
  `Location`, applies the `allowedUriHosts` fence (`ssrf.rs:448-455`), then
  calls `validate_redirect_target_for_ssrf` (`ssrf.rs:193-251`), which
  performs IP-literal checks / DNS resolution / cleartext checks only. It
  has no `blocked_hosts` parameter and the hop loop never consults
  `endpoint_config.blocked_hosts`. **Finding reproduced.**
- `blocked_hosts` matching (`ssrf.rs:50-69`): lowercases the parsed URL host
  string, strips trailing root dots, matches equal or a suffix preceded by
  `.` (subdomain coverage; `evilblocked.local` stays allowed). It matches
  against the parsed URL host only, so an exact IP-literal entry also
  matches an IP-literal URL host; it never matches against DNS answers.
- Existing tests: `test_validate_url_for_ssrf_blocks_and_allows_hosts`
  (`ssrf.rs:545`), `test_blocked_hosts_normalized_and_subdomain_aware`
  (`ssrf.rs:564`); redirect tests cover fence, cache, credential stripping,
  IP/cleartext — none cover `blocked_hosts` on a hop.
- SSE is a consumer (`CONTEXT-MAP.md:128`) sharing the redirect seam
  (`sse.rs:860, 882`); its `endpoint_config` (`sse.rs:808-813`) carries only
  `allow_internal`, `allow_cleartext`, and `follow_redirects`, so its
  effective blocklist is empty and this change adds no SSE configuration.
- Canonical coverage gap: `openspec/specs/http-url-resolution/spec.md`
  (redirect fence) covers `allowedUriHosts`; `openspec/specs/egress-cleartext-policy/spec.md`
  covers transport consent. Neither covers the operator blocklist on redirect
  hops before DNS. The delta fills that gap in `camel-http`.

### Fix

1. Add `pub(crate) fn host_is_blocked(host: &str, blocked_hosts: &[String]) -> bool`
   in `ssrf.rs` with the exact existing normalization and subdomain logic
   (string match on the parsed URL host; exact IP-literal entries preserved).
2. `validate_url_for_ssrf` calls it (behavior unchanged) and keeps the same
   `"Host '{}' is blocked"` `ProcessorError`.
3. In `send_with_ssrf_safe_redirects`, after the `allowedUriHosts` fence
   check (fence diagnostic precedence preserved: a host denied by both
   policies still fails with the fence error per
   `http-url-resolution/spec.md:199-206`) and **before**
   `validate_redirect_target_for_ssrf` (hence before DNS resolution), check
   the redirect target's parsed `host_str()` with
   `host_is_blocked(..., &endpoint_config.blocked_hosts)` and return the
   same `"Host '{}' is blocked"` error. A fence denial returns immediately;
   fence admission never overrides the blocklist and proceeds to this check.
   No DNS answer is matched.
4. `follow_redirects` and `allow_internal` defaults unchanged. No camel-api
   edit; the helper lives in camel-http.

### Tests (red first, deterministic, no system DNS)

Add a `#[cfg(test)]` task-local `ResolverSpy` in `ssrf.rs` consulted at the
top of `resolve_and_validate_host`: when active it increments a call counter
and returns the configured fake addresses instead of calling
`tokio::net::lookup_host`. Tests scope it around `send_with_ssrf_safe_redirects`
so no test ever touches system DNS, on red or green.

Named tests in `ssrf.rs` `mod tests`:

1. `host_is_blocked_semantics_table` — pure helper: exact, case, trailing dot,
   subdomain, nested subdomain, non-subdomain suffix (false), exact
   IP-literal entry, empty list.
2. `blocked_redirect_host_rejected_before_dns` — initial allowed 127.0.0.1
   entry → 302 → `http://blocked.local:{port}/hop` with
   `blockedHosts=blocked.local`; assert `Err`, exact
   `ProcessorError("Host 'blocked.local' is blocked")`, and resolver-spy call
   count 0. On red the hop resolves via the spy and returns `Ok(200)`, so
   the assertion fails deterministically.
3. `blocked_redirect_subdomain_rejected_before_dns` — same with
   `http://api.blocked.local:{port}/hop`; assert the same error naming
   `api.blocked.local` and resolver-spy call count 0.
4. `allowed_redirect_still_followed_with_blocklist` — positive control:
   allowed initial host → 302 → allowed hop returns 200 with an unrelated
   `blockedHosts` entry.
5. Initial-URL rejection: existing `test_validate_url_for_ssrf_blocks_and_allows_hosts`
   and `test_blocked_hosts_normalized_and_subdomain_aware` stay green; keep an
   exact `ProcessorError("Host 'blocked.local' is blocked")` assertion for an
   initial blocked URL.
6. `fence_error_precedes_blocklist_for_dual_denied_host` — a host excluded by
   the `allowedUriHosts` fence whose domain is also in `blocked_hosts` yields
   the fence error; and a host admitted by the fence but blocked
   (`allowedUriHosts=blocked.local, blockedHosts=blocked.local`) yields the
   blocked-host error.

Temporary 302/200 servers use the existing `spawn_302_responder` /
`spawn_200_responder` helpers; no free-port bind, no raw external HTTP, no
sleeps.

## Affected crates

- `camel-http`: `src/ssrf.rs` (helper extraction, hop check, test spy and
  tests), `CONTEXT.md` (one sentence about `blockedHosts` on redirect hops if
  the wording needs it), plus the change dir delta spec.

## Architecture boundaries

Component-layer only (camel-http producer). No API, model, DSL, runtime or
other-crate changes. Security policy stays inside the component's SSRF seam.
ADR references: ADR-0071 (`allowedUriHosts` fence, unchanged), ADR-0081
(cleartext policy, unchanged), ADR-0032 (untrusted redirect input).

## Alternatives considered

- Reuse `validate_url_for_ssrf` for hops: functions differ (initial URL
  handles scheme + private-domain list; hop path resolves/pins addresses),
  and `validate_redirect_target_for_ssrf` takes plain flags. Extracting a
  shared predicate avoids semantic drift.
- Matching by resolved IP: rejected, blocklist entries are parsed-URL-host
  strings and must reject before DNS.
