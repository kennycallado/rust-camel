//! Published GitHub release probe for declared bridge versions.

use super::registry::{Bridge, Registry};

/// One failed release check, naming the bridge tag and the exact URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseFinding {
    pub tag: String,
    pub url: String,
    pub detail: String,
}

/// One published release that carries every expected asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasePass {
    pub tag: String,
    pub assets: usize,
}

/// Release tag for `version` of `bridge`.
pub fn release_tag(bridge: Bridge, version: &str) -> String {
    format!("{}-bridge-v{}", bridge.key(), version)
}

/// GitHub release API URL for `tag`.
pub fn release_api_url(tag: &str) -> String {
    format!("https://api.github.com/repos/kennycallado/rust-camel/releases/tags/{tag}")
}

/// GitHub release download base URL for `tag`.
pub fn release_download_base(tag: &str) -> String {
    format!("https://github.com/kennycallado/rust-camel/releases/download/{tag}")
}

/// Pick the first non-empty GitHub API token: `gh` before `github`.
#[must_use]
pub fn select_token<'a>(gh: Option<&'a str>, github: Option<&'a str>) -> Option<&'a str> {
    gh.filter(|value| !value.is_empty())
        .or_else(|| github.filter(|value| !value.is_empty()))
}

/// Read the GitHub API token from `GH_TOKEN`, then `GITHUB_TOKEN`.
#[must_use]
pub fn token_from_env() -> Option<String> {
    let gh = std::env::var("GH_TOKEN").ok();
    let github = std::env::var("GITHUB_TOKEN").ok();
    select_token(gh.as_deref(), github.as_deref()).map(str::to_string)
}

/// Bearer `Authorization` header for an API request, or `None` without a token.
#[must_use]
pub fn api_auth_header(token: Option<&str>) -> Option<(&'static str, String)> {
    let value = token.filter(|t| !t.is_empty())?;
    Some(("Authorization", format!("Bearer {value}")))
}

/// Auth header only for the exact GitHub API host - never for asset downloads.
#[must_use]
pub fn auth_header_for_url(url: &str, token: Option<&str>) -> Option<(&'static str, String)> {
    if url.starts_with("https://api.github.com/") {
        api_auth_header(token)
    } else {
        None
    }
}

/// Assets every bridge release matrix publishes.
pub fn expected_assets(bridge: Bridge, version: &str) -> Vec<String> {
    let b = bridge.key();
    vec![
        format!("{b}-bridge-{version}-linux-musl-x86_64.tar.gz"),
        format!("{b}-bridge-{version}-macos-aarch64.tar.gz"),
        format!("{b}-bridge-{version}-windows-x86_64.zip"),
        format!("{b}-bridge-{version}-SHA256SUMS"),
    ]
}

#[derive(serde::Deserialize)]
struct ReleasePayload {
    draft: bool,
    assets: Vec<ReleaseAsset>,
}

#[derive(serde::Deserialize)]
struct ReleaseAsset {
    name: String,
}

/// Classify one release API response. Fails closed on every non-pass outcome.
pub fn classify_response(
    bridge: Bridge,
    version: &str,
    status: u16,
    body: Option<&str>,
) -> Result<ReleasePass, Vec<ReleaseFinding>> {
    let tag = release_tag(bridge, version);
    let api = release_api_url(&tag);

    match status {
        200 => {
            let Some(body) = body else {
                return Err(vec![ReleaseFinding {
                    tag,
                    url: api.clone(),
                    detail: format!(
                        "invalid JSON from {api}: empty response body - failing closed"
                    ),
                }]);
            };

            let payload = match serde_json::from_str::<ReleasePayload>(body) {
                Ok(payload) => payload,
                Err(e) => {
                    return Err(vec![ReleaseFinding {
                        tag,
                        url: api.clone(),
                        detail: format!("invalid JSON from {api}: {e} - failing closed"),
                    }]);
                }
            };

            let mut findings = Vec::new();
            if payload.draft {
                findings.push(ReleaseFinding {
                    tag: tag.clone(),
                    url: api.clone(),
                    detail: format!(
                        "release {tag} is a draft - publish it before declaring the bump complete"
                    ),
                });
            }

            let expected = expected_assets(bridge, version);
            let available: Vec<&str> = payload
                .assets
                .iter()
                .map(|asset| asset.name.as_str())
                .collect();
            let missing: Vec<&str> = expected
                .iter()
                .map(String::as_str)
                .filter(|name| !available.contains(name))
                .collect();
            for name in missing {
                findings.push(ReleaseFinding {
                    tag: tag.clone(),
                    url: release_download_base(&tag),
                    detail: format!(
                        "release {tag} is missing asset {name} - downloads: {}",
                        release_download_base(&tag)
                    ),
                });
            }

            if findings.is_empty() {
                Ok(ReleasePass {
                    tag,
                    assets: expected.len(),
                })
            } else {
                Err(findings)
            }
        }
        404 => Err(vec![ReleaseFinding {
            tag: tag.clone(),
            url: api,
            detail: format!(
                "release {tag} not found - publish the release or fix bridges/versions.toml"
            ),
        }]),
        401 | 403 | 429 => Err(vec![ReleaseFinding {
            tag: tag.clone(),
            url: api.clone(),
            detail: format!(
                "release {tag}: GitHub API returned {status} (rate limited or unauthorised) at {api} - failing closed; set GH_TOKEN or GITHUB_TOKEN for this step to raise the anonymous API quota"
            ),
        }]),
        _ => Err(vec![ReleaseFinding {
            tag: tag.clone(),
            url: api.clone(),
            detail: format!(
                "release {tag}: unexpected HTTP status {status} at {api} - failing closed"
            ),
        }]),
    }
}

/// Fail-closed finding for a transport error or timeout.
pub fn classify_transport_error(tag: &str, error: &str) -> ReleaseFinding {
    ReleaseFinding {
        tag: tag.to_string(),
        url: release_api_url(tag),
        detail: format!(
            "release {tag}: transport error {error} at {} - failing closed",
            release_api_url(tag)
        ),
    }
}

/// Probe every registry bridge release. Never short-circuits across bridges.
pub fn check_releases(registry: &Registry) -> (Vec<ReleasePass>, Vec<ReleaseFinding>) {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(20)))
        .build()
        .new_agent();

    let mut passes = Vec::new();
    let mut findings = Vec::new();
    let token = token_from_env();

    for bridge in [Bridge::Cxf, Bridge::Jms, Bridge::Xml] {
        let version = registry.version(bridge);
        let tag = release_tag(bridge, version);
        let url = release_api_url(&tag);

        let mut request = agent.get(&url);
        if let Some((name, value)) = auth_header_for_url(&url, token.as_deref()) {
            request = request.header(name, &value);
        }

        match request.call() {
            Ok(mut response) => {
                let status = response.status().as_u16();
                match response.body_mut().read_to_string() {
                    Ok(body) => match classify_response(bridge, version, status, Some(&body)) {
                        Ok(pass) => passes.push(pass),
                        Err(mut release_findings) => findings.append(&mut release_findings),
                    },
                    Err(e) => findings.push(classify_transport_error(&tag, &e.to_string())),
                }
            }
            Err(ureq::Error::StatusCode(code)) => {
                match classify_response(bridge, version, code, None) {
                    Ok(pass) => passes.push(pass),
                    Err(mut release_findings) => findings.append(&mut release_findings),
                }
            }
            Err(e) => findings.push(classify_transport_error(&tag, &e.to_string())),
        }
    }

    (passes, findings)
}

#[cfg(test)]
mod tests {
    use super::*;

    const JMS_ASSETS: [&str; 4] = [
        "jms-bridge-0.8.8-linux-musl-x86_64.tar.gz",
        "jms-bridge-0.8.8-macos-aarch64.tar.gz",
        "jms-bridge-0.8.8-windows-x86_64.zip",
        "jms-bridge-0.8.8-SHA256SUMS",
    ];

    const PASS_BODY: &str = r#"{"draft":false,"assets":[{"name":"jms-bridge-0.8.8-linux-musl-x86_64.tar.gz"},{"name":"jms-bridge-0.8.8-macos-aarch64.tar.gz"},{"name":"jms-bridge-0.8.8-windows-x86_64.zip"},{"name":"jms-bridge-0.8.8-SHA256SUMS"}]}"#;

    fn body_with(assets: &[&str], draft: bool) -> String {
        let entries: Vec<String> = assets
            .iter()
            .map(|name| format!(r#"{{"name":"{name}"}}"#))
            .collect();
        format!(r#"{{"draft":{draft},"assets":[{}]}}"#, entries.join(","))
    }

    #[test]
    fn release_tag_formats_bridge_and_version() {
        assert_eq!(release_tag(Bridge::Jms, "0.9.1"), "jms-bridge-v0.9.1");
        assert_eq!(release_tag(Bridge::Xml, "0.8.4"), "xml-bridge-v0.8.4");
    }

    #[test]
    fn release_api_url_is_exact() {
        assert_eq!(
            release_api_url("jms-bridge-v0.9.1"),
            "https://api.github.com/repos/kennycallado/rust-camel/releases/tags/jms-bridge-v0.9.1"
        );
    }

    #[test]
    fn release_download_base_is_exact() {
        assert_eq!(
            release_download_base("jms-bridge-v0.8.8"),
            "https://github.com/kennycallado/rust-camel/releases/download/jms-bridge-v0.8.8"
        );
    }

    #[test]
    fn expected_assets_lists_three_platforms_and_sums() {
        for bridge in [Bridge::Cxf, Bridge::Jms, Bridge::Xml] {
            let b = bridge.key();
            let assets = expected_assets(bridge, "0.8.8");
            assert_eq!(assets.len(), 4);
            assert_eq!(
                assets,
                vec![
                    format!("{b}-bridge-0.8.8-linux-musl-x86_64.tar.gz"),
                    format!("{b}-bridge-0.8.8-macos-aarch64.tar.gz"),
                    format!("{b}-bridge-0.8.8-windows-x86_64.zip"),
                    format!("{b}-bridge-0.8.8-SHA256SUMS"),
                ]
            );
        }
    }

    #[test]
    fn classify_published_release_passes() {
        let pass = classify_response(Bridge::Jms, "0.8.8", 200, Some(PASS_BODY))
            .expect("published release passes");

        assert_eq!(
            pass,
            ReleasePass {
                tag: "jms-bridge-v0.8.8".to_string(),
                assets: 4,
            }
        );
    }

    #[test]
    fn classify_draft_release_fails() {
        let body = PASS_BODY.replace(r#""draft":false"#, r#""draft":true"#);

        let findings =
            classify_response(Bridge::Jms, "0.8.8", 200, Some(&body)).expect_err("draft fails");

        assert_eq!(findings.len(), 1);
        assert!(findings[0].detail.contains("is a draft"));
        assert_eq!(findings[0].url, release_api_url("jms-bridge-v0.8.8"));
    }

    #[test]
    fn classify_missing_windows_asset_fails() {
        let assets = [JMS_ASSETS[0], JMS_ASSETS[1], JMS_ASSETS[3]];
        let body = body_with(&assets, false);

        let findings = classify_response(Bridge::Jms, "0.8.8", 200, Some(&body))
            .expect_err("missing asset fails");

        assert_eq!(findings.len(), 1);
        assert!(findings[0].detail.contains("windows-x86_64.zip"));
        assert!(
            findings[0]
                .detail
                .contains(&release_download_base("jms-bridge-v0.8.8"))
        );
        assert_eq!(findings[0].url, release_download_base("jms-bridge-v0.8.8"));
    }

    #[test]
    fn classify_missing_checksums_fails() {
        let assets = [JMS_ASSETS[0], JMS_ASSETS[1], JMS_ASSETS[2]];
        let body = body_with(&assets, false);

        let findings = classify_response(Bridge::Jms, "0.8.8", 200, Some(&body))
            .expect_err("missing checksums fail");

        assert_eq!(findings.len(), 1);
        assert!(findings[0].detail.contains("SHA256SUMS"));
    }

    #[test]
    fn classify_each_missing_asset_is_a_separate_finding() {
        let assets = [JMS_ASSETS[0], JMS_ASSETS[1]];
        let body = body_with(&assets, false);

        let findings = classify_response(Bridge::Jms, "0.8.8", 200, Some(&body))
            .expect_err("every missing asset is a finding");

        assert_eq!(findings.len(), 2);
        assert!(
            findings
                .iter()
                .any(|finding| finding.detail.contains("windows-x86_64.zip"))
        );
        assert!(
            findings
                .iter()
                .any(|finding| finding.detail.contains("SHA256SUMS"))
        );
        let download_base = release_download_base("jms-bridge-v0.8.8");
        assert!(findings.iter().all(|finding| finding.url == download_base));
    }

    #[test]
    fn classify_404_names_api_url() {
        let findings =
            classify_response(Bridge::Jms, "0.9.1", 404, None).expect_err("missing release fails");

        assert_eq!(findings.len(), 1);
        assert!(findings[0].detail.contains("not found"));
        assert_eq!(
            findings[0].url,
            "https://api.github.com/repos/kennycallado/rust-camel/releases/tags/jms-bridge-v0.9.1"
        );
    }

    #[test]
    fn classify_non_404_status_fails_closed() {
        let findings = classify_response(Bridge::Jms, "0.8.8", 500, None)
            .expect_err("unexpected status fails closed");

        assert_eq!(findings.len(), 1);
        assert!(findings[0].detail.contains("500"));
        assert!(findings[0].detail.contains("failing closed"));
        assert_eq!(findings[0].url, release_api_url("jms-bridge-v0.8.8"));
    }

    #[test]
    fn classify_invalid_json_fails_closed() {
        let findings = classify_response(Bridge::Jms, "0.8.8", 200, Some("<html>gateway</html>"))
            .expect_err("invalid JSON fails closed");

        assert_eq!(findings.len(), 1);
        assert!(findings[0].detail.contains("invalid JSON"));
        assert!(findings[0].detail.contains("failing closed"));
    }

    #[test]
    fn classify_missing_body_fails_closed() {
        let findings = classify_response(Bridge::Jms, "0.8.8", 200, None)
            .expect_err("missing body fails closed");

        assert_eq!(findings.len(), 1);
        assert!(findings[0].detail.contains("invalid JSON"));
    }

    #[test]
    fn api_request_carries_bearer_when_token_env_is_set() {
        assert_eq!(
            select_token(Some("tok-a"), Some("tok-b")),
            Some("tok-a"),
            "GH_TOKEN takes precedence over GITHUB_TOKEN"
        );
        assert_eq!(
            api_auth_header(Some("tok-a")),
            Some(("Authorization", "Bearer tok-a".to_string())),
            "a present token becomes a Bearer Authorization header"
        );
        assert_eq!(
            select_token(Some(""), Some("tok-b")),
            Some("tok-b"),
            "an empty GH_TOKEN falls through to GITHUB_TOKEN"
        );
        assert_eq!(
            select_token(None, Some("tok-b")),
            Some("tok-b"),
            "an absent GH_TOKEN falls through to GITHUB_TOKEN"
        );
    }

    #[test]
    fn api_request_has_no_authorization_without_token() {
        assert_eq!(api_auth_header(None), None, "no token, no header");
        assert_eq!(api_auth_header(Some("")), None, "empty token, no header");
        assert_eq!(
            select_token(None, None),
            None,
            "no token in the environment"
        );
        assert_eq!(select_token(Some(""), None), None, "only an empty token");
        assert_eq!(
            select_token(Some(""), Some("")),
            None,
            "two empty tokens are still no token"
        );
    }

    #[test]
    fn asset_request_never_carries_the_token() {
        let token = Some("secret-token");
        for url in [
            "https://github.com/kennycallado/rust-camel/releases/download/jms-bridge-v0.9.1/jms-bridge-0.9.1-linux-musl-x86_64.tar.gz",
            "http://api.github.com/repos/kennycallado/rust-camel/releases/tags/jms-bridge-v0.9.1",
            "https://example.com/releases/tags/x",
            "https://api.github.com.evil.example/repos/x",
            "https://api.github.com@evil.example/repos/x",
        ] {
            assert_eq!(
                auth_header_for_url(url, token),
                None,
                "no auth header may be sent to {url}"
            );
        }

        assert_eq!(
            auth_header_for_url(
                "https://api.github.com/repos/kennycallado/rust-camel/releases/tags/jms-bridge-v0.9.1",
                token
            ),
            Some(("Authorization", "Bearer secret-token".to_string())),
            "the API host does carry the Bearer token"
        );
    }

    #[test]
    fn status_403_maps_to_named_rate_limit_finding() {
        let findings =
            classify_response(Bridge::Jms, "0.9.1", 403, None).expect_err("403 fails closed");

        assert_eq!(findings.len(), 1, "403 yields exactly one finding");
        let detail = findings[0].detail.as_str();
        assert!(detail.contains("rate limited or unauthorised"), "{detail}");
        assert!(detail.contains("403"), "{detail}");
        assert!(detail.contains("set GH_TOKEN"), "{detail}");
        assert!(detail.contains("failing closed"), "{detail}");
        assert_eq!(findings[0].url, release_api_url("jms-bridge-v0.9.1"));
    }

    #[test]
    fn status_401_and_429_use_the_same_named_finding() {
        for status in [401, 429] {
            let findings = classify_response(Bridge::Jms, "0.9.1", status, None)
                .expect_err("auth status fails closed");

            assert_eq!(findings.len(), 1, "status {status} yields one finding");
            let detail = findings[0].detail.as_str();
            assert!(
                detail.contains("rate limited or unauthorised"),
                "status {status}: {detail}"
            );
            assert!(detail.contains("set GH_TOKEN"), "status {status}: {detail}");
        }

        let findings = classify_response(Bridge::Jms, "0.8.8", 500, None)
            .expect_err("500 keeps the generic wording");
        assert!(
            findings[0].detail.contains("unexpected HTTP status 500"),
            "{}",
            findings[0].detail
        );
    }

    #[test]
    fn token_never_appears_in_finding_details() {
        const SENTINEL: &str = "ghs_sentinel_abc123";

        let draft = PASS_BODY.replace(r#""draft":false"#, r#""draft":true"#);
        let missing = body_with(&[JMS_ASSETS[0], JMS_ASSETS[1], JMS_ASSETS[2]], false);

        let paths = [
            classify_response(Bridge::Jms, "0.9.1", 401, None).expect_err("finding path"),
            classify_response(Bridge::Jms, "0.9.1", 403, None).expect_err("finding path"),
            classify_response(Bridge::Jms, "0.9.1", 429, None).expect_err("finding path"),
            classify_response(Bridge::Jms, "0.9.1", 404, None).expect_err("finding path"),
            classify_response(Bridge::Jms, "0.8.8", 500, None).expect_err("finding path"),
            classify_response(Bridge::Jms, "0.8.8", 200, Some("<html>gateway</html>"))
                .expect_err("finding path"),
            classify_response(Bridge::Jms, "0.8.8", 200, None).expect_err("finding path"),
            classify_response(Bridge::Jms, "0.8.8", 200, Some(&draft)).expect_err("finding path"),
            classify_response(Bridge::Jms, "0.8.8", 200, Some(&missing)).expect_err("finding path"),
            vec![classify_transport_error("jms-bridge-v0.8.8", "timed out")],
        ];

        for findings in paths {
            for finding in findings {
                assert!(
                    !finding.detail.contains(SENTINEL),
                    "finding detail must not echo the token: {}",
                    finding.detail
                );
            }
        }
    }

    #[test]
    fn classify_transport_error_fails_closed() {
        let finding = classify_transport_error("jms-bridge-v0.8.8", "timed out");

        assert!(finding.detail.contains("timed out"));
        assert!(finding.detail.contains("failing closed"));
        assert_eq!(finding.url, release_api_url("jms-bridge-v0.8.8"));
    }
}
