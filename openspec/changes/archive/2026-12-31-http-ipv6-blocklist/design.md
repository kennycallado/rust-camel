# Design: http-ipv6-blocklist

## Approach

### Probe facts (main `a3767a0af`, run in the worktree before any fix)

A temporary `#[test]` probe called `Url::parse` and `host_is_blocked` directly:

| Input URL | `Url::host_str()` | `Url::host()` |
| --- | --- | --- |
| `http://127.0.0.1:8080/` | `127.0.0.1` | `Ipv4(127.0.0.1)` |
| `http://[::1]:8080/` | `[::1]` | `Ipv6(::1)` |
| `http://[0:0:0:0:0:0:0:1]:8080/` | `[::1]` | `Ipv6(::1)` |
| `http://[::ffff:127.0.0.1]:8080/` | `[::ffff:7f00:1]` | `Ipv6(::ffff:127.0.0.1)` |
| `http://[2001:DB8::1]:8080/` | `[2001:db8::1]` | `Ipv6(2001:db8::1)` |
| `http://[fe80::1%25eth0]:8080/` | parse error `InvalidIpv6Address` | — |

A `Url::join` redirect to `http://[::2]/b` likewise yields
`host_str() = "[::2]"`.

Current `host_is_blocked("[::1]", ["::1"])` is **false** (string compare
`"[::1]" == "::1"` fails, and the subdomain suffix check does not fire).
`host_is_blocked("[::ffff:7f00:1]", ["::ffff:127.0.0.1"])` is **false** as
well because the parser canonicalizes the URL host to `[::ffff:7f00:1]`
while the entry keeps its input spelling. Only an entry already spelled
exactly as the parser's bracketed canonical text matches. Both callers pass
`host_str()`: `validate_url_for_ssrf` (`ssrf.rs`) and the redirect-hop check
in `send_with_ssrf_safe_redirects`.

### Canonical matching rule

`host_is_blocked(host, blocked_hosts)` stays `pub(crate)` with the same
signature and remains the single matcher for both call sites.

1. Normalize a host string for DNS matching: trim a trailing root dot and
   `to_ascii_lowercase`. Do **not** strip brackets for DNS matching.
2. Parse an IP literal from the raw normalized string only when it either
   parses directly or parses after removing one surrounding pair of `[` `]`
   (both ends present). `[blocked.local]` is not an IP literal and does not
   match `blocked.local`.
3. If **both** host and entry parse as IP literals, compare the parsed
   addresses after canonicalizing IPv4-mapped IPv6 to IPv4 via
   `Ipv6Addr::to_ipv4_mapped()` (`::ffff:127.0.0.1` / `::ffff:7f00:1` /
   `127.0.0.1` all compare equal; `::1` and every expanded/mixed-case spelling
   compare equal).
4. Independently, keep the existing DNS string rule exactly: exact match, or
   host ends with `.<entry>` (subdomain coverage), on the raw case-normalized,
   trailing-dot-stripped strings. This preserves every existing deny,
   including suffix denies where the entry looks IP-like (`blockedHosts=0.5`
   still blocks `10.0.0.5`, `10.0.0.5` still covers `api.10.0.0.5`), while
   brackets are not stripped here so `[blocked.local]` does not match
   `blocked.local`.

Zone identifiers (`%eth0`) are out of scope: the `url` crate rejects them at
parse time, so they never reach either caller, and `Ipv6Addr::from_str` also
rejects `%`.

### Callers

No caller signature change. Both `validate_url_for_ssrf` and
`send_with_ssrf_safe_redirects` keep passing `host_str()`; bracket stripping
and address comparison happen inside `host_is_blocked`. Error messages keep
`Host '{}' is blocked` with the parser-produced host text. Ordering (fence
before blocklist, blocklist before DNS) is untouched.

### Tests (red first, deterministic, no network/DNS)

Extend `ssrf` unit tests and the existing `RedirectHarness` (resolver spy):

- `host_is_blocked_semantics_table` kept unchanged as a green control. A
  separate `host_is_blocked_ipv6_semantics_table` covers bracketed/bare
  entries vs bracketed/bare hosts, expanded and mixed-case IPv6 spellings,
  trailing-dot IPv6 entries, IPv4-mapped forms, non-matching IPv6 literals,
  `[blocked.local]` not matching `blocked.local`, and preservation of
  existing suffix denies (`blockedHosts=0.5` blocks `10.0.0.5`; `10.0.0.5`
  covers `api.10.0.0.5`).
- Initial URL: `http://[::1]:port/...` rejected with `blocked_hosts`
  containing `[::1]` and separately `::1`; `http://[::ffff:127.0.0.1]:port/...`
  rejected with bracketed and bare mapped entries (`[::ffff:127.0.0.1]`,
  `::ffff:127.0.0.1`). Assert the exact blocklist error
  `ProcessorError("Host '<parser host>' is blocked")` (`Host '[::1]' is blocked`
  / `Host '[::ffff:7f00:1]' is blocked`) so the separate private-IP rejection
  cannot satisfy the assertion.
- Redirect hop: endpoint config `allowInternal=true` and `followRedirects=true`;
  hop targeting `http://[::1]:port/hop` rejected with exact
  `ProcessorError("Host '[::1]' is blocked")` and resolver-spy calls 0, for
  both `[::1]` and `::1` entries; mapped hop `http://[::ffff:127.0.0.1]:port/hop`
  rejected the same way for bracketed and bare mapped entries (error text
  carries the parser canonical host `[::ffff:7f00:1]`). The exact-error
  assertion is required because literal hops skip DNS even without the fix.
- Allowed IPv6 literal positive control: blocklist holds another IPv6 entry;
  `validate_url_for_ssrf` accepts `http://[2001:db8::1]/` (full SSRF/cleartext
  path is separate; assert the blocklist does not reject).
  For a hop positive control, use the existing harness pattern only if a
  local IPv6 listener is not needed — an allowed IPv6 literal hop would need
  binding `[::1]`; instead assert the initial-URL validator accepts the
  allowed literal with `allow_cleartext=true` and that the blocklist helper
  returns false, leaving the hop-harness positive control on the existing
  allowed-host test.

### Docs / spec

- `crates/components/camel-http/CONTEXT.md`: one sentence in the Outbound
  SSRF paragraph: IPv6 literal entries match by parsed address so bracketed
  and bare forms (and IPv4-mapped) compare equal.
- `crates/components/camel-http/README.md`: `blockedHosts` row mentions
  bracketed/bare IPv6 literal entries.
- Delta spec `camel-http`: MODIFIED blocked-hosts requirement with IPv6
  literal scenarios.

## Affected crates

- `camel-component-http`: `src/ssrf.rs` matcher + tests, `CONTEXT.md`,
  `README.md`.

## Architecture boundaries

Components layer only (outbound producer adapter). No Runtime, DSL, Services,
Languages, or Functions surface changes. ADR-0032 (exchange data trust), ADR-0071
(`allowedUriHosts` fence, ADR-0066 metrics) keep their boundaries; no new ADR is
needed. No config option is added.

## Alternatives considered

- Branch on `Url::host()` in callers and pass an enum: more invasive and
  duplicates the string matcher; the helper also has direct unit tests that
  pass string hosts. Rejected.
- Strip brackets only and compare IPv6 text: does not handle parser
  canonicalization (expanded/mixed-case input, IPv4-mapped spelling).
  Parsed-address comparison is exact.
- Compare IPv6 only (no IPv4-mapped canonicalization): blocking `127.0.0.1`
  would still not block `[::ffff:127.0.0.1]`; canonicalization matches the
  SSRF policy in `camel-api`. Chosen.
