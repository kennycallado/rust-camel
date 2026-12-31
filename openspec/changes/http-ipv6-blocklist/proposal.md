# Proposal: http-ipv6-blocklist

## Why

`blocked_hosts` is a security deny list applied to the initial outbound URL
and to every followed redirect hop (rc-h2sfl). Today only a blocklist entry
spelled exactly like the parser's canonical bracketed host matches: `Url::host_str()`
renders IPv6 hosts in bracketed form (`[::1]`), while `host_is_blocked`
compares the raw host string against the operator's entry. A bare `::1` entry
never matches any IPv6 URL, and a bracketed `[::1]` entry matches only URLs
whose parser canonical output is exactly `[::1]` (even though `[0:0:0:0:0:0:0:1]`
canonicalizes to `[::1]`, IPv4-mapped `[::ffff:127.0.0.1]` canonicalizes to
`[::ffff:7f00:1]` and does not match its bracketed input spelling). Operators
cannot reliably block an IPv6 literal, and the callers expose the same gap on
the initial URL and every redirect hop.

Source: bd `rc-s9ihn` (holistic-review follow-up from `rc-h2sfl`).

## What Changes

- `host_is_blocked` normalizes brackets and compares IP literals, when both
  host and entry parse as IP addresses, by parsed address equality
  (IPv4-mapped IPv6 canonicalized to IPv4). Bracketed and bare IPv6 entries
  both work, independent of the spelling used in the URL.
- Existing DNS-name matching semantics (exact, case-insensitive, trailing root
  dot, subdomain coverage, non-subdomain suffix rejection) stay unchanged.
- Both call sites (initial URL validator and redirect-hop check) use the same
  helper and therefore gain the fix without a new code path.
- Tests: initial-URL and redirect-hop blocklist tests for bracketed, bare,
  and IPv4-mapped IPv6 entries; an allowed-IPv6 control; existing DNS helper
  table kept green and extended.
- Spec delta for the `camel-http` blocked-hosts requirement; minimal
  `CONTEXT.md`/`README.md` wording update.

Explicitly excluded: new configuration options, DNS/SSRF policy changes
(`is_ssrf_blocked_ip`, `allow_internal`, `allow_cleartext`), `allowedUriHosts`
fence semantics, IPv6 zone identifiers (the `url` crate rejects them at parse
time), and any crate outside `camel-component-http`.

## Acceptance criteria

- `http://[::1]:port/...` is rejected when `blocked_hosts` contains `[::1]`
  or `::1`; `[::ffff:127.0.0.1]` likewise for bracketed/bare mapped entries.
- A redirect hop to a blocked IPv6 literal is rejected before any DNS
  resolution, with the same `Host '<host>' is blocked` error.
- An IPv6 literal not in `blocked_hosts` is still accepted by the blocklist
  check.
- All existing DNS exact/subdomain/trailing-dot/case tests remain green.
- `openspec validate http-ipv6-blocklist --type change --strict` passes and
  the camel-http quality gates pass.

## Risk budget

Low. The change is confined to one crate and one matching helper plus tests
and docs. Acceptable risk: a DNS name that happens to parse as an IP literal
is treated by parsed address, which is the intended rule. Out of bounds:
loosening any existing blocklist match, changing redirect/fence ordering, or
touching other crates.
