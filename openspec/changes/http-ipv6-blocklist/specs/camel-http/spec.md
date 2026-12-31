## MODIFIED Requirements

### Requirement: Blocked hosts apply to initial URL and every redirect hop before DNS

The camel-http producer SHALL reject a host that matches `blocked_hosts`
for the initial request URL and for every followed redirect hop. The
redirect-hop blocklist check SHALL run after the `allowedUriHosts` fence
check and before DNS resolution of the hop target. Fence admission SHALL
NOT override the blocklist; when a host is denied by both policies, the
fence error is preserved. Matching SHALL normalize host case and strip a
trailing root dot. A host or blocklist entry SHALL be treated as an IP
literal only when it parses as an IP address directly or after stripping
one surrounding pair of IPv6 literal brackets. When both the host and a
blocklist entry parse as IP literals, they SHALL match by parsed address
equality with IPv4-mapped IPv6 canonicalized to IPv4, so bracketed and bare
IPv6 entries, expanded or mixed-case IPv6 spellings, and IPv4-mapped forms
compare equal. Independently, the DNS string rule SHALL remain: a blocklist
entry SHALL cover the exact normalized host and its dot-separated
subdomains, but not a non-subdomain suffix; brackets SHALL NOT be stripped
for this rule, so `[blocked.local]` does not match `blocked.local`, and
existing suffix denies (for example entry `0.5` matching `10.0.0.5`) are
preserved. Matching SHALL never use DNS answers. IPv6 zone identifiers are
rejected by URL parsing and are out of scope. The rejection SHALL be
independent of `allow_internal` and `allow_cleartext`, and SHALL leave the
`followRedirects` and `allow_internal` defaults unchanged.

#### Scenario: initial URL blocked host remains rejected

- **Given** an endpoint config with `blocked_hosts` containing `blocked.local`
- **When** `validate_url_for_ssrf` validates `http://blocked.local/api`
- **Then** validation fails with an error naming the blocked host

#### Scenario: initial URL blocked IPv6 literal matches bracketed and bare entries

- **Given** endpoint configs with `blocked_hosts` containing `[::1]` and,
  separately, `::1`
- **When** `validate_url_for_ssrf` validates `http://[::1]:8080/api`
- **Then** both configs reject the URL with an error naming the blocked host

#### Scenario: initial URL blocked IPv4-mapped IPv6 literal matches both entry forms

- **Given** endpoint configs with `blocked_hosts` containing
  `[::ffff:127.0.0.1]` and, separately, `::ffff:127.0.0.1`
- **When** `validate_url_for_ssrf` validates `http://[::ffff:127.0.0.1]:8080/api`
- **Then** both configs reject the URL with an error naming the blocked host

#### Scenario: allowed IPv6 literal is not blocked by another IPv6 entry

- **Given** an endpoint config with `blocked_hosts` containing `[::1]`
- **When** `validate_url_for_ssrf` validates `http://[2001:db8::1]/api`
  with `allow_internal=true` and `allow_cleartext=true`
- **Then** validation does not reject the URL as a blocked host

#### Scenario: redirect hop to a blocked host is rejected before DNS

- **Given** an endpoint with `followRedirects=true`, `allowInternal=true`,
  and `blocked_hosts` containing `blocked.local`
- **When** an allowed initial host answers 302 with `Location` targeting
  `http://blocked.local/`
- **Then** the producer rejects the hop with an error naming the blocked
  host and performs no DNS resolution of that host

#### Scenario: redirect hop to a blocked IPv6 literal is rejected before DNS

- **Given** an endpoint with `followRedirects=true`, `allowInternal=true`,
  and `blocked_hosts` containing `[::1]` (and separately `::1`)
- **When** an allowed initial host answers 302 with `Location` targeting
  `http://[::1]/`
- **Then** the producer rejects the hop with the blocked-host error naming
  the host and performs no DNS resolution

#### Scenario: redirect hop to a blocked IPv4-mapped IPv6 literal is rejected before DNS

- **Given** an endpoint with `followRedirects=true`, `allowInternal=true`,
  and `blocked_hosts` containing `[::ffff:127.0.0.1]` (and separately
  `::ffff:127.0.0.1`)
- **When** an allowed initial host answers 302 with `Location` targeting
  `http://[::ffff:127.0.0.1]/`
- **Then** the producer rejects the hop with the blocked-host error and
  performs no DNS resolution

#### Scenario: bracketed DNS text does not match and existing suffix denies are preserved

- **Given** `blocked_hosts` containing `0.5`, `10.0.0.5`, and `blocked.local`
- **When** matching `10.0.0.5` against `0.5`, `api.10.0.0.5` against
  `10.0.0.5`, and `[blocked.local]` against `blocked.local`
- **Then** `0.5` still matches `10.0.0.5`, `10.0.0.5` still matches
  `api.10.0.0.5`, and `[blocked.local]` does not match `blocked.local`

#### Scenario: redirect hop to a blocked subdomain is rejected

- **Given** the same config with `blocked_hosts` containing `blocked.local`
- **When** the redirect targets `http://api.blocked.local/`
- **Then** the hop is rejected with the blocked-host error before DNS

#### Scenario: fence admission never overrides the blocklist

- **Given** an endpoint whose `allowedUriHosts` fence admits `blocked.local`
  and whose `blocked_hosts` contains `blocked.local`
- **When** a redirect hop targets `http://blocked.local/`
- **Then** the hop is rejected with the blocked-host error

#### Scenario: fence error precedes blocklist for a dual-denied host

- **Given** an endpoint whose `allowedUriHosts` fence excludes `x.evil.example`
  and whose `blocked_hosts` contains `evil.example`
- **When** a redirect hop targets `http://x.evil.example/`
- **Then** the hop is rejected with the `allowedUriHosts` fence error

#### Scenario: redirect hop to an allowed host still follows

- **Given** an endpoint with `followRedirects=true`, `allowInternal=true`,
  and `blocked_hosts` containing an unrelated host
- **When** the allowed initial host 302-redirects to another allowed host
- **Then** the hop is followed and the final response is returned

#### Scenario: blocklist matching normalizes case, trailing dot, subdomains, and IP literals

- **Given** `blocked_hosts` containing `blocked.local` and `10.0.0.5`
- **When** matching `blocked.local`, `blocked.local.`, `BLOCKED.LOCAL`,
  `api.blocked.local`, `a.b.blocked.local.`, and `10.0.0.5`
- **Then** all match; `evilblocked.local` does not match

#### Scenario: blocklist matching normalizes IPv6 literal spellings

- **Given** `blocked_hosts` containing `[::1]` and `[::ffff:127.0.0.1]`
- **When** matching `[::1]`, `::1`, `[0:0:0:0:0:0:0:1]`,
  `[::ffff:127.0.0.1]`, `::ffff:127.0.0.1`, `[::ffff:7f00:1]`, and
  `127.0.0.1`
- **Then** all match; `[::2]` and `[2001:db8::1]` do not match
