//! SSRF (Server-Side Request Forgery) protection functions.
//!
//! Validates URLs, resolves hostnames, and enforces DNS pinning to prevent
//! attackers from using the HTTP producer to reach internal/private networks.

use std::net::IpAddr;
use std::time::Duration;

use camel_api::is_ssrf_blocked_ip;
use camel_component_api::CamelError;

use crate::config::HttpConfig;
use crate::{HttpEndpointConfig, build_client, redact_url_for_diagnostics, uri_host_allowed};

#[cfg(test)]
tokio::task_local! {
    pub(crate) static RESOLVER_SPY: std::sync::Arc<ResolverSpy>;
}

#[cfg(test)]
pub(crate) struct ResolverSpy {
    pub(crate) calls: std::sync::atomic::AtomicUsize,
    pub(crate) addrs: Vec<std::net::SocketAddr>,
}

/// Whether a header carries credentials that must not be replayed to a
/// cross-origin redirect target (F2-5). Header names are case-insensitive
/// per RFC 9110; `HeaderName` comparison is already normalized, so match on
/// the lowercase string form.
fn is_sensitive_redirect_header(name: &reqwest::header::HeaderName, is_downgrade: bool) -> bool {
    let n = name.as_str();
    n == "authorization"
        || n == "cookie"
        || n == "x-api-key"
        || n == "x-apikey"
        || n == "x-auth-token"
        || n == "api-key"
        || n == "apikey"
        // Proxy credentials are additionally stripped on https→http downgrade
        // (same-origin proxy creds must never ride a cleartext hop).
        || (is_downgrade && n == "proxy-authorization")
}

/// Normalize a host string for blocklist matching: strip a trailing root dot
/// and lowercase ASCII.
fn normalize_host(s: &str) -> String {
    s.trim_end_matches('.').to_ascii_lowercase()
}

/// Parse an already-normalized host string as an IP literal. Accepts a bare
/// IP address or one surrounding pair of IPv6 literal brackets; brackets are
/// stripped here only and never for DNS matching.
fn parse_ip_literal(s: &str) -> Option<IpAddr> {
    if let Ok(ip) = s.parse::<IpAddr>() {
        return Some(ip);
    }
    let inner = s.strip_prefix('[')?.strip_suffix(']')?;
    inner.parse::<IpAddr>().ok()
}

/// Whether `host` matches any entry in `blocked_hosts`.
///
/// IP literals compare by parsed address equality (with IPv4-mapped IPv6
/// canonicalized to IPv4), so bracketed and bare IPv6 entries, expanded or
/// mixed-case spellings, and IPv4-mapped forms all normalize equal. DNS names
/// keep case-insensitive, trailing-root-dot, exact + dot-separated-subdomain
/// matching (`host.` == `host`); brackets are not stripped for DNS matching,
/// so `[blocked.local]` does not match `blocked.local`. A blocklist entry
/// covers its dot-separated subdomains: blocking `internal.example` must
/// also block `api.internal.example` — operators read a blocklist entry as
/// "this host and everything under it".
pub(crate) fn host_is_blocked(host: &str, blocked_hosts: &[String]) -> bool {
    let norm_host = normalize_host(host);
    let host_ip = parse_ip_literal(&norm_host).map(|ip| ip.to_canonical());
    blocked_hosts.iter().any(|blocked| {
        let norm_blocked = normalize_host(blocked);
        let parsed_ips_match = host_ip.is_some_and(|host_ip| {
            parse_ip_literal(&norm_blocked).map(|ip| ip.to_canonical()) == Some(host_ip)
        });
        parsed_ips_match
            || norm_host == norm_blocked
            || norm_host
                .strip_suffix(norm_blocked.as_str())
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

pub(crate) fn validate_url_for_ssrf(
    url: &str,
    config: &HttpEndpointConfig,
) -> Result<(), CamelError> {
    let parsed = url::Url::parse(url)
        .map_err(|e| CamelError::ProcessorError(format!("Invalid URL: {}", e)))?;

    // Reject non-http(s) schemes under both policies
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(CamelError::ProcessorError(format!(
                "Scheme '{}' is not allowed (only http and https)",
                other
            )));
        }
    }

    // Check blocked hosts (audit 2026-08-31, F2-2).
    if let Some(host) = parsed.host_str()
        && self::host_is_blocked(host, &config.blocked_hosts)
    {
        return Err(CamelError::ProcessorError(format!(
            "Host '{}' is blocked",
            host
        )));
    }

    // Check IP literals
    if let Some(host) = parsed.host() {
        match host {
            url::Host::Ipv4(ip) => {
                let ip_addr = std::net::IpAddr::V4(ip);
                let is_blocked = is_ssrf_blocked_ip(&ip_addr);
                if !config.allow_internal && is_blocked {
                    return Err(CamelError::ProcessorError(format!(
                        "Private IP '{}' not allowed (set allow_internal=true to override)",
                        ip
                    )));
                }
                // ADR-0081: cleartext http:// to a public target requires
                // per-endpoint consent — independent of allow_internal.
                if !is_blocked && parsed.scheme() == "http" && !config.allow_cleartext {
                    return Err(CamelError::ProcessorError(format!(
                        "Public IP '{}' not allowed over cleartext HTTP (set allowCleartext=true or use HTTPS)",
                        ip
                    )));
                }
            }
            url::Host::Ipv6(ip) => {
                let ip_addr = std::net::IpAddr::V6(ip);
                let is_blocked = is_ssrf_blocked_ip(&ip_addr);
                if !config.allow_internal && is_blocked {
                    return Err(CamelError::ProcessorError(format!(
                        "Blocked IP '{}' not allowed",
                        ip
                    )));
                }
                // ADR-0081: same public-cleartext consent rule for IPv6.
                if !is_blocked && parsed.scheme() == "http" && !config.allow_cleartext {
                    return Err(CamelError::ProcessorError(format!(
                        "Public IP '{}' not allowed over cleartext HTTP (set allowCleartext=true or use HTTPS)",
                        ip
                    )));
                }
            }
            url::Host::Domain(domain) => {
                // Block common internal domains when not allowing internal
                if !config.allow_internal {
                    let blocked_domains = ["localhost", "127.0.0.1", "0.0.0.0", "local"];
                    if blocked_domains.contains(&domain) {
                        return Err(CamelError::ProcessorError(format!(
                            "Domain '{}' is not allowed",
                            domain
                        )));
                    }
                }
            }
        }
    }

    Ok(())
}

/// Resolve hostname and optionally validate IPs via SSRF check.
/// Always resolves for DNS pinning (TOCTOU prevention).
/// When `allow_internal` is true, all resolved addresses are returned as-is.
/// When false, only non-blocked IPs are returned.
/// Returns a String error so callers can map to the appropriate `CamelError` variant.
pub(crate) async fn resolve_and_validate_host(
    host: &str,
    port: u16,
    allow_internal: bool,
) -> Result<Vec<std::net::SocketAddr>, String> {
    let resolved: Vec<std::net::SocketAddr> = tokio::time::timeout(Duration::from_secs(5), async {
        #[cfg(test)]
        if let Ok(addrs) = RESOLVER_SPY.try_with(|spy| {
            spy.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            spy.addrs.clone()
        }) {
            return Ok(addrs);
        }
        tokio::net::lookup_host((host, port))
            .await
            .map(|it| it.collect::<Vec<_>>())
    })
    .await
    .map_err(|_| "DNS resolution timed out (5s)".to_string())?
    .map_err(|e| format!("DNS resolution failed: {e}"))?;

    // An empty resolution must fail closed on both branches: under
    // allow_internal=true it would otherwise return an empty pin set, which
    // collapses the port distinction in the pinned-client cache key and gives
    // reqwest zero addresses at connect time.
    if resolved.is_empty() {
        return Err(format!("host '{host}' did not resolve to any addresses"));
    }

    if allow_internal {
        return Ok(resolved);
    }

    let validated: Vec<std::net::SocketAddr> = resolved
        .into_iter()
        .filter(|sa| !is_ssrf_blocked_ip(&sa.ip()))
        .collect();

    if validated.is_empty() {
        return Err(format!("host '{host}' resolves only to blocked IPs (SSRF)"));
    }

    Ok(validated)
}

/// Validates a redirect target URL for SSRF. If the host is a domain name,
/// resolves it and checks all resulting IPs. Returns the resolved socket
/// addresses on success so the caller can pin them via `resolve_to_addrs`.
/// Classified URL host. `Url::host_str()` renders an IPv6 literal
/// bracketed (`[::1]`), which `IpAddr::parse` rejects — the historical bug
/// that routed IPv6-literal targets down the DNS-resolver branch where
/// `lookup_host("[::1]")` can never resolve (rc-uwaj). `Url::host()` yields
/// the unbracketed `Host::Ipv6`/`Host::Ipv4` for literals, so classification
/// via this enum treats both IP families as literals.
enum ClassifiedHost {
    Ip(std::net::IpAddr),
    Domain(String),
}

fn classify_host(url: &url::Url) -> Option<ClassifiedHost> {
    match url.host()? {
        url::Host::Domain(domain) => Some(ClassifiedHost::Domain(domain.to_string())),
        url::Host::Ipv4(ip) => Some(ClassifiedHost::Ip(ip.into())),
        url::Host::Ipv6(ip) => Some(ClassifiedHost::Ip(ip.into())),
    }
}

pub(crate) async fn validate_redirect_target_for_ssrf(
    url: &url::Url,
    allow_internal: bool,
    allow_cleartext: bool,
) -> Result<Vec<std::net::SocketAddr>, CamelError> {
    let host = classify_host(url)
        .ok_or_else(|| CamelError::ProcessorError("Redirect URL has no host".to_string()))?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| CamelError::ProcessorError("Redirect URL has no port".to_string()))?;

    match host {
        // If the host is an IP literal (IPv4 or unbracketed IPv6), check it
        // directly — never the DNS resolver.
        ClassifiedHost::Ip(ip) => {
            let is_blocked = is_ssrf_blocked_ip(&ip);
            if !allow_internal && is_blocked {
                return Err(CamelError::ProcessorError(format!(
                    "Redirect target is a blocked IP: {}",
                    ip
                )));
            }
            // ADR-0081: cleartext redirect to a public target requires
            // per-endpoint consent — independent of allow_internal.
            if !is_blocked && url.scheme() == "http" && !allow_cleartext {
                return Err(CamelError::ProcessorError(format!(
                    "Redirect to public IP '{}' not allowed over HTTP (set allowCleartext=true or use HTTPS)",
                    ip
                )));
            }
            Ok(vec![std::net::SocketAddr::new(ip, port)])
        }
        ClassifiedHost::Domain(host_str) => {
            // Domain name: use shared resolver with DNS timeout (always
            // resolves for pinning)
            let addrs = resolve_and_validate_host(&host_str, port, allow_internal)
                .await
                .map_err(|e| {
                    CamelError::ProcessorError(format!(
                        "Failed to resolve redirect host '{host_str}': {e}"
                    ))
                })?;

            // ADR-0081: cleartext redirect to a host that resolves to a
            // public IP requires per-endpoint consent.
            if url.scheme() == "http"
                && !allow_cleartext
                && let Some(public_addr) = addrs.iter().find(|sa| !is_ssrf_blocked_ip(&sa.ip()))
            {
                return Err(CamelError::ProcessorError(format!(
                    "Redirect host '{host_str}' resolves to public IP {} — not allowed over HTTP (set allowCleartext=true or use HTTPS)",
                    public_addr.ip()
                )));
            }

            Ok(addrs)
        }
    }
}

/// Resolves the initial request URL's hostname, validates all resolved IPs against the
/// SSRF blocklist (`is_ssrf_blocked_ip`), and returns the host + socket addresses for
/// DNS pinning.
///
/// DNS pinning via reqwest's `resolve_to_addrs` closes the TOCTOU window between
/// validation and connection: an attacker cannot rebind the DNS to a private IP after
/// validation succeeds, because reqwest connects directly to the validated addresses.
///
/// Returns `None` when no pinning is needed:
/// - Host is an IP literal (already validated directly in `validate_url_for_ssrf`)
/// - URL has no host
///
/// Under `allow_internal=true`, resolution STILL happens for DNS pinning, and:
/// - If scheme is HTTP and any resolved IP is public → rejected unless
///   `allow_cleartext` consent is set (ADR-0081)
/// - If all resolved IPs are internal → return `Some((host, addrs))` for pinning
///
/// Returns `Some((host, addrs))` with validated addresses + extracted host string
/// so the caller can pass both directly to `build_client(…, Some((&host, &addrs)))`
/// without re-parsing the URL.
pub(crate) async fn resolve_initial_url_for_ssrf(
    url: &str,
    allow_internal: bool,
    allow_cleartext: bool,
) -> Result<Option<(String, Vec<std::net::SocketAddr>)>, CamelError> {
    let parsed = url::Url::parse(url)
        .map_err(|e| CamelError::ProcessorError(format!("Invalid URL: {}", e)))?;

    // IP literals (IPv4 and IPv6) are validated directly in
    // validate_url_for_ssrf — no pinning needed
    let host_str = match classify_host(&parsed) {
        None => return Ok(None),
        Some(ClassifiedHost::Ip(_)) => return Ok(None),
        Some(ClassifiedHost::Domain(domain)) => domain,
    };

    let port = parsed.port_or_known_default().ok_or_else(|| {
        CamelError::ProcessorError(format!(
            "URL '{}' has no recognizable port",
            redact_url_for_diagnostics(url)
        ))
    })?;

    let host_str_clone = host_str.clone();
    // Always resolve for DNS pinning — even under allow_internal
    let addrs = resolve_and_validate_host(&host_str, port, allow_internal)
        .await
        .map_err(|e| {
            CamelError::ProcessorError(format!("Failed to resolve host '{host_str_clone}': {e}"))
        })?;

    // ADR-0081: cleartext http:// to a host that resolves to a public IP
    // requires per-endpoint consent.
    if parsed.scheme() == "http"
        && !allow_cleartext
        && let Some(public_addr) = addrs.iter().find(|sa| !is_ssrf_blocked_ip(&sa.ip()))
    {
        return Err(CamelError::ProcessorError(format!(
            "Host '{host_str_clone}' resolves to public IP {} — not allowed over HTTP (set allowCleartext=true or use HTTPS)",
            public_addr.ip()
        )));
    }

    Ok(Some((host_str, addrs)))
}

/// Sends an HTTP request with manual redirect following and per-hop SSRF validation.
///
/// This replaces reqwest's built-in redirect following, which cannot perform
/// async DNS resolution or SSRF checks on redirect targets. Each redirect hop:
/// 1. Parses the Location header
/// 2. Rewrites method for 303/301/302 (POST → GET)
/// 3. Strips Authorization/Cookie on cross-origin redirects
/// 4. Resolves the target hostname and validates all IPs against SSRF blocklist
/// 5. Builds the per-hop client with `resolve_to_addrs` from the endpoint's
///    pinned-client cache (hostname targets) or reuses the shared unpinned
///    client (IP-literal targets)
#[allow(clippy::too_many_arguments)]
pub(crate) async fn send_with_ssrf_safe_redirects(
    initial_client: &reqwest::Client,
    shared_client: &reqwest::Client,
    pinned_cache: &crate::client_cache::PinnedClientCache,
    http_config: &HttpConfig,
    endpoint_config: &HttpEndpointConfig,
    method: reqwest::Method,
    initial_url: &str,
    headers: Vec<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    body: Option<Vec<u8>>,
    max_redirects: usize,
    response_timeout: Option<std::time::Duration>,
) -> Result<reqwest::Response, CamelError> {
    let mut current_client = initial_client.clone();
    let mut current_method = method;
    let mut current_url = initial_url.to_string();
    let mut current_headers = headers;
    let mut current_body = body;

    for redirect_count in 0..=max_redirects {
        let mut request = current_client.request(current_method.clone(), &current_url);

        // Apply per-hop response timeout (prevents slow-hop hang)
        if let Some(timeout) = response_timeout {
            request = request.timeout(timeout);
        }

        // Apply headers
        for (name, value) in &current_headers {
            request = request.header(name, value);
        }

        // Apply body
        if let Some(ref body_bytes) = current_body
            && !body_bytes.is_empty()
        {
            request = request.body(body_bytes.clone());
        }

        let response = request
            .send()
            .await
            .map_err(|e| CamelError::ProcessorError(format!("HTTP request failed: {e}")))?;

        let status = response.status().as_u16();

        // Only follow actual redirect statuses. Other 3xx (e.g. 304 Not Modified)
        // are returned as-is — they don't carry a Location header.
        if ![301, 302, 303, 307, 308].contains(&status) {
            return Ok(response);
        }

        // Check if redirect limit reached AFTER receiving the response.
        // max_redirects=0 means "send once, return redirect as-is".
        if redirect_count == max_redirects {
            return Ok(response);
        }

        // Extract Location header
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                CamelError::ProcessorError("Redirect response has no Location header".to_string())
            })?;

        // Parse the redirect target URL relative to the current URL
        let current_parsed = url::Url::parse(&current_url)
            .map_err(|e| CamelError::ProcessorError(format!("Invalid current URL: {}", e)))?;
        let redirect_url = current_parsed
            .join(location)
            .map_err(|e| CamelError::ProcessorError(format!("Invalid redirect Location: {}", e)))?;

        // Determine if this is a cross-origin redirect
        let is_cross_origin = redirect_url.scheme() != current_parsed.scheme()
            || redirect_url.host_str() != current_parsed.host_str()
            || redirect_url.port_or_known_default() != current_parsed.port_or_known_default();

        // Method rewrite: 303 always → GET; 301/302 with POST → GET
        let new_method = if status == 303
            || ((status == 301 || status == 302) && current_method == reqwest::Method::POST)
        {
            reqwest::Method::GET
        } else {
            current_method.clone()
        };

        // Strip sensitive headers on cross-origin redirects.
        // Audit 2026-08-31, F2-5: Authorization+Cookie alone let custom
        // credential headers (X-API-Key, X-Auth-Token, …) leak to the redirect
        // target. Use the industry-standard sensitive-header set (matches
        // curl/reqwest defaults) plus common API-key header names; scheme
        // downgrades (https→http) additionally strip Proxy-Authorization.
        let is_downgrade = current_parsed.scheme() == "https" && redirect_url.scheme() == "http";
        let new_headers: Vec<(reqwest::header::HeaderName, reqwest::header::HeaderValue)> =
            if is_cross_origin {
                current_headers
                    .into_iter()
                    .filter(|(name, _)| !is_sensitive_redirect_header(name, is_downgrade))
                    .collect()
            } else {
                current_headers.clone()
            };

        // Drop body on method change to GET
        let new_body = if new_method == reqwest::Method::GET {
            None
        } else {
            current_body.clone()
        };

        // allowedUriHosts fence (rc-sxe1x): every followRedirects hop is
        // validated against the endpoint fence in addition to the SSRF
        // checks — a fence-trusted origin must not pivot to any other host
        // via a redirect. ADR-0071 scopes the fence to override
        // resolution; this extends the same entries hop-by-hop.
        if let Some(fence) = &endpoint_config.allowed_uri_hosts
            && !uri_host_allowed(redirect_url.as_str(), fence)?
        {
            return Err(CamelError::ProcessorError(format!(
                "Redirect Location host not allowed by allowedUriHosts fence: {}",
                redact_url_for_diagnostics(redirect_url.as_str())
            )));
        }

        if let Some(host) = redirect_url.host_str()
            && self::host_is_blocked(host, &endpoint_config.blocked_hosts)
        {
            return Err(CamelError::ProcessorError(format!(
                "Host '{}' is blocked",
                host
            )));
        }

        // SSRF validation: resolve and validate the redirect target
        let resolved_addrs = validate_redirect_target_for_ssrf(
            &redirect_url,
            endpoint_config.allow_internal,
            endpoint_config.allow_cleartext,
        )
        .await?;

        // Build the per-hop client with DNS pinning: hostname targets build
        // through the endpoint's pinned-client cache; IP-literal targets
        // (IPv4 and IPv6) reuse the shared unpinned client and never enter
        // the cache.
        let redirect_host = redirect_url.host_str().unwrap_or("").to_string();
        if matches!(classify_host(&redirect_url), Some(ClassifiedHost::Ip(_))) {
            current_client = shared_client.clone();
        } else {
            // A failed pinned build (strict fail-closed material
            // conflict) propagates into the redirect error path — no
            // degraded client is built or served.
            current_client = pinned_cache
                .get_or_build(&redirect_host, &resolved_addrs, || {
                    build_client(http_config, Some((redirect_host.as_str(), &resolved_addrs)))
                })
                .await?;
        }

        current_method = new_method;
        current_url = redirect_url.to_string();
        current_headers = new_headers;
        current_body = new_body;
    }

    unreachable!("loop exits via return inside")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HttpEndpointConfig;
    use crate::{PINNED_CLIENT_MAX_ENTRIES, PINNED_CLIENT_TTL, PinnedClientCache};
    use camel_component_api::UriConfig;
    use camel_component_api::test_support::http::{HttpTestServer, Responder, Response};

    /// Audit 2026-08-31, F2-5: sensitive custom headers must be stripped
    /// on cross-origin redirect replay.
    #[test]
    fn test_sensitive_redirect_headers() {
        use reqwest::header::HeaderName;
        let h = |s: &str| HeaderName::from_bytes(s.as_bytes()).unwrap();

        assert!(is_sensitive_redirect_header(&h("authorization"), false));
        assert!(is_sensitive_redirect_header(&h("cookie"), false));
        assert!(is_sensitive_redirect_header(&h("x-api-key"), false));
        assert!(is_sensitive_redirect_header(
            &h("X-Auth-Token".to_lowercase().as_str()),
            false
        ));
        assert!(is_sensitive_redirect_header(
            &h("proxy-authorization"),
            true
        ));
        assert!(!is_sensitive_redirect_header(
            &h("proxy-authorization"),
            false
        ));
        assert!(!is_sensitive_redirect_header(&h("content-type"), false));
        assert!(!is_sensitive_redirect_header(&h("x-request-id"), false));
    }

    /// Audit 2026-08-31 F5-4 (rc-a67at): the no-port error echoes the URL
    /// through `redact_url_for_diagnostics` — userinfo never leaks.
    #[tokio::test]
    async fn resolve_initial_url_no_port_error_masks_userinfo() {
        // A non-special scheme has no default port in
        // `Url::port_or_known_default`, so the URL reaches the no-port
        // error carrying userinfo.
        let err = resolve_initial_url_for_ssrf("xyz://user:pass@host/mcp", false, false)
            .await
            .unwrap_err();
        let msg = match &err {
            camel_component_api::CamelError::ProcessorError(m) => m.clone(),
            other => panic!("expected ProcessorError, got: {other:?}"),
        };
        assert!(msg.contains("no recognizable port"), "msg: {msg}");
        assert!(!msg.contains("user:pass@"), "userinfo leaked: {msg}");
    }

    #[test]
    fn test_validate_url_for_ssrf_blocks_and_allows_hosts() {
        let mut cfg = HttpEndpointConfig::from_uri("http://example.com").unwrap();
        cfg.blocked_hosts = vec!["blocked.local".to_string()];
        cfg.allow_internal = false;

        let blocked = validate_url_for_ssrf("http://blocked.local/api", &cfg);
        assert!(blocked.is_err());

        let private_ip = validate_url_for_ssrf("http://127.0.0.1/api", &cfg);
        assert!(private_ip.is_err());

        cfg.allow_internal = true;
        let allowed = validate_url_for_ssrf("http://127.0.0.1/api", &cfg);
        assert!(allowed.is_ok());
    }

    #[test]
    fn host_is_blocked_semantics_table() {
        let blocked = ["blocked.local".to_string(), "10.0.0.5".to_string()];
        for host in [
            "blocked.local",
            "blocked.local.",
            "BLOCKED.LOCAL",
            "api.blocked.local",
            "a.b.blocked.local.",
            "10.0.0.5",
        ] {
            assert!(
                super::host_is_blocked(host, &blocked),
                "{host} must be blocked"
            );
        }
        for host in ["evilblocked.local", "blocked.local.evil"] {
            assert!(
                !super::host_is_blocked(host, &blocked),
                "{host} must be allowed"
            );
        }
        assert!(
            !super::host_is_blocked("blocked.local", &[]),
            "empty blocklist must allow everything"
        );
    }

    #[test]
    fn host_is_blocked_ipv6_semantics_table() {
        for (entry, hosts) in [
            ("[::1]", vec!["[::1]", "::1", "[0:0:0:0:0:0:0:1]"]),
            ("::1", vec!["[::1]", "::1"]),
            ("[::1].", vec!["[::1]", "::1"]),
            (
                "[2001:db8::1]",
                vec!["[2001:DB8::1]", "[2001:0DB8:0000:0000:0000:0000:0000:0001]"],
            ),
        ] {
            let blocked = [entry.to_string()];
            for host in hosts {
                assert!(
                    super::host_is_blocked(host, &blocked),
                    "{host} must match blocked entry {entry}"
                );
            }
        }

        for entry in ["[::ffff:127.0.0.1]", "::ffff:127.0.0.1"] {
            let blocked = [entry.to_string()];
            for host in [
                "[::ffff:127.0.0.1]",
                "::ffff:127.0.0.1",
                "[::ffff:7f00:1]",
                "127.0.0.1",
            ] {
                assert!(
                    super::host_is_blocked(host, &blocked),
                    "{host} must match blocked IPv4-mapped entry {entry}"
                );
            }
            for host in ["[::2]", "[2001:db8::1]"] {
                assert!(
                    !super::host_is_blocked(host, &blocked),
                    "{host} must not match blocked IPv4-mapped entry {entry}"
                );
            }
        }

        assert!(
            !super::host_is_blocked("[blocked.local]", &["blocked.local".to_string()]),
            "brackets must not be stripped for DNS matching"
        );
        assert!(
            super::host_is_blocked("10.0.0.5", &["0.5".to_string()]),
            "existing suffix deny 0.5 must still cover 10.0.0.5"
        );
        assert!(
            super::host_is_blocked("api.10.0.0.5", &["10.0.0.5".to_string()]),
            "existing subdomain deny 10.0.0.5 must still cover api.10.0.0.5"
        );
    }

    #[test]
    fn initial_url_blocked_ipv6_literal_rejected_bracket_and_bare_entries() {
        for entry in ["[::1]", "::1"] {
            let mut cfg = HttpEndpointConfig::from_uri("http://example.com/?allowInternal=true")
                .expect("endpoint config parses");
            cfg.blocked_hosts = vec![entry.to_string()];
            let result = super::validate_url_for_ssrf("http://[::1]:8080/api", &cfg);
            match result {
                Err(CamelError::ProcessorError(m)) => {
                    assert_eq!(m, "Host '[::1]' is blocked", "entry: {entry}");
                }
                other => panic!("expected ProcessorError for entry {entry}, got: {other:?}"),
            }
        }
    }

    #[test]
    fn initial_url_blocked_ipv4_mapped_ipv6_rejected_both_entry_forms() {
        for entry in ["[::ffff:127.0.0.1]", "::ffff:127.0.0.1"] {
            let mut cfg = HttpEndpointConfig::from_uri("http://example.com/?allowInternal=true")
                .expect("endpoint config parses");
            cfg.allow_internal = true;
            cfg.blocked_hosts = vec![entry.to_string()];
            let result = super::validate_url_for_ssrf("http://[::ffff:127.0.0.1]:8080/api", &cfg);
            match result {
                Err(CamelError::ProcessorError(m)) => {
                    assert_eq!(m, "Host '[::ffff:7f00:1]' is blocked", "entry: {entry}");
                }
                other => panic!("expected ProcessorError for entry {entry}, got: {other:?}"),
            }
        }
    }

    #[test]
    fn initial_url_allowed_ipv6_literal_not_blocked() {
        let mut cfg = HttpEndpointConfig::from_uri(
            "http://example.com/?allowInternal=true&allowCleartext=true",
        )
        .expect("endpoint config parses");
        cfg.blocked_hosts = vec!["[::1]".to_string()];
        let result = super::validate_url_for_ssrf("http://[2001:db8::1]/api", &cfg);
        assert!(
            result.is_ok(),
            "allowed IPv6 literal must not be rejected: {result:?}"
        );
    }

    #[test]
    fn test_validate_url_initial_blocked_host_exact_error() {
        let mut cfg = HttpEndpointConfig::from_uri("http://example.com").unwrap();
        cfg.blocked_hosts = vec!["blocked.local".to_string()];
        let result = super::validate_url_for_ssrf("http://blocked.local/api", &cfg);
        match result {
            Err(CamelError::ProcessorError(m)) => {
                assert_eq!(m, "Host 'blocked.local' is blocked");
            }
            other => panic!("expected ProcessorError, got: {other:?}"),
        }
    }

    /// Audit 2026-08-31, F2-2: blocklist matching must not be bypassable by
    /// trailing dots, case shifts, or subdomains.
    #[test]
    fn test_blocked_hosts_normalized_and_subdomain_aware() {
        let mut cfg = HttpEndpointConfig::from_uri("http://example.com").unwrap();
        cfg.blocked_hosts = vec!["blocked.local".to_string()];
        cfg.allow_internal = false;

        for evil in [
            "http://blocked.local/api",      // exact
            "http://blocked.local./api",     // trailing root dot
            "http://BLOCKED.LOCAL/api",      // case
            "http://api.blocked.local/api",  // subdomain
            "http://a.b.blocked.local./api", // nested subdomain + dot
        ] {
            assert!(
                validate_url_for_ssrf(evil, &cfg).is_err(),
                "{evil} must be blocked"
            );
        }

        // Suffix-but-not-subdomain must NOT be blocked (evilblocked.local).
        assert!(
            validate_url_for_ssrf("http://evilblocked.local/api", &cfg).is_ok(),
            "non-subdomain suffix must stay allowed"
        );
    }

    /// Public-IP cleartext rejection is governed by `allow_cleartext`
    /// (ADR-0081), not `allow_internal`: with allow_internal=true and
    /// allow_cleartext=false, public cleartext stays rejected while
    /// private cleartext stays allowed.
    #[test]
    fn test_validate_url_rejects_public_http_under_allow_internal() {
        let mut cfg = HttpEndpointConfig::from_uri("http://example.com").unwrap();
        cfg.allow_internal = true;
        cfg.allow_cleartext = false;

        // Public IP over HTTP should be rejected
        let result = validate_url_for_ssrf("http://1.1.1.1/api", &cfg);
        assert!(
            result.is_err(),
            "public IP over HTTP should be rejected under allow_internal"
        );
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("HTTPS") || err.contains("public"),
            "error should mention HTTPS requirement, got: {err}"
        );

        // Private IP over HTTP should be allowed
        let result = validate_url_for_ssrf("http://127.0.0.1/api", &cfg);
        assert!(
            result.is_ok(),
            "private IP over HTTP should be allowed under allow_internal"
        );
    }

    /// Regression: HTTPS public-IP literals are unaffected by the
    /// cleartext rule (ADR-0081 gates cleartext transport only).
    #[test]
    fn test_validate_url_public_https_literals_ok() {
        let cfg = HttpEndpointConfig::from_uri("http://example.com").unwrap();
        assert!(
            validate_url_for_ssrf("https://1.1.1.1/api", &cfg).is_ok(),
            "HTTPS to a public IP literal must stay allowed by default"
        );
    }

    /// `allow_cleartext=true` admits cleartext to public targets — with or
    /// without `allow_internal` (the two consents are independent,
    /// ADR-0081).
    #[test]
    fn test_validate_url_allows_public_http_with_allow_cleartext() {
        let mut cfg = HttpEndpointConfig::from_uri("http://example.com").unwrap();
        cfg.allow_cleartext = true;
        cfg.allow_internal = false;
        assert!(
            validate_url_for_ssrf("http://1.1.1.1/api", &cfg).is_ok(),
            "allow_cleartext must admit public cleartext without allow_internal"
        );
        cfg.allow_internal = true;
        assert!(
            validate_url_for_ssrf("http://1.1.1.1/api", &cfg).is_ok(),
            "allow_cleartext must admit public cleartext under allow_internal"
        );
    }

    /// ADR-0081: cleartext `http://` to a PUBLIC target is rejected by
    /// default — independent of `allow_internal`. Error messages must name
    /// the remedy and must not leak query secrets or userinfo.
    #[test]
    fn test_validate_url_rejects_public_http_by_default() {
        let cfg = HttpEndpointConfig::from_uri("http://example.com").unwrap();
        for url in [
            "http://1.1.1.1/api",
            "http://1.1.1.1/api?token=sekrit99",
            "http://user:pass@1.1.1.1/api",
        ] {
            let err = validate_url_for_ssrf(url, &cfg).err().unwrap_or_else(|| {
                panic!("cleartext public target must be rejected by default: {url}")
            });
            let msg = err.to_string();
            assert!(msg.contains("allowCleartext"), "msg: {msg}");
            assert!(msg.contains("1.1.1.1"), "msg: {msg}");
            assert!(!msg.contains("sekrit99"), "query secret leaked: {msg}");
            assert!(
                !msg.contains("user") && !msg.contains("pass"),
                "userinfo leaked: {msg}"
            );
        }
    }

    /// Non-http(s) schemes are rejected under both policies
    #[test]
    fn test_validate_url_rejects_non_http_schemes() {
        let cfg = HttpEndpointConfig::from_uri("http://example.com").unwrap();
        let result = validate_url_for_ssrf("ftp://example.com/file", &cfg);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("scheme") || err.contains("http"), "got: {err}");
    }

    /// Unit test: validate_redirect_target_for_ssrf blocks private IPs
    #[tokio::test]
    async fn test_validate_redirect_target_blocks_private_ip() {
        let url = url::Url::parse("http://127.0.0.1:8080/internal").unwrap();
        let result = validate_redirect_target_for_ssrf(&url, false, false).await;
        assert!(result.is_err(), "Should block redirect to 127.0.0.1");
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("blocked IP") || err.contains("private IP"),
            "Error should mention IP blocking, got: {err}"
        );
    }

    /// Unit test: validate_redirect_target_for_ssrf allows private IPs when configured
    #[tokio::test]
    async fn test_validate_redirect_target_allows_private_ip_when_configured() {
        let url = url::Url::parse("http://127.0.0.1:8080/internal").unwrap();
        let result = validate_redirect_target_for_ssrf(&url, true, false).await;
        assert!(
            result.is_ok(),
            "Should allow redirect to 127.0.0.1 when allow_internal=true"
        );
    }

    /// rc-uwaj: an IPv6-literal redirect target is classified via
    /// `Url::host()` (`Host::Ipv6`), not the bracketed `host_str()` string —
    /// `[::1]` must take the literal branch (validated directly), never the
    /// DNS resolver, which cannot resolve a bracketed name.
    #[tokio::test]
    async fn test_validate_redirect_target_ipv6_literal_treated_as_literal() {
        let url = url::Url::parse("http://[::1]:8080/internal").unwrap();
        let addrs = validate_redirect_target_for_ssrf(&url, true, false)
            .await
            .expect("IPv6 literal must validate as a literal, not via DNS");
        assert_eq!(
            addrs,
            vec!["[::1]:8080".parse::<std::net::SocketAddr>().unwrap()],
            "the literal's own address comes back pinned to the URL port"
        );
    }

    /// rc-uwaj: IPv6 literals stay inside the SSRF blocklist regime — the
    /// loopback IPv6 literal is a blocked IP when allow_internal=false.
    #[tokio::test]
    async fn test_validate_redirect_target_ipv6_literal_blocked_when_not_internal() {
        let url = url::Url::parse("http://[::1]:8080/internal").unwrap();
        let err = validate_redirect_target_for_ssrf(&url, false, false)
            .await
            .expect_err("blocked IPv6 literal must be rejected without allow_internal");
        assert!(
            err.to_string().contains("blocked IP"),
            "error must name the blocked-IP class, got: {err}"
        );
    }

    /// rc-uwaj regression guard: IPv4 literals classify exactly as before.
    #[tokio::test]
    async fn test_validate_redirect_target_ipv4_literal_unchanged() {
        let url = url::Url::parse("http://127.0.0.1:9000/internal").unwrap();
        let addrs = validate_redirect_target_for_ssrf(&url, true, false)
            .await
            .unwrap();
        assert_eq!(addrs.len(), 1);
        assert_eq!(addrs[0].ip().to_string(), "127.0.0.1");
        assert_eq!(addrs[0].port(), 9000);
    }

    /// ADR-0081: a cleartext redirect to a public IP literal is rejected
    /// by default and under allow_internal; `allow_cleartext` admits it.
    #[tokio::test]
    async fn test_validate_redirect_target_rejects_public_http_by_default() {
        let url = url::Url::parse("http://1.1.1.1:80/x").unwrap();
        for allow_internal in [false, true] {
            let err = validate_redirect_target_for_ssrf(&url, allow_internal, false)
                .await
                .unwrap_err();
            assert!(
                err.to_string().contains("allowCleartext"),
                "error must name the remedy, got: {err}"
            );
        }
        let addrs = validate_redirect_target_for_ssrf(&url, false, true)
            .await
            .expect("allow_cleartext must admit a public cleartext redirect");
        assert_eq!(addrs.len(), 1);
        assert_eq!(addrs[0].ip().to_string(), "1.1.1.1");
        assert_eq!(addrs[0].port(), 80);
    }

    /// ADR-0081: a cleartext redirect to a hostname resolving to a public
    /// IP is rejected by default and under allow_internal;
    /// `allow_cleartext` admits it.
    #[tokio::test]
    async fn test_validate_redirect_target_public_domain_http_rule() {
        let url = url::Url::parse("http://example.com/x").unwrap();
        for allow_internal in [false, true] {
            let err = validate_redirect_target_for_ssrf(&url, allow_internal, false)
                .await
                .unwrap_err();
            assert!(
                err.to_string().contains("allowCleartext"),
                "error must name the remedy, got: {err}"
            );
        }
        assert!(
            validate_redirect_target_for_ssrf(&url, false, true)
                .await
                .is_ok(),
            "allow_cleartext must admit a public-domain cleartext redirect"
        );
    }

    /// Regression: HTTPS public-IP redirect targets stay allowed by
    /// default (ADR-0081 gates cleartext transport only).
    #[tokio::test]
    async fn test_validate_redirect_target_public_https_ok() {
        let url = url::Url::parse("https://1.1.1.1:443/x").unwrap();
        let addrs = validate_redirect_target_for_ssrf(&url, false, false)
            .await
            .expect("HTTPS public-IP redirect must stay allowed");
        assert_eq!(addrs.len(), 1);
        assert_eq!(addrs[0].ip().to_string(), "1.1.1.1");
        assert_eq!(addrs[0].port(), 443);
    }

    /// rc-uwaj: IPv6-literal initial URLs return None (no pinning), same as
    /// IPv4 literals — not a resolver round-trip on a bracketed string.
    #[tokio::test]
    async fn test_resolve_initial_url_ipv6_literal_returns_none() {
        let out = resolve_initial_url_for_ssrf("http://[::1]:8080/internal", true, false).await;
        assert_eq!(
            out.expect("IPv6 literal initial URL must not error"),
            None,
            "IP literals need no DNS pinning"
        );
    }

    /// DNS-rebinding TOCTOU prevention: resolve_initial_url_for_ssrf validates
    /// that the initial request URL's hostname does not resolve to a private IP.
    /// None = no pinning needed (IP literal).
    #[tokio::test]
    async fn test_resolve_initial_url_for_ssrf_blocks_private_ip() {
        // localhost → 127.0.0.1 → blocked
        let err = resolve_initial_url_for_ssrf("http://localhost:8080/path", false, false)
            .await
            .expect_err("localhost must resolve to loopback and be blocked");
        assert!(
            matches!(&err, CamelError::ProcessorError(_)),
            "DNS resolution failure at request-execution time should be ProcessorError, not Config, got: {err:?}"
        );
        let msg = err.to_string();
        assert!(
            msg.contains("private IP") || msg.contains("blocked IP") || msg.contains("SSRF"),
            "Error should mention IP blocking/SSRF, got: {msg}"
        );
    }

    /// When allow_internal=true, resolution STILL happens for DNS pinning.
    /// localhost resolves to 127.0.0.1 (internal), so it returns Some for pinning.
    #[tokio::test]
    async fn test_resolve_initial_url_allow_internal_still_pins() {
        let result = resolve_initial_url_for_ssrf("http://localhost:8080/path", true, false)
            .await
            .expect("should succeed when allow_internal=true");
        assert!(
            result.is_some(),
            "should return Some for DNS pinning even when allow_internal=true"
        );
        let (host, addrs) = result.unwrap();
        assert_eq!(host, "localhost");
        assert!(
            !addrs.is_empty(),
            "should have resolved addresses for pinning"
        );
    }

    /// IP-literal URLs don't need DNS pinning (validated directly).
    #[tokio::test]
    async fn test_resolve_initial_url_ip_literal_returns_none() {
        let result = resolve_initial_url_for_ssrf("http://127.0.0.1:8080/path", false, false)
            .await
            .expect("IP literal should return Ok(None)");
        assert!(result.is_none(), "IP literal should return None");
    }

    /// Public hostname over HTTPS resolves to non-blocked IPs and returns
    /// Some for pinning — the ADR-0081 cleartext rule never fires for
    /// `https://` URLs.
    #[tokio::test]
    async fn test_resolve_initial_url_public_https_host_returns_addrs() {
        let result = resolve_initial_url_for_ssrf("https://example.com/", false, false)
            .await
            .expect("example.com should resolve and not be blocked");
        let (host, addrs) = result.expect("example.com should return Some for pinning");
        assert!(
            !addrs.is_empty(),
            "example.com should resolve to at least one addr for pinning"
        );
        assert_eq!(host, "example.com", "should return the hostname unchanged");
    }

    /// ADR-0081: cleartext http:// to a hostname resolving to a public IP
    /// is rejected by default AND under allow_internal — the remedy names
    /// `allowCleartext`.
    #[tokio::test]
    async fn test_resolve_initial_url_rejects_public_http_by_default() {
        for allow_internal in [false, true] {
            let err = resolve_initial_url_for_ssrf("http://example.com/", allow_internal, false)
                .await
                .unwrap_err();
            assert!(
                err.to_string().contains("allowCleartext"),
                "error must name the remedy, got: {err}"
            );
        }
    }

    /// `allow_cleartext=true` admits cleartext to a public hostname — with
    /// or without `allow_internal` — and still pins the resolved
    /// addresses.
    #[tokio::test]
    async fn test_resolve_initial_url_allows_public_http_with_allow_cleartext() {
        for allow_internal in [false, true] {
            let result = resolve_initial_url_for_ssrf("http://example.com/", allow_internal, true)
                .await
                .expect("allow_cleartext must admit cleartext to a public host");
            assert!(
                result.is_some(),
                "should return Some for DNS pinning with allow_cleartext"
            );
        }
    }

    /// Local responder that accepts any number of HTTP/1.1 connections on an
    /// ephemeral 127.0.0.1 port and answers each with a minimal 302 redirect
    /// to `location`. Returns `(base_url, JoinHandle)`.
    async fn spawn_302_responder(location: String) -> (String, tokio::task::JoinHandle<()>) {
        let response = Response::raw(
            format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n")
                .into_bytes(),
        );
        let server = HttpTestServer::start(Responder::Fixed(response))
            .await
            .expect("start 302 harness listener");
        let base_url = format!("http://localhost:{}", server.port());
        let handle = tokio::spawn(async move {
            let _server = server;
            std::future::pending::<()>().await;
        });
        (base_url, handle)
    }

    /// Local responder that accepts any number of HTTP/1.1 connections on an
    /// ephemeral 127.0.0.1 port and answers each with a fixed 200 OK.
    /// Returns `(base_url, JoinHandle)`.
    async fn spawn_200_responder() -> (String, tokio::task::JoinHandle<()>) {
        let server = HttpTestServer::start(Responder::Fixed(Response::ok("ok")))
            .await
            .expect("start 200 harness listener");
        let base_url = format!("http://localhost:{}", server.port());
        let handle = tokio::spawn(async move {
            let _server = server;
            std::future::pending::<()>().await;
        });
        (base_url, handle)
    }

    /// Port of a responder base URL, for tests that must target a different
    /// authority on the same kind of listener.
    fn responder_port(base_url: &str) -> u16 {
        url::Url::parse(base_url)
            .expect("responder base URL parses")
            .port()
            .expect("responder base URL carries an explicit port")
    }

    /// Redirect hops to a hostname target build one pinned client through
    /// the endpoint's cache and reuse it on subsequent calls; the hostname
    /// initial request itself goes through `initial_client` untouched and
    /// never enters the cache.
    #[tokio::test]
    async fn redirect_hostname_target_reuses_cached_client() {
        let (hop_base, _hop_handle) = spawn_200_responder().await;
        let hop_port = responder_port(&hop_base);
        let (entry_base, _entry_handle) =
            spawn_302_responder(format!("http://localhost:{hop_port}/hop")).await;
        let entry_port = responder_port(&entry_base);

        let cache = PinnedClientCache::new(PINNED_CLIENT_TTL, PINNED_CLIENT_MAX_ENTRIES);
        // build_client sets redirect Policy::none(); a bare reqwest::Client
        // would auto-follow the 302 before the manual loop sees it.
        let shared = build_client(&HttpConfig::default(), None).expect("client must build"); // allow-unwrap(test)
        let endpoint_config = HttpEndpointConfig::from_uri("http://localhost/?allowInternal=true")
            .expect("endpoint config parses");

        for _ in 0..2 {
            let response = send_with_ssrf_safe_redirects(
                &shared,
                &shared,
                &cache,
                &HttpConfig::default(),
                &endpoint_config,
                reqwest::Method::GET,
                &format!("http://localhost:{entry_port}/start"),
                vec![],
                None,
                3,
                None,
            )
            .await
            .expect("redirect-following request succeeds");
            assert_eq!(response.status(), 200);
            assert_eq!(
                cache.build_count(),
                1,
                "only the localhost:{hop_port} hop enters the pinned \
                 cache — the initial request uses initial_client \
                 untouched, and the second call must reuse the hop entry"
            );
        }
    }

    /// A redirect hop to an IP-literal target bypasses the pinned cache and
    /// reuses the shared unpinned client; an IP-literal initial request
    /// likewise never enters the cache.
    #[tokio::test]
    async fn redirect_ip_literal_target_bypasses_cache() {
        let (hop_base, _hop_handle) = spawn_200_responder().await;
        let hop_port = responder_port(&hop_base);
        let (entry_base, _entry_handle) =
            spawn_302_responder(format!("http://127.0.0.1:{hop_port}/hop")).await;
        let entry_port = responder_port(&entry_base);

        let cache = PinnedClientCache::new(PINNED_CLIENT_TTL, PINNED_CLIENT_MAX_ENTRIES);
        let shared = build_client(&HttpConfig::default(), None).expect("client must build"); // allow-unwrap(test)
        let endpoint_config = HttpEndpointConfig::from_uri("http://localhost/?allowInternal=true")
            .expect("endpoint config parses");

        let response = send_with_ssrf_safe_redirects(
            &shared,
            &shared,
            &cache,
            &HttpConfig::default(),
            &endpoint_config,
            reqwest::Method::GET,
            &format!("http://127.0.0.1:{entry_port}/start"),
            vec![],
            None,
            3,
            None,
        )
        .await
        .expect("redirect-following request succeeds");

        assert_eq!(response.status(), 200);
        assert_eq!(
            cache.build_count(),
            0,
            "neither the literal initial request nor the literal hop may \
             enter the pinned cache"
        );
    }

    /// rc-sxe1x: every followRedirects hop is validated against the
    /// endpoint's `allowedUriHosts` fence — a redirect from the allowed
    /// origin to a non-allowed host is rejected, not silently followed.
    #[tokio::test]
    async fn redirect_hop_to_non_allowed_host_rejected_by_fence() {
        let (hop_base, _hop_handle) = spawn_200_responder().await;
        let hop_port = responder_port(&hop_base);
        let (entry_base, _entry_handle) =
            spawn_302_responder(format!("http://127.0.0.1:{hop_port}/hop")).await;
        let entry_port = responder_port(&entry_base);

        let cache = PinnedClientCache::new(PINNED_CLIENT_TTL, PINNED_CLIENT_MAX_ENTRIES);
        let shared = build_client(&HttpConfig::default(), None).expect("client must build"); // allow-unwrap(test)
        // Fence allows only the entry origin (localhost, any port); the
        // hop target is the 127.0.0.1 literal — a different host.
        let endpoint_config = HttpEndpointConfig::from_uri(
            "http://localhost/?allowInternal=true&allowedUriHosts=localhost",
        )
        .expect("endpoint config parses");
        assert!(
            endpoint_config.allowed_uri_hosts.is_some(),
            "allowedUriHosts option must parse into the fence"
        );

        let err = send_with_ssrf_safe_redirects(
            &shared,
            &shared,
            &cache,
            &HttpConfig::default(),
            &endpoint_config,
            reqwest::Method::GET,
            &format!("http://localhost:{entry_port}/start"),
            vec![],
            None,
            3,
            None,
        )
        .await
        .expect_err("redirect to a non-allowed host must be rejected");

        assert!(
            err.to_string().contains("allowedUriHosts"),
            "error must name the fence, got: {err}"
        );
    }

    /// rc-sxe1x positive control: a hop whose host IS in the fence follows
    /// normally.
    #[tokio::test]
    async fn redirect_hop_to_allowed_host_followed_by_fence() {
        let (hop_base, _hop_handle) = spawn_200_responder().await;
        let hop_port = responder_port(&hop_base);
        let (entry_base, _entry_handle) =
            spawn_302_responder(format!("http://localhost:{hop_port}/hop")).await;
        let entry_port = responder_port(&entry_base);

        let cache = PinnedClientCache::new(PINNED_CLIENT_TTL, PINNED_CLIENT_MAX_ENTRIES);
        let shared = build_client(&HttpConfig::default(), None).expect("client must build"); // allow-unwrap(test)
        // Fence allows localhost entries (any port) — entry and hop both
        // qualify.
        let endpoint_config = HttpEndpointConfig::from_uri(
            "http://localhost/?allowInternal=true&allowedUriHosts=localhost",
        )
        .expect("endpoint config parses");

        let response = send_with_ssrf_safe_redirects(
            &shared,
            &shared,
            &cache,
            &HttpConfig::default(),
            &endpoint_config,
            reqwest::Method::GET,
            &format!("http://localhost:{entry_port}/start"),
            vec![],
            None,
            3,
            None,
        )
        .await
        .expect("redirect to an allowed host must be followed");

        assert_eq!(response.status(), 200);
    }

    /// Header-recording variant of `spawn_200_responder`: answers each
    /// connection with a fixed 200 OK and records the (name, value) pairs
    /// of every received request header.
    async fn spawn_200_responder_capturing_headers() -> (
        String,
        std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let captured: std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>> =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured_for_responder = std::sync::Arc::clone(&captured);
        let server = HttpTestServer::start(Responder::route(move |request| {
            captured_for_responder
                .lock()
                .expect("capture lock")
                .extend(request.headers.iter().cloned());
            Response::ok("ok")
        }))
        .await
        .expect("start capturing harness listener");
        let base_url = format!("http://localhost:{}", server.port());
        let handle = tokio::spawn(async move {
            let _server = server;
            std::future::pending::<()>().await;
        });
        (base_url, captured, handle)
    }

    /// ADR-0081 companion: credential stripping at a cross-origin redirect
    /// hop is unaffected by `allow_cleartext` — transport consent never
    /// widens which headers ride the hop.
    #[tokio::test]
    async fn test_redirect_followed_hop_strips_credentials_unaffected_by_allow_cleartext() {
        let (hop_base, hop_captured, _hop_handle) = spawn_200_responder_capturing_headers().await;
        let hop_port = responder_port(&hop_base);
        let (entry_base, _entry_handle) =
            spawn_302_responder(format!("http://127.0.0.1:{hop_port}/hop")).await;
        let entry_port = responder_port(&entry_base);

        let cache = PinnedClientCache::new(PINNED_CLIENT_TTL, PINNED_CLIENT_MAX_ENTRIES);
        let shared = build_client(&HttpConfig::default(), None).expect("client must build"); // allow-unwrap(test)
        let endpoint_config = HttpEndpointConfig::from_uri(
            "http://localhost/?allowInternal=true&allowCleartext=true",
        )
        .expect("endpoint config parses");

        let headers: Vec<(reqwest::header::HeaderName, reqwest::header::HeaderValue)> = [
            ("authorization", "Bearer hop-secret"),
            ("cookie", "session=hop-secret"),
            ("x-api-key", "hop-secret"),
        ]
        .into_iter()
        .map(|(name, value)| {
            (
                reqwest::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                reqwest::header::HeaderValue::from_str(value).unwrap(),
            )
        })
        .collect();

        let response = send_with_ssrf_safe_redirects(
            &shared,
            &shared,
            &cache,
            &HttpConfig::default(),
            &endpoint_config,
            reqwest::Method::GET,
            &format!("http://localhost:{entry_port}/start"),
            headers,
            None,
            3,
            None,
        )
        .await
        .expect("redirect-following request succeeds");
        assert_eq!(response.status(), 200);

        let captured = hop_captured.lock().unwrap();
        assert!(
            !captured.is_empty(),
            "the hop responder must have seen the request"
        );
        for (name, _) in captured.iter() {
            let lower = name.to_ascii_lowercase();
            assert!(
                lower != "authorization" && lower != "cookie" && lower != "x-api-key",
                "credential header '{name}' must be stripped at the cross-origin hop"
            );
        }
    }

    fn loopback_addr(port: u16) -> std::net::SocketAddr {
        format!("127.0.0.1:{port}")
            .parse()
            .expect("loopback socket address parses")
    }

    /// Shared wiring for redirect-hop policy tests: a 302 entry responder, a
    /// 200 hop responder, a pinned-client cache, a shared client, the parsed
    /// endpoint config, and a resolver spy preloaded with `127.0.0.1:hop_port`.
    struct RedirectHarness {
        cache: PinnedClientCache,
        shared: reqwest::Client,
        endpoint_config: HttpEndpointConfig,
        spy: std::sync::Arc<ResolverSpy>,
        entry_port: u16,
    }

    impl RedirectHarness {
        /// `make_location` receives the hop responder port so each test can
        /// spell its own redirect target host.
        async fn new(endpoint_uri: &str, make_location: impl FnOnce(u16) -> String) -> Self {
            let (hop_base, _hop_handle) = self::spawn_200_responder().await;
            let hop_port = self::responder_port(&hop_base);
            let (entry_base, _entry_handle) =
                self::spawn_302_responder(make_location(hop_port)).await;
            let entry_port = self::responder_port(&entry_base);

            let cache = PinnedClientCache::new(PINNED_CLIENT_TTL, PINNED_CLIENT_MAX_ENTRIES);
            let shared =
                super::build_client(&HttpConfig::default(), None).expect("client must build");
            let endpoint_config =
                HttpEndpointConfig::from_uri(endpoint_uri).expect("endpoint config parses");
            let spy = std::sync::Arc::new(ResolverSpy {
                calls: std::sync::atomic::AtomicUsize::new(0),
                addrs: vec![self::loopback_addr(hop_port)],
            });
            Self {
                cache,
                shared,
                endpoint_config,
                spy,
                entry_port,
            }
        }

        async fn send(
            &self,
            initial_client: &reqwest::Client,
            initial_url: &str,
        ) -> Result<reqwest::Response, CamelError> {
            super::RESOLVER_SPY
                .scope(self.spy.clone(), async {
                    super::send_with_ssrf_safe_redirects(
                        initial_client,
                        &self.shared,
                        &self.cache,
                        &HttpConfig::default(),
                        &self.endpoint_config,
                        reqwest::Method::GET,
                        initial_url,
                        vec![],
                        None,
                        3,
                        None,
                    )
                    .await
                })
                .await
        }

        fn resolver_calls(&self) -> usize {
            self.spy.calls.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[tokio::test]
    async fn blocked_redirect_host_rejected_before_dns() {
        let harness = self::RedirectHarness::new(
            "http://127.0.0.1/?allowInternal=true&blockedHosts=blocked.local",
            |hop_port| format!("http://blocked.local:{hop_port}/hop"),
        )
        .await;

        let result = harness
            .send(
                &harness.shared,
                &format!("http://127.0.0.1:{}/start", harness.entry_port),
            )
            .await;

        match result {
            Err(CamelError::ProcessorError(m)) => {
                assert_eq!(m, "Host 'blocked.local' is blocked");
            }
            other => panic!("expected ProcessorError, got: {other:?}"),
        }
        assert_eq!(
            harness.resolver_calls(),
            0,
            "blocked redirect host must be rejected before DNS"
        );
    }

    #[tokio::test]
    async fn blocked_redirect_subdomain_rejected_before_dns() {
        let harness = self::RedirectHarness::new(
            "http://127.0.0.1/?allowInternal=true&blockedHosts=blocked.local",
            |hop_port| format!("http://api.blocked.local:{hop_port}/hop"),
        )
        .await;

        let result = harness
            .send(
                &harness.shared,
                &format!("http://127.0.0.1:{}/start", harness.entry_port),
            )
            .await;

        match result {
            Err(CamelError::ProcessorError(m)) => {
                assert_eq!(m, "Host 'api.blocked.local' is blocked");
            }
            other => panic!("expected ProcessorError, got: {other:?}"),
        }
        assert_eq!(
            harness.resolver_calls(),
            0,
            "blocked redirect subdomain must be rejected before DNS"
        );
    }

    #[tokio::test]
    async fn allowed_redirect_still_followed_with_blocklist() {
        let harness = self::RedirectHarness::new(
            "http://entry.example/?allowInternal=true&blockedHosts=127.0.0.1",
            |hop_port| format!("http://allowed.example:{hop_port}/hop"),
        )
        .await;
        let initial_addrs = [self::loopback_addr(harness.entry_port)];
        let initial_client = super::build_client(
            &HttpConfig::default(),
            Some(("entry.example", &initial_addrs)),
        )
        .expect("pinned initial client must build");
        assert!(
            super::validate_url_for_ssrf(
                &format!("http://entry.example:{}/start", harness.entry_port),
                &harness.endpoint_config
            )
            .is_ok(),
            "initial host must be allowed"
        );

        let result = harness
            .send(
                &initial_client,
                &format!("http://entry.example:{}/start", harness.entry_port),
            )
            .await;

        let response = result.expect("allowed redirect must still be followed");
        assert_eq!(response.status(), 200);
        assert_eq!(
            harness.resolver_calls(),
            1,
            "only the allowed hop lookup may consult the resolver"
        );
    }

    #[tokio::test]
    async fn fence_error_precedes_blocklist_for_dual_denied_host() {
        let harness = self::RedirectHarness::new(
            "http://127.0.0.1/?allowInternal=true&allowedUriHosts=localhost&blockedHosts=evil.example",
            |hop_port| format!("http://x.evil.example:{hop_port}/hop"),
        )
        .await;

        let result = harness
            .send(
                &harness.shared,
                &format!("http://127.0.0.1:{}/start", harness.entry_port),
            )
            .await;

        let err = result.expect_err("dual-denied host must be rejected");
        assert!(
            err.to_string().contains("allowedUriHosts"),
            "fence error must precede blocklist error, got: {err}"
        );
        assert_eq!(
            harness.resolver_calls(),
            0,
            "fence rejection must short-circuit before DNS"
        );
    }

    #[tokio::test]
    async fn fence_admitted_blocked_host_rejected_before_dns() {
        let harness = self::RedirectHarness::new(
            "http://127.0.0.1/?allowInternal=true&allowedUriHosts=blocked.local&blockedHosts=blocked.local",
            |hop_port| format!("http://blocked.local:{hop_port}/hop"),
        )
        .await;

        let result = harness
            .send(
                &harness.shared,
                &format!("http://127.0.0.1:{}/start", harness.entry_port),
            )
            .await;

        match result {
            Err(CamelError::ProcessorError(m)) => {
                assert_eq!(m, "Host 'blocked.local' is blocked");
            }
            other => panic!("expected ProcessorError, got: {other:?}"),
        }
        assert_eq!(
            harness.resolver_calls(),
            0,
            "fence-admitted blocked host must still be rejected before DNS"
        );
    }

    /// Hop-level blocking also covers a trailing-dot blocked hostname and an
    /// exact IP-literal blocklist entry, both before DNS.
    #[tokio::test]
    async fn blocked_redirect_ip_literal_and_trailing_dot_rejected_before_dns() {
        let trailing_dot = self::RedirectHarness::new(
            "http://127.0.0.1/?allowInternal=true&blockedHosts=blocked.local,10.0.0.5",
            |hop_port| format!("http://blocked.local.:{hop_port}/hop"),
        )
        .await;

        let result = trailing_dot
            .send(
                &trailing_dot.shared,
                &format!("http://127.0.0.1:{}/start", trailing_dot.entry_port),
            )
            .await;

        match result {
            Err(CamelError::ProcessorError(m)) => {
                assert_eq!(m, "Host 'blocked.local.' is blocked");
            }
            other => panic!("expected ProcessorError, got: {other:?}"),
        }
        assert_eq!(
            trailing_dot.resolver_calls(),
            0,
            "trailing-dot blocked redirect host must be rejected before DNS"
        );

        let ip_literal = self::RedirectHarness::new(
            "http://127.0.0.1/?allowInternal=true&blockedHosts=blocked.local,10.0.0.5",
            |hop_port| format!("http://10.0.0.5:{hop_port}/hop"),
        )
        .await;

        let result = ip_literal
            .send(
                &ip_literal.shared,
                &format!("http://127.0.0.1:{}/start", ip_literal.entry_port),
            )
            .await;

        match result {
            Err(CamelError::ProcessorError(m)) => {
                assert_eq!(m, "Host '10.0.0.5' is blocked");
            }
            other => panic!("expected ProcessorError, got: {other:?}"),
        }
        assert_eq!(
            ip_literal.resolver_calls(),
            0,
            "blocked IP-literal redirect host must be rejected before DNS"
        );
    }

    #[tokio::test]
    async fn blocked_redirect_ipv6_literal_rejected_before_dns() {
        for entry in ["[::1]", "::1"] {
            let mut harness = self::RedirectHarness::new(
                "http://127.0.0.1/?allowInternal=true&followRedirects=true",
                |hop_port| format!("http://[::1]:{hop_port}/hop"),
            )
            .await;
            harness.endpoint_config.blocked_hosts = vec![entry.to_string()];

            let result = harness
                .send(
                    &harness.shared,
                    &format!("http://127.0.0.1:{}/start", harness.entry_port),
                )
                .await;

            match result {
                Err(CamelError::ProcessorError(m)) => {
                    assert_eq!(m, "Host '[::1]' is blocked", "entry: {entry}");
                }
                other => panic!("expected ProcessorError for entry {entry}, got: {other:?}"),
            }
            assert_eq!(
                harness.resolver_calls(),
                0,
                "blocked IPv6 redirect host must be rejected before DNS (entry {entry})"
            );
        }
    }

    #[tokio::test]
    async fn blocked_redirect_ipv4_mapped_ipv6_literal_rejected_before_dns() {
        for entry in ["[::ffff:127.0.0.1]", "::ffff:127.0.0.1"] {
            let mut harness = self::RedirectHarness::new(
                "http://entry.example/?allowInternal=true&followRedirects=true",
                |hop_port| format!("http://[::ffff:127.0.0.1]:{hop_port}/hop"),
            )
            .await;
            harness.endpoint_config.blocked_hosts = vec![entry.to_string()];
            let initial_addrs = [self::loopback_addr(harness.entry_port)];
            let initial_client = super::build_client(
                &HttpConfig::default(),
                Some(("entry.example", &initial_addrs)),
            )
            .expect("pinned initial client must build");
            assert!(
                super::validate_url_for_ssrf(
                    &format!("http://entry.example:{}/start", harness.entry_port),
                    &harness.endpoint_config
                )
                .is_ok(),
                "initial host must be admitted (entry {entry})"
            );

            let result = harness
                .send(
                    &initial_client,
                    &format!("http://entry.example:{}/start", harness.entry_port),
                )
                .await;

            match result {
                Err(CamelError::ProcessorError(m)) => {
                    assert_eq!(m, "Host '[::ffff:7f00:1]' is blocked", "entry: {entry}");
                }
                other => panic!("expected ProcessorError for entry {entry}, got: {other:?}"),
            }
            assert_eq!(
                harness.resolver_calls(),
                0,
                "blocked IPv4-mapped redirect host must be rejected before DNS (entry {entry})"
            );
        }
    }
}
