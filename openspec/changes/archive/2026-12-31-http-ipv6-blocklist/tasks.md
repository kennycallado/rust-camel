# Tasks: http-ipv6-blocklist

## camel-component-http

### Task 1.1: Match IPv6 literal blocked_hosts entries by parsed address

**Files:**
- `crates/components/camel-http/src/ssrf.rs` (modified)

**Steps:**
1. In `host_is_blocked(host, blocked_hosts)` (ssrf.rs, currently ~line 50), add helpers:
   - `normalize_host(s: &str) -> String`: `s.trim_end_matches('.').to_ascii_lowercase()` (the single normalization used by both matching rules).
   - `parse_ip_literal(s: &str) -> Option<std::net::IpAddr>`: given an already-normalized string, try `s.parse::<IpAddr>()`; otherwise, if `s` has both a leading `[` and trailing `]`, strip that one pair and try the inner string with `parse::<IpAddr>()`. Return `None` when neither parses. Brackets are stripped here only.
   - `canonical_ip(ip: IpAddr) -> IpAddr`: when `ip` is `V6(v6)` and `v6.to_ipv4_mapped()` is `Some(v4)`, return `IpAddr::V4(v4)`; otherwise return `ip`.
2. Change matching to OR two rules per blocked entry:
   - Compute `norm_host = normalize_host(host)` once; per entry compute `norm_blocked = normalize_host(entry)`.
   - Parsed-IP rule: if `parse_ip_literal(&norm_host)` and `parse_ip_literal(&norm_blocked)` are both `Some`, return true when `canonical_ip(a) == canonical_ip(b)`. This consumes the normalized strings, so a trailing root dot on an IPv6 literal entry still reaches parsed equality.
   - Existing DNS rule unchanged on those same normalized strings: match when `norm_host == norm_blocked` or `norm_host.strip_suffix(norm_blocked.as_str()).is_some_and(|p| p.ends_with('.'))`. Do NOT strip brackets for this rule.
3. Keep `host_is_blocked` signature `pub(crate) fn host_is_blocked(host: &str, blocked_hosts: &[String]) -> bool`; no caller changes in `validate_url_for_ssrf` or `send_with_ssrf_safe_redirects`.
4. Update the doc comment above `host_is_blocked` to state: IP literals compare by parsed address (bracketed/bare IPv6 and IPv4-mapped normalize equal); DNS names keep case-insensitive, trailing-root-dot, exact + dot-separated-subdomain matching; brackets are not stripped for DNS matching.
5. Run `cargo fmt --check --all` and `cargo clippy -p camel-component-http --all-targets -- -D warnings` on the worktree.

**Tests:** (red first, deterministic, no network/DNS; run with `CARGO_TARGET_DIR=/home/shared/tmp/http-ipv6-blocklist/target TMPDIR=/home/shared/tmp cargo test -p camel-component-http --lib`)
- `host_is_blocked_semantics_table` (existing, keep green): unchanged rows must still pass — `blocked.local`, `blocked.local.`, `BLOCKED.LOCAL`, `api.blocked.local`, `a.b.blocked.local.`, `10.0.0.5` match against `["blocked.local", "10.0.0.5"]`; `evilblocked.local`, `blocked.local.evil` do not; empty list allows.
- `host_is_blocked_ipv6_semantics_table` (new in `mod tests`):
  - blocked `["[::1]"]` matches `"[::1]"`, `"::1"`, `"[0:0:0:0:0:0:0:1]"`.
  - blocked `["::1"]` matches `"[::1]"` and `"::1"`.
  - blocked `["[::1]."]` matches `"[::1]"` and `"::1"` (trailing root dot stripped before IP parse).
  - Note the pre-fix baseline: the old matcher already lowercases and strips trailing root dots, so `[::1]` vs `["[::1]"]`, `[::1]` vs `["[::1]."]`, and `[2001:DB8::1]` vs `["[2001:db8::1]"]` already pass; the new parsed-IP rows that fail pre-fix are the bare-entry/bare-host rows, expanded IPv6 spelling, mapped forms, and the `127.0.0.1` cross-form.
  - blocked `["[2001:db8::1]"]` matches `"[2001:DB8::1]"` and `"[2001:0DB8:0000:0000:0000:0000:0000:0001]"`.
  - blocked `["[::ffff:127.0.0.1]"]` and blocked `["::ffff:127.0.0.1"]` each match `"[::ffff:127.0.0.1]"`, `"::ffff:127.0.0.1"`, `"[::ffff:7f00:1]"`, `"127.0.0.1"`; neither matches `"[::2]"` or `"[2001:db8::1]"`.
  - blocked `["blocked.local"]` does NOT match `"[blocked.local]"`.
  - blocked `["0.5"]` matches `"10.0.0.5"`; blocked `["10.0.0.5"]` matches `"api.10.0.0.5"`.
  - Red/green split: before the fix the rows where the normalized host string exactly matches or suffix-matches a normalized entry pass (canonical/case/trailing-dot bracketed rows, preserved DNS/suffix rows, `[blocked.local]` non-match); the bare-entry/expanded/mapped/`127.0.0.1` cross-form rows fail, so this test is red pre-fix.
- `initial_url_blocked_ipv6_literal_rejected_bracket_and_bare_entries` (new):
  - setup: for each entry in `["[::1]", "::1"]`, build `HttpEndpointConfig::from_uri("http://example.com/?allowInternal=true")` and set `cfg.blocked_hosts = vec![entry.to_string()]`.
  - action: `super::validate_url_for_ssrf("http://[::1]:8080/api", &cfg)`.
  - assert: `Err(CamelError::ProcessorError(m))` with `m == "Host '[::1]' is blocked"` for both runs. The `[::1]` entry row already passes pre-fix (parser emits `[::1]`); the bare `::1` entry row is the red case.
- `initial_url_blocked_ipv4_mapped_ipv6_rejected_both_entry_forms` (new):
  - setup: for each entry in `["[::ffff:127.0.0.1]", "::ffff:127.0.0.1"]`, set `cfg.blocked_hosts = vec![entry.to_string()]`, `allow_internal = true`.
  - action: `super::validate_url_for_ssrf("http://[::ffff:127.0.0.1]:8080/api", &cfg)`.
  - assert: `Err(CamelError::ProcessorError(m))` with `m == "Host '[::ffff:7f00:1]' is blocked"` for both runs (exact error proves the blocklist fired, not the private-IP check).
- `initial_url_allowed_ipv6_literal_not_blocked` (new):
  - setup: cfg from `HttpEndpointConfig::from_uri("http://example.com/?allowInternal=true&allowCleartext=true")`, `blocked_hosts = vec!["[::1]".to_string()]`.
  - action: `super::validate_url_for_ssrf("http://[2001:db8::1]/api", &cfg)`.
  - assert: `is_ok()`.
- `blocked_redirect_ipv6_literal_rejected_before_dns` (new, uses existing `RedirectHarness`):
  - setup: for each entry in `["[::1]", "::1"]`, `let mut harness = RedirectHarness::new("http://127.0.0.1/?allowInternal=true&followRedirects=true", |hop_port| format!("http://[::1]:{hop_port}/hop")).await; harness.endpoint_config.blocked_hosts = vec![entry.to_string()];`
  - action: send from `format!("http://127.0.0.1:{}/start", harness.entry_port)` with `harness.shared`.
  - assert: `Err(CamelError::ProcessorError(m))` with `m == "Host '[::1]' is blocked"` and `harness.resolver_calls() == 0`.
  - Red: the exact-error assertion is the deterministic gate. The `[::1]` entry row already passes pre-fix; the bare `::1` entry row is red. On that row the hop passes the blocklist, literal target validation admits it under `allowInternal=true`, and the hop request targets `[::1]` whose responder is bound only on IPv4 `127.0.0.1` — so pre-fix `send` returns either a transport `Err` with a different message or `Ok`; neither equals `Host '[::1]' is blocked`, so the assertion fails without asserting the transport outcome.
- `blocked_redirect_ipv4_mapped_ipv6_literal_rejected_before_dns` (new):
  - Rationale: the mapped entry also matches the `127.0.0.1` initial host under the new parsed-IP rule, so the initial host must be a name the blocklist admits (the pinned-hostname pattern from `allowed_redirect_still_followed_with_blocklist`, ssrf.rs ~1430–1447).
  - setup: for each entry in `["[::ffff:127.0.0.1]", "::ffff:127.0.0.1"]`, `let mut harness = RedirectHarness::new("http://entry.example/?allowInternal=true&followRedirects=true", |hop_port| format!("http://[::ffff:127.0.0.1]:{hop_port}/hop")).await; harness.endpoint_config.blocked_hosts = vec![entry.to_string()];` then build a pinned initial client for `("entry.example", &[loopback_addr(harness.entry_port)])`.
  - action: assert `validate_url_for_ssrf(&format!("http://entry.example:{}/start", harness.entry_port), &harness.endpoint_config).is_ok()` (initial host admitted), then send from `format!("http://entry.example:{}/start", harness.entry_port)` with that pinned initial client via `harness.send(&initial_client, ...)`.
  - assert: `Err(CamelError::ProcessorError(m))` with `m == "Host '[::ffff:7f00:1]' is blocked"` and `harness.resolver_calls() == 0`.
  - Red: same deterministic gate as above — the pre-fix error is a transport error or `Ok`, never the exact blocklist error.
- Red/green split: the named regression tests that MUST fail before the fix are `host_is_blocked_ipv6_semantics_table` (its bare-entry/expanded/mapped/cross-form rows fail; its same-form/case/dot/DNS/suffix/`[blocked.local]` rows pass), `initial_url_blocked_ipv6_literal_rejected_bracket_and_bare_entries`, `initial_url_blocked_ipv4_mapped_ipv6_rejected_both_entry_forms`, `blocked_redirect_ipv6_literal_rejected_before_dns`, and `blocked_redirect_ipv4_mapped_ipv6_literal_rejected_before_dns`. Controls that MUST pass in both red and green runs: `host_is_blocked_semantics_table`, all existing redirect/fence tests, and `initial_url_allowed_ipv6_literal_not_blocked`.

**Acceptance:**
- The five named regression tests fail on the pre-fix matcher and pass after the fix (red/green evidence captured); the green controls listed above pass in both runs.
- `cargo test -p camel-component-http` (all targets) exits 0, including pre-existing redirect/fence tests.
- `cargo clippy -p camel-component-http --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `openspec validate http-ipv6-blocklist --type change --strict` exits 0.

- [x] 1.1

### Task 1.2: Document IPv6 literal matching in CONTEXT and README

**Files:**
- `crates/components/camel-http/CONTEXT.md` (modified)
- `crates/components/camel-http/README.md` (modified)

**Steps:**
1. In `CONTEXT.md`, under "Outbound SSRF and TLS defaults", in the paragraph describing `blockedHosts`, add one sentence: "Blocklist matching compares IP literals by parsed address, so bracketed `[::1]` and bare `::1` entries, expanded or mixed-case IPv6 spellings, and IPv4-mapped forms compare equal; DNS names keep case-insensitive, trailing-dot-stripped exact/subdomain matching."
2. In `README.md`, extend the `blockedHosts` option row (currently line 59) to mention that IPv6 literal entries match by parsed address in bracketed or bare form.
3. Do not alter unrelated CONTEXT/README content.

**Tests:** (documentation only; verify grep)
- `grep -n "parsed address" crates/components/camel-http/CONTEXT.md` finds the new sentence.
- `grep -n "blockedHosts" crates/components/camel-http/README.md` row mentions bracketed/bare IPv6 matching.

**Acceptance:**
- Both files contain the wording; `cargo fmt --check --all` still exits 0 (no Rust touched).

- [x] 1.2
