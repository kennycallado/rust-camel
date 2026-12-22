//! Shared HTTP status and transport error mapping for LLM providers.

use std::time::Duration;

use crate::error::{LlmError, TransportTimeoutPhase, sanitize_control_chars};

/// Maximum length for body-derived error details.
const MAX_BODY_ERROR_BYTES: usize = 200;

/// Truncate a response body for display, keeping it within
/// `MAX_BODY_ERROR_BYTES` at a UTF-8 boundary.
///
/// Control characters become `?` after the cut, so output length never
/// exceeds the pre-sanitization length.
pub(crate) fn truncate_body(body: &str) -> String {
    let truncated = if body.len() <= MAX_BODY_ERROR_BYTES {
        body.to_string()
    } else {
        let cut = body.floor_char_boundary(MAX_BODY_ERROR_BYTES);
        format!("{}...[truncated]", &body[..cut])
    };
    sanitize_control_chars(&truncated)
}

/// Render a reqwest transport error's display text with its attached URL
/// redacted, failing closed when the appended URL suffix cannot be located.
fn redacted_transport_text(display: &str, url: Option<&str>) -> String {
    let Some(url_str) = url else {
        return display.to_string();
    };
    let redacted = camel_api::redact::redact_url(url_str);
    let suffix = format!(" for url ({url_str})");
    match display.strip_suffix(&suffix) {
        Some(kind) => format!("{kind} for url ({redacted})"),
        None => format!("request to {redacted} failed"),
    }
}

/// Map a reqwest transport error onto the Camel taxonomy.
///
/// The reported duration must be the bound the transport actually enforced:
/// the transport must never report a configured duration it did not enforce
/// (rc-9pfby).
///
/// - connect timeout → [`LlmError::TransportTimeout`] with the connect bound.
/// - any other timeout with a per-request total → [`LlmError::Timeout`] with
///   that total (the decision path).
/// - any other timeout without a per-request total → [`LlmError::TransportTimeout`]
///   with the read-idle guard (the chat path).
/// - everything else → [`LlmError::Network`].
pub(crate) fn map_reqwest_error(
    err: &reqwest::Error,
    policy: crate::LlmHttpPolicy,
    request_total: Option<Duration>,
) -> LlmError {
    if err.is_timeout() && err.is_connect() {
        return LlmError::TransportTimeout {
            phase: TransportTimeoutPhase::Connect,
            after: policy.connect,
        };
    }
    if err.is_timeout() {
        if let Some(total) = request_total {
            return LlmError::Timeout(total);
        }
        debug_assert!(
            policy.read_idle.is_some() || request_total.is_some(),
            "no enforced idle guard and no request total: a reported timeout would be a lie"
        );
        let Some(after) = policy.read_idle else {
            // Unreachable in practice: decision callers pass `request_total`
            // (handled above) and chat callers set `read_idle`; the debug_assert
            // covers strays in debug/test builds. Release builds surface an
            // honest provider error instead of a fabricated duration (rc-9pfby).
            return LlmError::provider("transport timeout without an enforced bound");
        };
        return LlmError::TransportTimeout {
            phase: TransportTimeoutPhase::Idle,
            after,
        };
    }
    LlmError::Network(redacted_transport_text(
        &err.to_string(),
        err.url().map(|u| u.as_str()),
    ))
}

pub(crate) fn map_status(
    status: u16,
    body: &str,
    model: Option<&str>,
    retry_after: Option<Duration>,
) -> LlmError {
    match status {
        401 | 403 => LlmError::AuthFailed {
            detail: truncate_body(body),
        },
        404 => LlmError::ModelNotFound(
            model
                .map(str::to_string)
                .unwrap_or_else(|| truncate_body(body)),
        ),
        400 | 422 => LlmError::InvalidRequest(truncate_body(body)),
        429 if is_insufficient_quota(status, body) => LlmError::QuotaExceeded {
            detail: truncate_body(body),
        },
        429 => LlmError::RateLimit { retry_after },
        s if (500..=599).contains(&s) => {
            LlmError::ProviderUnavailable(truncate_body(&format!("HTTP {s}: {body}")))
        }
        _ => LlmError::provider(format!("HTTP {status}: {}", truncate_body(body))),
    }
}

/// Detect an OpenAI-style billing quota exhaustion response.
pub(crate) fn is_insufficient_quota(status: u16, body: &str) -> bool {
    if status != 429 {
        return false;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return false;
    };
    let Some(error) = value.get("error") else {
        return false;
    };

    error.get("code").and_then(|v| v.as_str()) == Some("insufficient_quota")
        || error.get("type").and_then(|v| v.as_str()) == Some("insufficient_quota")
}

/// Parse a delta-seconds `Retry-After` header; HTTP-date forms are rejected.
pub(crate) fn parse_retry_after(value: Option<&str>) -> Option<Duration> {
    let raw = value?.trim();
    if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u64>().ok().map(Duration::from_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A refused connection: `is_connect()` true, `is_timeout()` false.
    async fn connect_error() -> reqwest::Error {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        drop(listener);

        reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(500))
            .build()
            .expect("client")
            .get(format!("http://{addr}/"))
            .send()
            .await
            .expect_err("connect must fail")
    }

    /// A connect timeout against the TEST-NET-1 blackhole, or `None` when the
    /// sandbox answers the blackhole with an immediate unreachable/refused
    /// error instead of a timeout.
    async fn connect_timeout_error() -> Option<reqwest::Error> {
        let connect = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_millis(1))
            .build()
            .expect("client")
            .get("http://192.0.2.1/")
            .send()
            .await
            .expect_err("connect timeout must fail");
        if connect.is_connect() && connect.is_timeout() {
            Some(connect)
        } else {
            None
        }
    }

    /// A read timeout: the peer accepts and never responds.
    async fn timeout_error() -> reqwest::Error {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            let (_socket, _) = listener.accept().await.expect("accept");
            tokio::time::sleep(Duration::from_secs(5)).await;
        });

        let err = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(50))
            .build()
            .expect("client")
            .get(format!("http://{addr}/"))
            .send()
            .await
            .expect_err("timeout must fail");

        server.abort();
        err
    }

    #[test]
    fn truncate_body_replaces_control_chars_short_body() {
        let body = "line1\nline2\r\tX\0Y\u{1b}Z";
        let out = truncate_body(body);
        for forbidden in ['\n', '\r', '\t', '\0', '\u{1b}'] {
            assert!(
                !out.contains(forbidden),
                "control char {forbidden:?} survived: {out:?}"
            );
        }
        assert_eq!(out, "line1?line2??X?Y?Z");
    }

    #[test]
    fn truncate_body_replaces_control_chars_long_body() {
        let body = "x\n".repeat(150);
        assert_eq!(body.len(), 300);
        let out = truncate_body(&body);
        assert!(
            !out.chars().any(char::is_control),
            "control char survived: {out:?}"
        );
        assert!(
            out.ends_with("...[truncated]"),
            "long body must carry truncation suffix: {out:?}"
        );
        assert!(
            out.len() <= 200 + "...[truncated]".len(),
            "output too long: {} bytes",
            out.len()
        );
    }

    #[test]
    fn truncate_body_multibyte_boundary_pins_sanitize_after_order() {
        let body = format!("\u{85}{}éZ", "a".repeat(197));
        assert_eq!(body.len(), 202);
        let out = truncate_body(&body);
        assert_eq!(out, format!("?{}...[truncated]", "a".repeat(197)));
        assert!(!out.contains('é'), "cut must drop é: {out:?}");
        assert!(!out.contains('Z'), "cut must drop Z: {out:?}");
    }

    #[test]
    fn map_status_fallback_arm_sanitizes_body() {
        // (a) short body: sanitized, no raw newline.
        let LlmError::Provider(text) = map_status(418, "boom\nbang", None, None) else {
            panic!("expected Provider for fallback status 418");
        };
        assert_eq!(text, "HTTP 418: boom?bang");
        assert!(!text.contains('\n'), "newline survived: {text:?}");

        // (b) long body: bounded and control-free.
        let large = "x\n".repeat(150);
        assert_eq!(large.len(), 300);
        let LlmError::Provider(text) = map_status(418, &large, None, None) else {
            panic!("expected Provider for fallback status 418");
        };
        assert!(
            !text.chars().any(char::is_control),
            "control char survived: {text:?}"
        );
        assert!(
            text.len() <= 200 + "...[truncated]".len(),
            "output too long: {} bytes",
            text.len()
        );
    }

    #[test]
    fn map_status_control_chars_sanitized_per_variant() {
        let body = "auth failed\r\nsecond\tline\0esc\u{1b}end";
        let assert_clean = |label: &str, text: &str| {
            for forbidden in ['\n', '\r', '\t', '\0', '\u{1b}'] {
                assert!(
                    !text.contains(forbidden),
                    "{label}: control char {forbidden:?} survived: {text:?}"
                );
            }
            assert!(
                text.contains('?'),
                "{label}: sanitized marker missing: {text:?}"
            );
        };

        let mapped = map_status(401, body, None, None);
        let LlmError::AuthFailed { detail } = mapped else {
            panic!("expected AuthFailed for 401, got {mapped:?}");
        };
        assert_clean("401 AuthFailed", &detail);

        let mapped = map_status(400, body, None, None);
        let LlmError::InvalidRequest(text) = mapped else {
            panic!("expected InvalidRequest for 400, got {mapped:?}");
        };
        assert_clean("400 InvalidRequest", &text);

        let mapped = map_status(404, body, None, None);
        let LlmError::ModelNotFound(text) = mapped else {
            panic!("expected ModelNotFound for 404 without model, got {mapped:?}");
        };
        assert_clean("404 ModelNotFound", &text);

        let mapped = map_status(503, body, None, None);
        let LlmError::ProviderUnavailable(text) = mapped else {
            panic!("expected ProviderUnavailable for 503, got {mapped:?}");
        };
        assert_clean("503 ProviderUnavailable", &text);
        assert!(
            text.starts_with("HTTP 503: "),
            "503 detail must keep status prefix: {text:?}"
        );
    }

    #[test]
    fn is_insufficient_quota_reads_raw_body_beyond_display_cut() {
        let filler = "a".repeat(220);
        let raw = format!(
            "{{\n\t\"filler\": \"{filler}\",\n\t\"error\": {{\"code\": \"insufficient_quota\"}}\n}}"
        );
        assert!(
            raw.len() > 200,
            "fixture must exceed the 200-byte display cap: {} bytes",
            raw.len()
        );
        let marker_pos = raw
            .find("insufficient_quota")
            .expect("fixture must carry the quota marker");
        assert!(
            marker_pos >= 200,
            "quota marker must sit beyond byte 200, at {marker_pos}"
        );

        assert!(
            is_insufficient_quota(429, &raw),
            "raw body parse must see the quota marker beyond the display cut"
        );

        let mapped = map_status(429, &raw, None, None);
        let LlmError::QuotaExceeded { detail } = mapped else {
            panic!("expected QuotaExceeded for 429 quota body, got {mapped:?}");
        };
        assert!(
            !detail.chars().any(char::is_control),
            "detail contains a control character: {detail:?}"
        );
        assert!(
            detail.ends_with("...[truncated]"),
            "detail must carry truncation suffix: {detail:?}"
        );
        assert!(
            !detail.contains("insufficient_quota"),
            "display detail must stop before the marker beyond the cut: {detail:?}"
        );
    }

    #[tokio::test]
    async fn map_reqwest_error_routes_by_layer() {
        // Connection refused → Network (unchanged arm).
        let refused = connect_error().await;
        assert!(refused.is_connect(), "fixture must be a connect error");
        assert!(
            !refused.is_timeout(),
            "a refused connect must not be a timeout"
        );
        assert!(
            matches!(
                map_reqwest_error(&refused, crate::LlmHttpPolicy::chat(), None),
                LlmError::Network(_)
            ),
            "refused connect must map to Network"
        );

        // Connect timeout → TransportTimeout::Connect with the 10s bound.
        match connect_timeout_error().await {
            Some(connect) => {
                assert!(
                    matches!(
                        map_reqwest_error(&connect, crate::LlmHttpPolicy::chat(), None),
                        LlmError::TransportTimeout {
                            phase: TransportTimeoutPhase::Connect,
                            after,
                        } if after == Duration::from_secs(10)
                    ),
                    "connect timeout must carry the connect bound"
                );
            }
            None => {
                // Environment-dependent: some sandboxes answer the blackhole
                // with an immediate unreachable/refused error instead of a
                // timeout. Keep the refused→Network assertion above; do not
                // fake the branch.
                eprintln!("connect-timeout-not-constructible-in-env");
            }
        }

        let idle = timeout_error().await;
        assert!(idle.is_timeout(), "fixture must be a timeout");
        assert!(!idle.is_connect(), "fixture must not be a connect error");

        // Timeout with a per-request total (decision path) → Timeout(total).
        assert!(
            matches!(
                map_reqwest_error(
                    &idle,
                    crate::LlmHttpPolicy::chat(),
                    Some(Duration::from_secs(90))
                ),
                LlmError::Timeout(total) if total == Duration::from_secs(90)
            ),
            "a per-request total must map to Timeout(total)"
        );

        // Timeout without a per-request total (chat path) → Idle guard.
        assert!(
            matches!(
                map_reqwest_error(&idle, crate::LlmHttpPolicy::chat(), None),
                LlmError::TransportTimeout {
                    phase: TransportTimeoutPhase::Idle,
                    after,
                } if after == Duration::from_secs(600)
            ),
            "chat transport timeout must carry the 600s read-idle guard"
        );
    }

    /// Decision-path mapping rows: connect timeout reports the 10s connect
    /// bound (one-row llm-decisions delta), and the per-request total keeps
    /// `Timeout(configured)` (unchanged row).
    #[tokio::test]
    async fn decision_mapping_rows() {
        let configured = Duration::from_secs(90);

        // Connect timeout → TransportTimeout::Connect { after: 10s }.
        match connect_timeout_error().await {
            Some(connect) => {
                let mapped =
                    map_reqwest_error(&connect, crate::LlmHttpPolicy::decision(), Some(configured));
                assert!(
                    matches!(
                        mapped,
                        LlmError::TransportTimeout {
                            phase: TransportTimeoutPhase::Connect,
                            after,
                        } if after == Duration::from_secs(10)
                    ),
                    "decision connect timeout must carry the 10s connect bound, got {mapped:?}"
                );
                let display = mapped.to_string();
                assert!(
                    display.contains("timeout"),
                    "connect display must mention timeout: {display}"
                );
                assert!(
                    display.contains("10s"),
                    "connect display must report the 10s bound, not the configured \
                     per-request total: {display}"
                );
            }
            None => {
                // Environment-dependent: some sandboxes answer the blackhole
                // with an immediate unreachable/refused error instead of a
                // timeout. Do not fake the branch.
                eprintln!("connect-timeout-not-constructible-in-env");
            }
        }

        // Total deadline (decode/total timeout) → Timeout(configured), unchanged.
        let idle = timeout_error().await;
        assert!(idle.is_timeout(), "fixture must be a timeout");
        assert!(!idle.is_connect(), "fixture must not be a connect error");
        let mapped = map_reqwest_error(&idle, crate::LlmHttpPolicy::decision(), Some(configured));
        assert!(
            matches!(mapped, LlmError::Timeout(total) if total == configured),
            "decision total timeout must map to Timeout(configured), got {mapped:?}"
        );
        let display = mapped.to_string();
        assert!(
            display.contains("timeout"),
            "total display must mention timeout: {display}"
        );
        assert!(
            display.contains("90s"),
            "total display must report the configured 90s total: {display}"
        );
    }

    #[tokio::test]
    async fn network_text_redacts_attached_url() {
        let url = reqwest::Url::parse(
            "http://user:secret@127.0.0.1:9/v1/models?markerkey=markervalue#markerfrag",
        )
        .expect("parse fixture url");
        let raw_err = connect_error().await.with_url(url);
        let raw_text = raw_err.to_string();
        assert!(
            raw_text.contains("user:secret")
                && raw_text.contains("markervalue")
                && raw_text.contains("markerfrag"),
            "fixture must expose unredacted url content before mapping: {raw_text}"
        );

        let mapped = map_reqwest_error(&raw_err, crate::LlmHttpPolicy::chat(), None);
        let LlmError::Network(text) = mapped else {
            panic!("expected Network, got {mapped:?}");
        };
        assert_eq!(
            text,
            "error sending request for url (http://***@127.0.0.1:9/v1/models?[redacted]#[redacted])"
        );
        assert!(!text.contains("secret"), "userinfo secret leaked: {text}");
        assert!(!text.contains("user:secret"), "userinfo leaked: {text}");
        assert!(!text.contains("markerkey"), "query key leaked: {text}");
        assert!(!text.contains("markervalue"), "query value leaked: {text}");
        assert!(!text.contains("markerfrag"), "fragment leaked: {text}");
        assert!(
            text.contains("***@127.0.0.1:9"),
            "redacted authority must remain: {text}"
        );
        assert!(
            text.contains("?[redacted]#[redacted]"),
            "redacted sentinels must be present: {text}"
        );
    }

    #[tokio::test]
    async fn decision_deadline_timeout_ignores_url_text() {
        let url = reqwest::Url::parse(
            "http://user:secret@127.0.0.1:9/v1/models?markerkey=markervalue#markerfrag",
        )
        .expect("parse fixture url");
        let err = timeout_error().await.with_url(url);
        let mapped = map_reqwest_error(
            &err,
            crate::LlmHttpPolicy::decision(),
            Some(Duration::from_secs(90)),
        );
        assert!(
            matches!(mapped, LlmError::Timeout(total) if total == Duration::from_secs(90)),
            "decision deadline must map to Timeout(90s), got {mapped:?}"
        );
        let display = mapped.to_string();
        assert!(
            !display.contains("user:secret"),
            "timeout display must not leak userinfo: {display}"
        );
        assert!(
            !display.contains("127.0.0.1:9"),
            "timeout display must not leak url host: {display}"
        );
    }

    #[test]
    fn network_text_suffix_mismatch_fails_closed() {
        let url = "http://user:secret@h/p";
        let out = redacted_transport_text("GET http://user:secret@h/p failed somehow", Some(url));
        assert_eq!(
            out,
            format!("request to {} failed", camel_api::redact::redact_url(url))
        );
        assert!(!out.contains("user:secret"), "userinfo leaked: {out}");
        assert!(!out.contains("somehow"), "raw display text leaked: {out}");
    }

    #[tokio::test]
    async fn network_text_without_url_passthrough() {
        let err = connect_error().await.without_url();
        let mapped = map_reqwest_error(&err, crate::LlmHttpPolicy::chat(), None);
        let LlmError::Network(text) = mapped else {
            panic!("expected Network, got {mapped:?}");
        };
        assert_eq!(text, "error sending request");
        assert_eq!(
            LlmError::Network(text).to_string(),
            "network error: error sending request"
        );
    }
}
