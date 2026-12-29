# Proposal: http-blocked-hosts-redirect

## Why

The camel-http producer enforces the operator's `blocked_hosts` deny list
only in the initial-URL validator (`validate_url_for_ssrf`). A redirect hop
is checked by the `allowedUriHosts` fence and the IP/cleartext policy, but
never by `blocked_hosts`. A permitted initial host that answers `302` can
therefore redirect the producer to a blocked host or blocked subdomain and
bypass the deny list (GitHub AI Scan alert #6, CWE-918, bd rc-h2sfl).
`followRedirects` defaults to `false` and `allow_internal` defaults to
`false`; the defect is reachable with opt-in redirects plus a blocklist on a
public host.

## What Changes

- Extract the blocklist matching logic from `validate_url_for_ssrf` into
  `host_is_blocked(host, &blocked_hosts)`, preserving current semantics
  (parsed URL host string, case-insensitive, trailing root dot normalized,
  entry matches exact host, exact IP-literal host, and all subdomains; no
  non-subdomain suffix match; never matched against DNS answers).
- Call `host_is_blocked` for the initial URL and for every followed redirect
  hop **before** DNS resolution, after the `allowedUriHosts` fence check so
  the fence diagnostic is preserved and fence admission never overrides the
  blocklist.
- Add deterministic tests for blocked redirect host, blocked redirect
  subdomain, still-allowed redirect, and the existing initial-URL rejection.
- Add a minimal delta requirement to the `camel-http` spec stating that
  `blocked_hosts` applies to redirect hops before DNS.
- Minimal `crates/components/camel-http/CONTEXT.md` wording update if
  required.

Explicitly excluded: changing the `followRedirects` or `allow_internal`
defaults; changing the MCP adapter's hand-written SSRF copy (rc-yoawh);
touching `camel-api`; any other crate or spec.

## Acceptance criteria

- A permitted initial host that 302-redirects to a `blocked_hosts` host is
  rejected with an error naming the blocked host when the hop passes the
  `allowedUriHosts` fence or no fence is configured (a hop denied by both
  keeps the fence error).
- A permitted initial host that 302-redirects to a subdomain of a
  `blocked_hosts` entry is rejected.
- A redirect to an allowed host still follows normally.
- The initial-URL blocked-host rejection is unchanged.
- All existing `camel-component-http` tests stay green.
- Quality gates and `scripts/gates-local.sh` exit 0.

## Risk budget

Small, localized change in `crates/components/camel-http/src/ssrf.rs`
plus tests and one delta spec. The matching semantics must not drift: the
same helper serves the initial URL and every hop. No public API change.
