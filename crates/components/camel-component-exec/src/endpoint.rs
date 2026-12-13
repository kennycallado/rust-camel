//! ExecEndpoint — producer-only endpoint for system command execution.
//!
//! URI form: `exec:{profile-name}`. Consumers return an error — exec is
//! producer-only. The producer runs the enforcement flow defined by the
//! resolved exec profile.

use std::sync::Arc;

use camel_api::{BoxProcessor, CamelError};
use camel_component_api::{Consumer, Endpoint, ProducerContext, RuntimeObservability};
use tokio::sync::Semaphore;

use crate::config::ExecGlobalConfig;
use crate::producer::ExecProducer;

/// How the exec producer maps a command result onto the exchange body.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExecResultBody {
    /// Structured JSON body (default, and the behaviour without a query).
    #[default]
    Json,
    /// Raw stdout body.
    Stdout,
}

/// Build the fixed, fail-closed diagnostic for a rejected query segment.
///
/// The raw key and value are never interpolated; only the canonical redactor
/// output is embedded, so a query string can never leak into the message.
fn query_rejected(uri: &str, reason: &str) -> CamelError {
    CamelError::InvalidUri(format!(
        "exec endpoint query rejected: {reason} (uri: '{}')",
        camel_api::redact::redact_url_fail_closed(uri)
    ))
}

/// Parse the `exec:` endpoint query string.
///
/// An empty query (URI ending with `?`) behaves like no query and defaults to
/// [`ExecResultBody::Json`]. Every other segment must be a known `key=value`
/// pair; empty segments fail closed instead of being skipped.
pub(crate) fn parse_exec_query(uri: &str, query: &str) -> Result<ExecResultBody, CamelError> {
    if query.is_empty() {
        return Ok(ExecResultBody::Json);
    }

    let mut result_body = None;
    for pair in query.split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            return Err(query_rejected(uri, "malformed query pair"));
        };
        if key == "resultBody" {
            if result_body.is_some() {
                return Err(query_rejected(uri, "duplicate resultBody option"));
            }
            let parsed = match value {
                "json" => ExecResultBody::Json,
                "stdout" => ExecResultBody::Stdout,
                _ => {
                    return Err(query_rejected(
                        uri,
                        "unknown resultBody value (accepted: json, stdout)",
                    ));
                }
            };
            result_body = Some(parsed);
        } else {
            return Err(query_rejected(uri, "unknown endpoint option"));
        }
    }

    Ok(result_body.unwrap_or_default())
}

/// An endpoint backed by a named exec profile.
///
/// Each `exec:{name}` URI resolves to one profile. The endpoint caches the
/// global config Arc so every producer creation shares the same validated
/// config state (including the startup-pinned canonical workspace root).
pub struct ExecEndpoint {
    uri: String,
    profile_name: String,
    global: Arc<ExecGlobalConfig>,
    result_body: ExecResultBody,
}

impl ExecEndpoint {
    pub fn new(uri: String, profile_name: String, global: Arc<ExecGlobalConfig>) -> Self {
        Self {
            uri,
            profile_name,
            global,
            result_body: ExecResultBody::default(),
        }
    }

    pub(crate) fn with_result_body(mut self, rb: ExecResultBody) -> Self {
        self.result_body = rb;
        self
    }
}

impl Endpoint for ExecEndpoint {
    fn uri(&self) -> &str {
        &self.uri
    }

    fn create_consumer(
        &self,
        _rt: Arc<dyn RuntimeObservability>,
    ) -> Result<Box<dyn Consumer>, CamelError> {
        // CamelError has no UnsupportedOperation variant; InvalidUri is the
        // closest classification for a producer-only component. The message
        // "producer-only" is asserted by endpoint_is_producer_only test.
        Err(CamelError::InvalidUri(
            "exec component is producer-only".into(),
        ))
    }

    fn create_producer(
        &self,
        rt: Arc<dyn RuntimeObservability>,
        ctx: &ProducerContext,
    ) -> Result<BoxProcessor, CamelError> {
        let profile = self
            .global
            .profile(&self.profile_name)
            .ok_or_else(|| {
                CamelError::EndpointCreationFailed(format!(
                    "exec profile {:?} not found",
                    self.profile_name
                ))
            })?
            .clone();

        let route_id = ctx.route_id().unwrap_or("unknown").to_string();
        let semaphore = Arc::new(Semaphore::new(profile.concurrency));
        let host_env =
            Arc::new(std::env::vars().collect::<std::collections::HashMap<String, String>>());

        let producer = ExecProducer {
            profile: Arc::new(profile),
            global: Arc::clone(&self.global),
            route_id,
            host_env,
            semaphore,
            rt: Some(rt),
            result_body: self.result_body,
        };

        Ok(BoxProcessor::new(producer))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use camel_api::CamelError;
    use camel_component_api::{Component, NoOpComponentContext, RuntimeObservability};

    use crate::ExecComponent;
    use crate::config::ExecGlobalConfig;

    use super::ExecEndpoint;
    use super::ExecResultBody;
    use super::parse_exec_query;

    fn echo_global() -> Arc<ExecGlobalConfig> {
        let cfg: ExecGlobalConfig = toml::from_str(
            r#"
[[profiles]]
name = "echo"
executable = "echo"
"#,
        )
        .unwrap();
        Arc::new(cfg)
    }

    fn component_with_echo() -> ExecComponent {
        let cfg: ExecGlobalConfig = toml::from_str(
            r#"
[[profiles]]
name = "echo"
executable = "echo"
"#,
        )
        .unwrap();
        ExecComponent::new(cfg)
    }

    fn extract_err<T>(result: Result<T, CamelError>) -> CamelError {
        match result {
            Err(e) => e,
            Ok(_) => panic!("expected Err, got Ok"),
        }
    }

    #[test]
    fn create_endpoint_rejects_missing_prefix() {
        let c = component_with_echo();
        let ctx = NoOpComponentContext;
        let err = extract_err(c.create_endpoint("notecho:echo", &ctx));
        assert!(
            matches!(&err, CamelError::InvalidUri(_)),
            "expected InvalidUri, got {err:?}"
        );
        assert!(
            err.to_string().contains("exec:"),
            "should mention 'exec:': {err}"
        );
    }

    #[test]
    fn create_endpoint_rejects_empty_profile() {
        let c = component_with_echo();
        let ctx = NoOpComponentContext;
        let err = extract_err(c.create_endpoint("exec:", &ctx));
        assert!(
            matches!(&err, CamelError::InvalidUri(_)),
            "expected InvalidUri, got {err:?}"
        );
        assert!(
            err.to_string().contains("profile name"),
            "should mention 'profile name': {err}"
        );
    }

    #[test]
    fn create_endpoint_rejects_unknown_query_key() {
        let c = component_with_echo();
        let ctx = NoOpComponentContext;
        let err = extract_err(c.create_endpoint("exec:echo?foo=bar", &ctx));
        assert!(
            matches!(&err, CamelError::InvalidUri(_)),
            "expected InvalidUri, got {err:?}"
        );
    }

    #[test]
    fn create_endpoint_rejects_unknown_profile() {
        let c = component_with_echo();
        let ctx = NoOpComponentContext;
        let err = extract_err(c.create_endpoint("exec:nope", &ctx));
        assert!(
            matches!(&err, CamelError::EndpointCreationFailed(_)),
            "expected EndpointCreationFailed, got {err:?}"
        );
        assert!(
            err.to_string().contains("not configured"),
            "should mention 'not configured': {err}"
        );
    }

    #[test]
    fn create_endpoint_valid_profile_ok() {
        let c = component_with_echo();
        let ctx = NoOpComponentContext;
        let ep = c
            .create_endpoint("exec:echo", &ctx)
            .expect("should succeed");
        assert_eq!(ep.uri(), "exec:echo");
    }

    #[test]
    fn endpoint_is_producer_only() {
        let c = component_with_echo();
        let ctx = NoOpComponentContext;
        let ep = c
            .create_endpoint("exec:echo", &ctx)
            .expect("should succeed");
        let rt: Arc<dyn RuntimeObservability> = Arc::new(NoOpComponentContext);
        let err = extract_err(ep.create_consumer(rt));
        assert!(
            matches!(&err, CamelError::InvalidUri(_)),
            "expected InvalidUri, got {err:?}"
        );
        assert!(
            err.to_string().contains("producer-only"),
            "should mention 'producer-only': {err}"
        );
    }

    #[test]
    fn parse_exec_query_json_value_maps_to_json() {
        assert_eq!(
            parse_exec_query("exec:echo", "resultBody=json").expect("json should parse"),
            ExecResultBody::Json
        );
    }

    #[test]
    fn parse_exec_query_stdout_value_maps_to_stdout() {
        assert_eq!(
            parse_exec_query("exec:echo", "resultBody=stdout").expect("stdout should parse"),
            ExecResultBody::Stdout
        );
    }

    #[test]
    fn parse_exec_query_empty_query_defaults_json() {
        assert_eq!(
            parse_exec_query("exec:echo", "").expect("empty query should parse"),
            ExecResultBody::Json
        );
    }

    #[test]
    fn exec_endpoint_new_defaults_to_json() {
        let ep = ExecEndpoint::new("exec:echo".into(), "echo".into(), echo_global());
        assert_eq!(ep.result_body, ExecResultBody::Json);
    }

    #[test]
    fn create_endpoint_rejects_unknown_query_key_with_redacted_uri() {
        let c = component_with_echo();
        let ctx = NoOpComponentContext;
        let err = extract_err(c.create_endpoint("exec:echo?api_key=sk-supersecret", &ctx));
        let msg = match err {
            CamelError::InvalidUri(m) => m,
            other => panic!("expected InvalidUri, got {other:?}"),
        };
        assert!(
            msg.contains("unknown endpoint option"),
            "should mention 'unknown endpoint option': {msg}"
        );
        assert!(
            msg.contains("exec:echo?[redacted]"),
            "should carry the redacted uri: {msg}"
        );
        assert!(!msg.contains("api_key"), "must not echo the key: {msg}");
        assert!(
            !msg.contains("sk-supersecret"),
            "must not echo the value: {msg}"
        );
    }

    #[test]
    fn create_endpoint_rejects_unknown_result_body_value() {
        let c = component_with_echo();
        let ctx = NoOpComponentContext;
        let err = extract_err(c.create_endpoint("exec:echo?resultBody=stderr", &ctx));
        let msg = match err {
            CamelError::InvalidUri(m) => m,
            other => panic!("expected InvalidUri, got {other:?}"),
        };
        assert!(
            msg.contains("unknown resultBody value"),
            "should mention 'unknown resultBody value': {msg}"
        );
        assert!(msg.contains("json"), "should list json: {msg}");
        assert!(msg.contains("stdout"), "should list stdout: {msg}");
        assert!(!msg.contains("stderr"), "must not echo the value: {msg}");
    }

    #[test]
    fn create_endpoint_rejects_duplicate_result_body() {
        let c = component_with_echo();
        let ctx = NoOpComponentContext;
        for uri in [
            "exec:echo?resultBody=json&resultBody=stdout",
            "exec:echo?resultBody=stdout&resultBody=stdout",
        ] {
            let err = extract_err(c.create_endpoint(uri, &ctx));
            let msg = match err {
                CamelError::InvalidUri(m) => m,
                other => panic!("expected InvalidUri for {uri}, got {other:?}"),
            };
            assert!(
                msg.contains("duplicate resultBody option"),
                "should mention duplication: {msg}"
            );
            assert!(!msg.contains("stdout"), "must not echo the value: {msg}");
            assert!(!msg.contains("json"), "must not echo the value: {msg}");
        }
    }

    #[test]
    fn create_endpoint_rejects_malformed_pair() {
        let c = component_with_echo();
        let ctx = NoOpComponentContext;
        let err = extract_err(c.create_endpoint("exec:echo?resultBody", &ctx));
        let msg = match err {
            CamelError::InvalidUri(m) => m,
            other => panic!("expected InvalidUri, got {other:?}"),
        };
        assert!(
            msg.contains("malformed query pair"),
            "should mention 'malformed query pair': {msg}"
        );
    }

    #[test]
    fn create_endpoint_rejects_trailing_ampersand() {
        let err = extract_err(parse_exec_query("exec:echo", "resultBody=stdout&"));
        let msg = match err {
            CamelError::InvalidUri(m) => m,
            other => panic!("expected InvalidUri, got {other:?}"),
        };
        assert!(
            msg.contains("malformed query pair"),
            "empty segments fail closed: {msg}"
        );
    }

    #[test]
    fn create_endpoint_query_error_beats_unknown_profile() {
        let c = component_with_echo();
        let ctx = NoOpComponentContext;
        let err = extract_err(c.create_endpoint("exec:absent?bogus=1", &ctx));
        assert!(
            matches!(&err, CamelError::InvalidUri(_)),
            "expected InvalidUri, got {err:?}"
        );
    }

    #[test]
    fn create_endpoint_plain_profile_still_works() {
        let c = component_with_echo();
        let ctx = NoOpComponentContext;
        let ep = c
            .create_endpoint("exec:echo", &ctx)
            .expect("plain profile should succeed");
        assert_eq!(ep.uri(), "exec:echo");
    }
}
