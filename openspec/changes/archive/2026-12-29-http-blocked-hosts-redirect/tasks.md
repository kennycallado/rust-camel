# Tasks: http-blocked-hosts-redirect

## camel-http

### Task 1.1: Extract `host_is_blocked` and route the initial URL validator through it

**Files:**
- `crates/components/camel-http/src/ssrf.rs` (modified)

**Steps:**
1. Add `pub(crate) fn host_is_blocked(host: &str, blocked_hosts: &[String]) -> bool` to `ssrf.rs`: normalize `host` with `trim_end_matches('.').to_ascii_lowercase()`; return `true` if any `blocked` entry, normalized the same way, satisfies `norm_host == norm_blocked || norm_host.strip_suffix(norm_blocked.as_str()).is_some_and(|prefix| prefix.ends_with('.'))`. Empty `blocked_hosts` returns `false`.
2. Replace the inline matching block at `ssrf.rs:55-70` in `validate_url_for_ssrf` with a call to `host_is_blocked(host, &config.blocked_hosts)`; keep the error text `"Host '{}' is blocked"` with the original (unnormalized) `host`.
3. Ensure `host_is_blocked` is visible to the `tests` module (`use super::*` already covers it).

**Tests:** (executable spec — name, arrange, act, assert, command, expected)
- `host_is_blocked_semantics_table`: arrange `let blocked = ["blocked.local".to_string(), "10.0.0.5".to_string()]`; act on each candidate; assert `true` for `"blocked.local"`, `"blocked.local."`, `"BLOCKED.LOCAL"`, `"api.blocked.local"`, `"a.b.blocked.local."`, `"10.0.0.5"`, and `false` for `"evilblocked.local"`, `"blocked.local.evil"`, and for an empty slice with `"blocked.local"`. Command `cargo test -p camel-component-http --lib ssrf::tests::host_is_blocked_semantics_table`. Expected: red before Step 1 (helper does not exist), green after.
- `test_validate_url_initial_blocked_host_exact_error`: arrange `cfg = HttpEndpointConfig::from_uri("http://example.com")` with `cfg.blocked_hosts = vec!["blocked.local".to_string()]`; act `validate_url_for_ssrf("http://blocked.local/api", &cfg)`; assert `Err(CamelError::ProcessorError(m))` where `m == "Host 'blocked.local' is blocked"`. Command `cargo test -p camel-component-http --lib ssrf::tests::test_validate_url_initial_blocked_host_exact_error`. Expected: green after Step 2 (regression guard).
- Existing `test_validate_url_for_ssrf_blocks_and_allows_hosts` and `test_blocked_hosts_normalized_and_subdomain_aware` stay green. Command `cargo test -p camel-component-http --lib ssrf::tests::`.

**Acceptance:**
- `cargo test -p camel-component-http --lib ssrf::tests::` exits 0.
- `cargo fmt --check --all` exits 0 and `cargo clippy -p camel-component-http --all-targets -- -D warnings` exits 0.
- No behavior change to initial-URL errors or normalization.

- [x] 1.1

### Task 1.2: Add resolver spy + apply blocklist on every redirect hop before DNS

**Depends on:** Task 1.1 (calls the new `host_is_blocked`).

**Files:**
- `crates/components/camel-http/src/ssrf.rs` (modified)

**Steps:**
1. Add the `#[cfg(test)]` resolver spy seam to `ssrf.rs`:
   ```rust
   #[cfg(test)]
   tokio::task_local! {
       pub(crate) static RESOLVER_SPY: std::sync::Arc<ResolverSpy>;
   }
   #[cfg(test)]
   pub(crate) struct ResolverSpy {
       pub(crate) calls: std::sync::atomic::AtomicUsize,
       pub(crate) addrs: Vec<std::net::SocketAddr>,
   }
   ```
   In `resolve_and_validate_host`, keep the existing 5 s timeout wrapper and ALL existing post-lookup logic (empty-resolution check and the `allow_internal` / `is_ssrf_blocked_ip` filter). Restructure ONLY the lookup call so both branches produce the same type inside the timeout: an async block returning `std::io::Result<Vec<std::net::SocketAddr>>`. Under `#[cfg(test)]`, when `RESOLVER_SPY` is active for the current task (`RESOLVER_SPY.try_with(...)` succeeds), increment `spy.calls` (`Ordering::SeqCst`) and return `Ok(spy.addrs.clone())`; otherwise run `tokio::net::lookup_host((host, port)).await.map(|it| it.collect::<Vec<_>>())`. Keep the existing `.map_err` for the timeout and the DNS failure. When the spy is not set, production behavior is byte-identical. Spy addresses therefore run through the same empty-result and IP-validation checks as production.
2. In `send_with_ssrf_safe_redirects`, insert the blocklist check AFTER the `allowedUriHosts` fence block (currently `ssrf.rs:448-455`) and BEFORE the `validate_redirect_target_for_ssrf(...)` call (`ssrf.rs:458`):
   ```rust
   if let Some(host) = redirect_url.host_str()
       && host_is_blocked(host, &endpoint_config.blocked_hosts)
   {
       return Err(CamelError::ProcessorError(format!(
           "Host '{}' is blocked",
           host
       )));
   }
   ```
   The fence check stays first; fence admission never bypasses this check; no DNS runs before it.
3. Leave `follow_redirects` and `allow_internal` defaults untouched; do not edit `sse.rs`, `lib.rs`, or `crates/camel-api`.

**Tests:** (executable spec — name, arrange, act, assert, command, expected)

Shared fixture used by every redirect test in this task (all inside `mod tests`, reusing existing `spawn_302_responder` / `spawn_200_responder` + `responder_port`):
- `spawn_200_responder()` → `(hop_base, _hop_handle)`, `hop_port = responder_port(&hop_base)`.
- `spawn_302_responder(format!("{target_url}"))` → `(entry_base, _entry_handle)`, `entry_port = responder_port(&entry_base)`.
- `cache = PinnedClientCache::new(PINNED_CLIENT_TTL, PINNED_CLIENT_MAX_ENTRIES)`.
- `shared = build_client(&HttpConfig::default(), None).expect("client must build")`.
- `endpoint_config = HttpEndpointConfig::from_uri("<uri with options>").expect(...)`.
- Call: `send_with_ssrf_safe_redirects(&shared, &shared, &cache, &HttpConfig::default(), &endpoint_config, reqwest::Method::GET, &format!("http://127.0.0.1:{entry_port}/start"), vec![], None, 3, None)` (or the hostname entry variant noted below), wrapped in `RESOLVER_SPY.scope(spy.clone(), async { ... }).await`.
- Spy `addrs` use `127.0.0.1` plus the relevant responder port so loopback connections succeed on red.

Tests:
- `blocked_redirect_host_rejected_before_dns`: endpoint URI `http://127.0.0.1/?allowInternal=true&blockedHosts=blocked.local`; Location `http://blocked.local:{hop_port}/hop`; spy `addrs = vec![127.0.0.1:hop_port]`. Act via `entry` `http://127.0.0.1:{entry_port}/start` (IP-literal entry, no spy call). Assert `Err(CamelError::ProcessorError(m))` with `m == "Host 'blocked.local' is blocked"` and `spy.calls == 0`. Expected: red before Step 2 (spy resolves `blocked.local` → 200 OK), green after.
- `blocked_redirect_subdomain_rejected_before_dns`: same setup, Location `http://api.blocked.local:{hop_port}/hop`; assert `Err(CamelError::ProcessorError(m))` with `m == "Host 'api.blocked.local' is blocked"` and `spy.calls == 0`. Expected: red before Step 2, green after.
- `allowed_redirect_still_followed_with_blocklist`: endpoint URI `http://entry.example/?allowInternal=true&blockedHosts=127.0.0.1`; initial URL `http://entry.example:{entry_port}/start`; Location assigned by `spawn_302_responder` is `http://allowed.example:{hop_port}/hop`; spy `addrs = vec![127.0.0.1:hop_port]`. Arrange an explicitly pinned initial client with `build_client(&HttpConfig::default(), Some(("entry.example", &[127.0.0.1:entry_port])))` (the production DNS-pinning shape, no resolver call) and pass it as `initial_client`; assert `validate_url_for_ssrf("http://entry.example:{entry_port}/start", &endpoint_config).is_ok()` so the initial host is provably allowed (hostname not matched by `blockedHosts=127.0.0.1`). The hop hostname `allowed.example` is a distinct allowed host whose DNS answer `127.0.0.1` is on the blocklist — proving DNS answers are never matched. Assert `Ok(response)` with `response.status() == 200` and `spy.calls == 1` (the hop lookup only). Expected: green after Step 2.
- `fence_error_precedes_blocklist_for_dual_denied_host`: endpoint URI `http://127.0.0.1/?allowInternal=true&allowedUriHosts=localhost&blockedHosts=evil.example`; Location `http://x.evil.example:{hop_port}/hop`; spy `addrs = vec![127.0.0.1:hop_port]`. Assert `Err` whose `to_string()` contains `"allowedUriHosts"` and `spy.calls == 0`. Expected: green before and after Step 2 (existing fence precedence).
- `fence_admitted_blocked_host_rejected_before_dns`: endpoint URI `http://127.0.0.1/?allowInternal=true&allowedUriHosts=blocked.local&blockedHosts=blocked.local`; Location `http://blocked.local:{hop_port}/hop`; spy `addrs = vec![127.0.0.1:hop_port]`. Assert `Err(CamelError::ProcessorError(m))` with `m == "Host 'blocked.local' is blocked"` and `spy.calls == 0`. Expected: red before Step 2, green after.
- Command for all: `cargo test -p camel-component-http --lib ssrf::tests::`. Expected: after Step 2 all pass; no new test calls `tokio::net::lookup_host` because every redirect test scopes `RESOLVER_SPY`.

**Acceptance:**
- The five named tests above plus all existing `ssrf::tests` pass: `cargo test -p camel-component-http --lib ssrf::tests::` exits 0.
- `cargo fmt --check --all` exits 0 and `cargo clippy -p camel-component-http --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-no-raw-http-test-server` exits 0 (tests reuse `HttpTestServer` helpers).
- No `tokio::net::lookup_host` executed in any new test (spy-scoped). Full lane and workspace quality sweep are run at STAGE 4, not in this task.

- [x] 1.2

### Task 1.3: Update camel-http CONTEXT.md contract wording

**Files:**
- `crates/components/camel-http/CONTEXT.md` (modified)

**Steps:**
1. In the `### Outbound SSRF and TLS defaults` section (around line 35), amend the sentence that says "The Producer validates each outbound URL and redirect hop." to state that the configured `blockedHosts` deny list (`blocked_hosts`, including inherited defaults) applies to the initial URL and to every followed redirect hop (before DNS resolution); on redirect hops it is checked after the `allowedUriHosts` fence; it is independent of `allowInternal`/`allowCleartext`.
2. Change no other prose; do not touch other sections or files.

**Tests:** (documentation task — no Rust test; verification is the doc linter)
- `cargo xtask lint-context-citations` exits 0 and `cargo xtask lint-doc-links` exits 0.
- `rg -n "blockedHosts|blocked_hosts" crates/components/camel-http/CONTEXT.md` shows the amended sentence in the Outbound SSRF section.

**Acceptance:**
- `cargo xtask lint-context-citations` exits 0.
- `cargo xtask lint-doc-links` exits 0.
- The Outbound SSRF section names `blockedHosts`/`blocked_hosts` applying to the initial URL and to redirect hops before DNS (fence-before-blocklist stated for redirect hops only).

- [x] 1.3
