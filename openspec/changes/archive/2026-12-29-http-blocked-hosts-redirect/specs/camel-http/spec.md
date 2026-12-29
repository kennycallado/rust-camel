## ADDED Requirements

### Requirement: Blocked hosts apply to initial URL and every redirect hop before DNS

The camel-http producer SHALL reject a host that matches `blocked_hosts`
for the initial request URL and for every followed redirect hop. The
redirect-hop blocklist check SHALL run after the `allowedUriHosts` fence
check and before DNS resolution of the hop target. Fence admission SHALL
NOT override the blocklist; when a host is denied by both policies, the
fence error is preserved. Matching SHALL be against the parsed URL host
string, with host case normalized and a trailing root dot stripped; a
blocklist entry SHALL cover the exact host, its dot-separated subdomains,
and an exact IP-literal host entry, but not a non-subdomain suffix. Matching
SHALL never use DNS answers. The rejection SHALL be independent of
`allow_internal` and `allow_cleartext`, and SHALL leave the `followRedirects`
and `allow_internal` defaults unchanged.

#### Scenario: initial URL blocked host remains rejected

- **Given** an endpoint config with `blocked_hosts` containing `blocked.local`
- **When** `validate_url_for_ssrf` validates `http://blocked.local/api`
- **Then** validation fails with an error naming the blocked host

#### Scenario: redirect hop to a blocked host is rejected before DNS

- **Given** an endpoint with `followRedirects=true`, `allowInternal=true`,
  and `blocked_hosts` containing `blocked.local`
- **When** an allowed initial host answers 302 with `Location` targeting
  `http://blocked.local/`
- **Then** the producer rejects the hop with an error naming the blocked
  host and performs no DNS resolution of that host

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
