//! Runtime-template-token classifier for static destination URIs.
//!
//! A static destination URI (`to`, `wire_tap`, `enrich`, `poll_enrich`) is
//! resolved once at route start and sent literally, so a runtime token such
//! as `${header.id}` in its location reaches the external system as text
//! instead of the per-exchange value. [`runtime_template_token`] finds the
//! first such token in a URI so the load-time guard can reject it.
//!
//! # Classification scope
//!
//! - **URI location only** for `${…}`: the text before the FIRST `?` (no
//!   slot-awareness). Query-parameter values belong to the component's
//!   per-exchange evaluation (the `file` producer resolves `fileName` as
//!   Simple), so they are not guarded.
//! - **Whole URI** for `{{…}}`: no component evaluates mustache, so a
//!   placeholder anywhere is a template that never materialized.
//! - Rejected namespaces: `header`, `body`, `exchangeProperty`, `property`
//!   (alias, reported as `exchangeProperty`), and `exception` (all dotted
//!   sub-forms). `env`/`arg` (load-time, already resolved), language
//!   delegates (`jsonpath`, …), and unknown namespaces are legal — this is a
//!   namespace classifier, not a `${` substring ban.
//!
//! The input is always the POST-interpolation text: `env_interpolation` runs
//! before parse and validation, so `${env:X}`/`${arg:X}` tokens are already
//! substituted (and their `$${…}` escapes yielded a literal runtime token
//! that is correctly rejected here).

/// Runtime-rejected Simple lookup namespaces, mapped to the class name
/// reported in the error. `property` is an alias for exchange properties, so
/// it reports the same class as `exchangeProperty`.
///
/// SYNC with camel-language-simple parser.rs `is_lookup_word`
/// (parser.rs:1214-1226); camel-dsl carries no language-crate dependency
/// (hexagonal-boundary convention), this table is unit-tested here.
const RUNTIME_NAMESPACES: [(&str, &str); 5] = [
    ("header", "header"),
    ("body", "body"),
    ("exchangeProperty", "exchangeProperty"),
    ("property", "exchangeProperty"),
    ("exception", "exception"),
];

/// First offending runtime template token found in a destination URI.
#[derive(Debug, PartialEq, Eq)]
pub enum TemplateToken {
    /// A `${namespace…}` slot whose namespace resolves per exchange.
    Namespace {
        /// The full token text, from `${` through `}` (or to the end of the
        /// URI location when unterminated).
        token: String,
        /// Reported token class: the lookup namespace.
        class: &'static str,
    },
    /// A `{{…}}` mustache placeholder, rejected anywhere in the URI.
    Mustache {
        /// The full token text, from `{{` through `}}` (or to the end of the
        /// URI when unterminated).
        token: String,
    },
}

impl TemplateToken {
    /// Token text as it appears in the URI.
    pub(crate) fn text(&self) -> &str {
        match self {
            Self::Namespace { token, .. } | Self::Mustache { token } => token,
        }
    }

    /// Human-readable token class for the rejection message.
    fn class_description(&self) -> String {
        match self {
            Self::Namespace { class, .. } => format!("namespace '{class}'"),
            Self::Mustache { .. } => "mustache placeholder".to_string(),
        }
    }
}

/// Finds the FIRST offending runtime template token in `uri`, by byte offset.
///
/// `${…}` slots are inspected in the URI location (before the first `?`);
/// `{{…}}` placeholders are inspected in the whole URI. Legal `${…}` spans
/// do not stop the scan: a later slot may offend. An unterminated `${…` or
/// `{{…` is classified by its available text.
#[must_use]
pub fn runtime_template_token(uri: &str) -> Option<TemplateToken> {
    let location = uri.split_once('?').map_or(uri, |(loc, _)| loc);
    match (namespace_offender(location), mustache_offender(uri)) {
        (Some((namespace_at, namespace)), Some((mustache_at, mustache))) => {
            Some(if namespace_at <= mustache_at {
                namespace
            } else {
                mustache
            })
        }
        (Some((_, namespace)), None) => Some(namespace),
        (None, Some((_, mustache))) => Some(mustache),
        (None, None) => None,
    }
}

/// Earliest runtime-namespace `${…}` slot in the URI location.
fn namespace_offender(location: &str) -> Option<(usize, TemplateToken)> {
    let mut search_from = 0;
    loop {
        let rel = location.get(search_from..)?.find("${")?;
        let start = search_from + rel;
        let inner_start = start + "${".len();
        let rest = location.get(inner_start..)?;
        let (inner, span_end) = match rest.find('}') {
            Some(close) => (&rest[..close], inner_start + close + 1),
            None => (rest, location.len()),
        };
        let trimmed = inner.trim();
        let namespace = trimmed.split(['.', ':']).next().unwrap_or("");
        if let Some((_, class)) = RUNTIME_NAMESPACES
            .iter()
            .find(|(name, _)| *name == namespace)
        {
            let token = location.get(start..span_end)?.to_string();
            return Some((start, TemplateToken::Namespace { token, class }));
        }
        if span_end >= location.len() {
            return None;
        }
        search_from = span_end;
    }
}

/// Earliest `{{…}}` mustache placeholder in the whole URI.
fn mustache_offender(uri: &str) -> Option<(usize, TemplateToken)> {
    let start = uri.find("{{")?;
    let inner_start = start + "{{".len();
    let rest = uri.get(inner_start..)?;
    let span_end = match rest.find("}}") {
        Some(close) => inner_start + close + "}}".len(),
        None => uri.len(),
    };
    let token = uri.get(start..span_end)?.to_string();
    Some((start, TemplateToken::Mustache { token }))
}

/// Builds the load-time rejection for a runtime template token in a static
/// destination URI.
///
/// `step` is the document verb (`to`, `wire_tap`, `enrich`, `poll_enrich`);
/// the non-send verbs carry a qualifier because `routing_slip` is not a
/// semantic replacement for a side copy or a reply merge.
///
/// The URI field is omitted: [`camel_api::redact::redact_url`] cannot prove
/// the URI bytes safe. Its authority window closes at the first `/`, `?`, or
/// `#` (e.g. a `?` riding into the query), so a token that runs into one of
/// those closers (`https://user:secret{{tenant?x}}@host/x`)
/// renders `https://user:secret{{tenant?[redacted]` — the credential
/// survives inside what looks like a redacted URI. The token echoes only
/// when BOTH gates hold: the redacted URI still contains the token text
/// byte-for-byte, AND no `@` follows the token's first raw occurrence (an
/// `@` anywhere later may be an authority marker whose window the redactor
/// closed early). `uri.find` returning `None` vetoes as well.
pub fn destination_rejection_error(
    step: &str,
    uri: &str,
    token: &TemplateToken,
) -> camel_api::CamelError {
    let step_clause = match step {
        "wire_tap" => " — a wire tap is a side send",
        "enrich" | "poll_enrich" => " — enrichment merges the reply",
        _ => "",
    };
    let redacted_uri = camel_api::redact::redact_url(uri);
    let display = match uri.find(token.text()) {
        Some(start) if !uri[start..].contains('@') && redacted_uri.contains(token.text()) => {
            token.text().to_string()
        }
        _ => "[redacted]".to_string(),
    };
    // allow-secret: template token, not a credential
    camel_api::CamelError::Config(format!(
        "step '{step}' contains runtime template token '{display}' ({}): \
         static destination URIs are sent literally{step_clause}; use routing_slip \
         for a single computed destination or recipient_list for fan-out",
        token.class_description(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Renders the rejection for `uri`, panicking when the classifier finds
    /// no token (every fixture below carries one).
    fn rejection_message(uri: &str) -> String {
        let token = runtime_template_token(uri)
            .unwrap_or_else(|| panic!("classifier finds no token in {uri}"));
        destination_rejection_error("to", uri, &token).to_string()
    }

    #[test]
    fn authority_window_leak_is_gone() {
        let message = rejection_message("https://user:secret-sentinel{{tenant?x}}@host/x");
        for expected in [
            "mustache placeholder",
            "routing_slip",
            "recipient_list",
            "runtime template token '[redacted]'",
        ] {
            assert!(
                message.contains(expected),
                "message {message:?} must contain {expected:?}"
            );
        }
        for forbidden in ["secret-sentinel", "URI '"] {
            assert!(
                !message.contains(forbidden),
                "message {message:?} must not contain {forbidden:?}"
            );
        }
    }

    #[test]
    fn clipped_simple_token_vetoed() {
        let message = rejection_message("https://user:${header.secret-sentinel?x}@host/x");
        for expected in ["namespace 'header'", "runtime template token '[redacted]'"] {
            assert!(
                message.contains(expected),
                "message {message:?} must contain {expected:?}"
            );
        }
        for forbidden in ["secret-sentinel", "URI '", "${header.secret-sentinel"] {
            assert!(
                !message.contains(forbidden),
                "message {message:?} must not contain {forbidden:?}"
            );
        }
    }

    #[test]
    fn later_window_and_slash_in_token_vetoed() {
        for uri in [
            "https://name@outer/a//user:${header.secret-sentinel?x}@host/x",
            "https://user:secret{{a/b}}@host/x",
        ] {
            let message = rejection_message(uri);
            assert!(
                message.contains("runtime template token '[redacted]'"),
                "message {message:?} must contain the redacted token field"
            );
            for forbidden in ["secret-sentinel", "user:secret", "URI '"] {
                assert!(
                    !message.contains(forbidden),
                    "message {message:?} must not contain {forbidden:?}"
                );
            }
        }
    }

    #[test]
    fn scheme_less_query_credential_leak_is_gone() {
        let message = rejection_message(
            "kafka:orders?brokers=127.0.0.1:9092&password=hunter2&topic={{topic}}",
        );
        for expected in [
            "runtime template token '[redacted]'",
            "mustache placeholder",
        ] {
            assert!(
                message.contains(expected),
                "message {message:?} must contain {expected:?}"
            );
        }
        for forbidden in ["hunter2", "URI '"] {
            assert!(
                !message.contains(forbidden),
                "message {message:?} must not contain {forbidden:?}"
            );
        }
    }

    fn assert_namespace(uri: &str, expected_class: &str, expected_text: &str) {
        match runtime_template_token(uri) {
            Some(TemplateToken::Namespace { token, class }) => {
                assert_eq!(class, expected_class, "class for {uri}");
                assert_eq!(token, expected_text, "token text for {uri}");
            }
            other => panic!("expected a namespace token for {uri}, got {other:?}"),
        }
    }

    #[test]
    fn rejects_header_scoped() {
        assert_namespace("http://pbx/x/${header.id}", "header", "${header.id}");
    }

    #[test]
    fn rejects_header_whitespace_slot() {
        assert_namespace("http://pbx/x/${ header.id }", "header", "${ header.id }");
    }

    #[test]
    fn rejects_header_unterminated() {
        assert_namespace("http://pbx/x/${header.id", "header", "${header.id");
    }

    #[test]
    fn rejects_body_bare() {
        assert_namespace("seda:x/${body}", "body", "${body}");
    }

    #[test]
    fn rejects_body_scoped() {
        assert_namespace("seda:x/${body.content}", "body", "${body.content}");
    }

    #[test]
    fn rejects_exchange_property_scoped() {
        assert_namespace(
            "kafka:orders/${exchangeProperty.key}",
            "exchangeProperty",
            "${exchangeProperty.key}",
        );
    }

    #[test]
    fn property_alias_reports_exchange_property_class() {
        assert_namespace(
            "kafka:orders/${property.key}",
            "exchangeProperty",
            "${property.key}",
        );
    }

    #[test]
    fn rejects_exception_forms() {
        assert_namespace(
            "kafka:dlq/${exception.message}",
            "exception",
            "${exception.message}",
        );
        assert_namespace("kafka:dlq/${exception}", "exception", "${exception}");
        assert_namespace(
            "kafka:dlq/${exception.data.orderId}",
            "exception",
            "${exception.data.orderId}",
        );
    }

    #[test]
    fn mustache_anywhere_rejected_including_query() {
        match runtime_template_token("http://pbx/x/{{id}}") {
            Some(TemplateToken::Mustache { token }) => assert_eq!(token, "{{id}}"),
            other => panic!("expected a mustache token, got {other:?}"),
        }
        match runtime_template_token("file:/tmp/out?fileName={{id}}.txt") {
            Some(TemplateToken::Mustache { token }) => assert_eq!(token, "{{id}}"),
            other => panic!("expected a mustache token in the query, got {other:?}"),
        }
    }

    #[test]
    fn earliest_offset_prefers_location_or_mustache() {
        // The namespace token sits in the query, outside the location, so it
        // is not an offender here: the mustache is the only one.
        // The mirror case below is what exercises the earliest-offset compare.
        match runtime_template_token("http://h/{{id}}?x=${header.id}") {
            Some(TemplateToken::Mustache { token }) => assert_eq!(token, "{{id}}"),
            other => panic!("expected the earlier mustache token, got {other:?}"),
        }
        // Mirror: the location namespace token starts earlier.
        assert_namespace("http://h/${header.id}?x={{id}}", "header", "${header.id}");
    }

    #[test]
    fn mustache_unterminated_rejected() {
        match runtime_template_token("http://pbx/x/{{id") {
            Some(TemplateToken::Mustache { token }) => assert_eq!(token, "{{id"),
            other => panic!("expected an unterminated mustache token, got {other:?}"),
        }
    }

    #[test]
    fn env_and_arg_namespaces_legal() {
        assert_eq!(runtime_template_token("seda:x/${env:VAR}"), None);
        assert_eq!(runtime_template_token("seda:x/${arg:NAME}"), None);
    }

    #[test]
    fn multi_token_continuation() {
        assert_namespace(
            "http://h/${env:PORT}/${header.id}",
            "header",
            "${header.id}",
        );
    }

    #[test]
    fn language_delegates_and_unknown_namespaces_legal() {
        for uri in [
            "seda:x/${jsonpath:$.a}",
            "seda:x/${foo.bar}",
            "direct:a$b{c}",
            "seda:{single}",
            "seda:x/$",
        ] {
            assert_eq!(
                runtime_template_token(uri),
                None,
                "expected legal URI {uri}"
            );
        }
    }

    #[test]
    fn query_value_token_stays_legal() {
        assert_eq!(
            runtime_template_token("file:/tmp/out?fileName=${header.id}.txt"),
            None
        );
    }

    #[test]
    fn ternary_slot_with_question_mark_rejected() {
        // The first `?` cuts the slot; the remainder classifies by its
        // namespace prefix.
        assert_namespace(
            "http://h/${header.id == 'a' ? 'b' : 'c'}",
            "header",
            "${header.id == 'a' ",
        );
    }

    #[test]
    fn destination_rejection_error_names_alternatives() {
        let uri = "http://pbx/x/${header.id}";
        let token = runtime_template_token(uri).expect("classifier rejects the header token");

        let config = destination_rejection_error("to", uri, &token).to_string();
        for expected in [
            "routing_slip",
            "recipient_list",
            "${header.id}",
            "namespace 'header'",
            "step 'to'",
        ] {
            assert!(
                config.contains(expected),
                "message {config:?} must contain {expected:?}"
            );
        }
        assert!(
            !config.contains("http://pbx/x/${header.id}"),
            "message {config:?} must omit the URI field"
        );

        let wire_tap = destination_rejection_error("wire_tap", uri, &token).to_string();
        assert!(wire_tap.contains("a wire tap is a side send"));
        assert!(wire_tap.contains("routing_slip"));
        assert!(wire_tap.contains("recipient_list"));

        let enrich = destination_rejection_error("enrich", uri, &token).to_string();
        assert!(enrich.contains("enrichment merges the reply"));
        assert!(enrich.contains("routing_slip"));
        assert!(enrich.contains("recipient_list"));
    }
}
