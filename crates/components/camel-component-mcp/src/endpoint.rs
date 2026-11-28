//! MCP endpoint — both `mcp:` roles on one [`Endpoint`] type.
//!
//! [`McpEndpointUri`] parses the four URI shapes:
//!
//! - `mcp:call?server=<name>&tool=<name>` → [`McpEndpointUri::Call`]
//! - `mcp:read?server=<name>&uri=<uri>` → [`McpEndpointUri::Read`]
//! - `mcp:<server>/tool/<name>?schema=<url-encoded JSON Schema>` →
//!   [`McpEndpointUri::Tool`]
//! - `mcp:<server>/resource/<name>?uri=<mcp-uri>` →
//!   [`McpEndpointUri::Resource`]
//!
//! Anything else is rejected as [`McpError::Endpoint`] naming the URI. Read
//! does NOT field-sniff tool-vs-resource — the two operations are distinct
//! URI shapes.
//!
//! [`McpEndpoint`] carries the parsed operation plus role-specific state:
//! the resolved [`McpRemoteConfig`] for producer URIs (resolved at creation,
//! fail-fast on an unknown remote), and the server-role configs for consumer
//! URIs (the named server is resolved at consumer START, so bind-policy
//! failures such as a missing security policy surface through the consumer).
//! The actual `RmcpClient::connect` happens at producer START through the
//! [`StepLifecycle`] handle returned by [`Endpoint::lifecycle`] — never at
//! construction (fail-fast-at-start, spec: Producer fail-fast on incompatible
//! remote). Consumer URIs have no producer lifecycle (`lifecycle` returns
//! `None` for them).

use std::collections::HashMap;
use std::sync::Arc;

use camel_api::redact::redact_url_fail_closed;
use camel_api::{BoxProcessor, CamelError, StepLifecycle};
use camel_component_api::{Consumer, Endpoint, ProducerContext, RuntimeObservability};

use crate::client::McpServerMapHandle;
use crate::config::{McpDeclaredServer, McpRemoteConfig, McpServerConfig};
use crate::consumer::McpConsumer;
use crate::error::McpError;
use crate::producer::{McpProducer, McpProducerLifecycle};
use crate::types::McpToolAnnotationsSpec;

/// Render an endpoint URI for an error message through the string-layer
/// canonical redactor (audit 2026-08-31 F5-4 / rc-a67at). Raw URI bytes
/// never enter an error unmasked — an authority window carrying `@` fails
/// closed to `[redacted]`, and query/fragment material is truncated behind
/// a sentinel.
fn masked(uri: &str) -> String {
    redact_url_fail_closed(uri)
}

/// The parsed operation from an `mcp:` endpoint URI.
#[derive(Debug, Clone, PartialEq)]
pub enum McpEndpointUri {
    /// `mcp:call?server=<name>&tool=<name>` — producer: invoke one tool.
    Call { server: String, tool: String },
    /// `mcp:read?server=<name>&uri=<uri>` — producer: read one resource.
    Read { server: String, uri: String },
    /// `mcp:<server>/tool/<name>?schema=<json>` — consumer: serve one tool
    /// from the shared server listener.
    Tool {
        server: String,
        name: String,
        /// Declared JSON Schema for the tool's arguments (the DSL lowering
        /// channel — carried URL-encoded on the URI, decoded by parsing).
        input_schema: serde_json::Value,
        /// Free-form human-readable description advertised by `tools/list`
        /// (DSL lowering channel; `None` when the route declares none).
        description: Option<String>,
        /// Optional behaviour hints advertised by `tools/list` (DSL lowering
        /// channel; `None` when the route declares none).
        annotations: Option<McpToolAnnotationsSpec>,
        /// DSL-declared listener values (`mcp.declared.*` parameters; the
        /// DSL lowering channel for `bind`/`tls`/caps). `None` on a
        /// TOML-only route.
        declared: Option<McpDeclaredServer>,
    },
    /// `mcp:<server>/resource/<name>?uri=<mcp-uri>` — consumer: serve one
    /// resource from the shared server listener.
    Resource {
        server: String,
        name: String,
        /// The declared MCP resource URI (operator config; the registry key).
        resource_uri: String,
        /// DSL-declared listener values (`mcp.declared.*` parameters; the
        /// DSL lowering channel for `bind`/`tls`/caps). `None` on a
        /// TOML-only route.
        declared: Option<McpDeclaredServer>,
    },
}

impl McpEndpointUri {
    /// Parse an endpoint URI into an operation.
    ///
    /// The operation path is everything between the `mcp:` scheme and the
    /// first `?`. A single-segment path must be a producer operation
    /// (`call`/`read`); a three-segment path `<server>/<kind>/<name>` must be
    /// a consumer operation (`tool`/`resource`). Any other shape is rejected
    /// naming the URI.
    pub fn parse(uri: &str) -> Result<Self, McpError> {
        let components = camel_component_api::parse_uri(uri).map_err(|error| {
            McpError::Endpoint(format!(
                "invalid MCP endpoint URI '{}': {error}",
                masked(uri)
            ))
        })?;

        match components.path.as_str() {
            "call" => {
                let server = required_param(&components.params, "server", uri)?;
                let tool = required_param(&components.params, "tool", uri)?;
                Ok(McpEndpointUri::Call { server, tool })
            }
            "read" => {
                let server = required_param(&components.params, "server", uri)?;
                let resource_uri = required_param(&components.params, "uri", uri)?;
                Ok(McpEndpointUri::Read {
                    server,
                    uri: resource_uri,
                })
            }
            other => Self::parse_consumer(other, &components.params, uri),
        }
    }

    /// Parse a consumer-shaped path `<server>/<kind>/<name>`.
    ///
    /// Query values arrive percent-decoded from [`camel_component_api::parse_uri`],
    /// so an undecodable `schema` parameter surfaces here as a JSON parse
    /// failure, rejected naming the URI.
    fn parse_consumer(
        path: &str,
        params: &HashMap<String, String>,
        uri: &str,
    ) -> Result<Self, McpError> {
        let reject = || {
            McpError::Endpoint(format!(
                "unknown MCP endpoint path '{path}' in URI '{}' (expected producer \
                 'call'/'read' or consumer '<server>/tool/<name>' / \
                 '<server>/resource/<name>')",
                masked(uri)
            ))
        };

        let mut segments = path.split('/');
        let (server, kind, name) = match (
            segments.next(),
            segments.next(),
            segments.next(),
            segments.next(),
        ) {
            (Some(server), Some(kind), Some(name), None) => (server, kind, name),
            _ => return Err(reject()),
        };
        if server.is_empty() || name.is_empty() {
            return Err(reject());
        }

        // DSL-declared listener values ride the same query channel as
        // `schema`/`uri` (absent on a TOML-only route).
        let declared = McpDeclaredServer::from_endpoint_params(params)?;

        match kind {
            "tool" => {
                let raw_schema = params.get("schema").ok_or_else(|| {
                    McpError::Endpoint(format!(
                        "MCP endpoint URI '{}' is missing required parameter 'schema' \
                         (URL-encoded tool input JSON Schema)",
                        masked(uri)
                    ))
                })?;
                let input_schema: serde_json::Value =
                    serde_json::from_str(raw_schema).map_err(|error| {
                        McpError::Endpoint(format!(
                            "MCP endpoint URI '{}' carries an undecodable 'schema' \
                             parameter: {error}",
                            masked(uri)
                        ))
                    })?;
                if !input_schema.is_object() {
                    return Err(McpError::Endpoint(format!(
                        "MCP endpoint URI '{}' carries a 'schema' parameter that is \
                         not a JSON object",
                        masked(uri)
                    )));
                }
                // Optional tool metadata (DSL lowering channel): both arrive
                // percent-decoded, so `description` is used verbatim and
                // `annotations` is strict JSON — an unknown key is a parse
                // error naming that key, never a silently dropped hint.
                //
                // The raw value is gated on being a JSON object BEFORE the
                // struct deserialize: serde's derived struct impl also
                // accepts a JSON sequence (positional field order), so a
                // hand-written URI could otherwise smuggle
                // `[null,true,null,null,null]` past the DSL's object-only
                // contract.
                let description = params.get("description").cloned();
                let annotations = params
                    .get("annotations")
                    .map(|raw| {
                        let value: serde_json::Value =
                            serde_json::from_str(raw).map_err(|error| {
                                McpError::Endpoint(format!(
                                    "MCP endpoint URI '{}' carries an invalid 'annotations' \
                                     parameter: {error}",
                                    masked(uri)
                                ))
                            })?;
                        // The typed parse deliberately runs on the ORIGINAL
                        // raw string, not on the Value: `serde_json::Value`
                        // silently keeps the LAST occurrence of a duplicate
                        // key, so a Value-mediated parse would never see an
                        // invalid earlier value (`{"readOnlyHint":"x",
                        // "readOnlyHint":true}` collapsed to `true` and
                        // parsed clean). `from_str` streams tokens, so the
                        // invalid string-for-bool errors before the duplicate
                        // is reached. The Value remains only for the kind
                        // check and its error message.
                        if !value.is_object() {
                            return Err(McpError::Endpoint(format!(
                                "MCP endpoint URI '{}' carries an 'annotations' parameter \
                                 that must be a JSON object, got a JSON {}",
                                masked(uri),
                                json_kind(&value)
                            )));
                        }
                        serde_json::from_str::<McpToolAnnotationsSpec>(raw).map_err(|error| {
                            McpError::Endpoint(format!(
                                "MCP endpoint URI '{}' carries an invalid 'annotations' \
                                 parameter: {error}",
                                masked(uri)
                            ))
                        })
                    })
                    .transpose()?;
                Ok(McpEndpointUri::Tool {
                    server: server.to_string(),
                    name: name.to_string(),
                    input_schema,
                    description,
                    annotations,
                    declared,
                })
            }
            "resource" => {
                let resource_uri = required_param(params, "uri", uri)?;
                Ok(McpEndpointUri::Resource {
                    server: server.to_string(),
                    name: name.to_string(),
                    resource_uri,
                    declared,
                })
            }
            _ => Err(reject()),
        }
    }

    /// The named server this operation targets (remote for producer shapes,
    /// server-role entry for consumer shapes).
    pub fn server(&self) -> &str {
        match self {
            McpEndpointUri::Call { server, .. }
            | McpEndpointUri::Read { server, .. }
            | McpEndpointUri::Tool { server, .. }
            | McpEndpointUri::Resource { server, .. } => server,
        }
    }

    /// The DSL-declared listener values for consumer shapes (`None` on a
    /// TOML-only route or a producer shape) — the values the consumer start
    /// merges into the TOML server config (spec: MCP listener ownership).
    pub fn declared_server(&self) -> Option<&McpDeclaredServer> {
        match self {
            McpEndpointUri::Tool { declared, .. } | McpEndpointUri::Resource { declared, .. } => {
                declared.as_ref()
            }
            McpEndpointUri::Call { .. } | McpEndpointUri::Read { .. } => None,
        }
    }
}

/// Name the JSON kind of a value for an error message, mirroring the DSL
/// lowering's `input_schema` verdict.
fn json_kind(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Object(_) => "object",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::Bool(_) => "boolean",
        serde_json::Value::Null => "null",
    }
}

/// Extract a required query parameter, naming the URI on absence.
fn required_param(
    params: &HashMap<String, String>,
    key: &str,
    uri: &str,
) -> Result<String, McpError> {
    params.get(key).cloned().ok_or_else(|| {
        McpError::Endpoint(format!(
            "MCP endpoint URI '{}' is missing required parameter '{key}'",
            masked(uri)
        ))
    })
}

/// An `mcp:` endpoint — producer (client) and consumer (server) role.
pub struct McpEndpoint {
    uri: String,
    operation: McpEndpointUri,
    /// Resolved remote config — `Some` only for producer-shaped URIs.
    remote: Option<McpRemoteConfig>,
    /// Server-role configs for consumer-shaped URIs; the named server is
    /// resolved (fail-fast) at consumer START, not at creation.
    server_configs: Arc<HashMap<String, McpServerConfig>>,
    /// The shared live client map for producer dispatch (seeded empty at
    /// component construction; connected at producer start).
    live_servers: McpServerMapHandle,
}

impl McpEndpoint {
    pub fn new(
        uri: String,
        operation: McpEndpointUri,
        remote: Option<McpRemoteConfig>,
        server_configs: Arc<HashMap<String, McpServerConfig>>,
        live_servers: McpServerMapHandle,
    ) -> Self {
        Self {
            uri,
            operation,
            remote,
            server_configs,
            live_servers,
        }
    }
}

impl Endpoint for McpEndpoint {
    fn uri(&self) -> &str {
        &self.uri
    }

    fn create_consumer(
        &self,
        _rt: Arc<dyn RuntimeObservability>,
    ) -> Result<Box<dyn Consumer>, CamelError> {
        match &self.operation {
            McpEndpointUri::Tool { .. } | McpEndpointUri::Resource { .. } => Ok(Box::new(
                McpConsumer::new(self.operation.clone(), Arc::clone(&self.server_configs)),
            )),
            McpEndpointUri::Call { .. } | McpEndpointUri::Read { .. } => {
                Err(CamelError::EndpointCreationFailed(format!(
                    "MCP endpoint URI '{}' is producer-shaped; only \
                     '<server>/tool/<name>' and '<server>/resource/<name>' create consumers",
                    masked(&self.uri)
                )))
            }
        }
    }

    fn create_producer(
        &self,
        _rt: Arc<dyn RuntimeObservability>,
        _ctx: &ProducerContext,
    ) -> Result<BoxProcessor, CamelError> {
        if self.remote.is_none() {
            return Err(CamelError::EndpointCreationFailed(format!(
                "MCP endpoint URI '{}' is consumer-shaped; only 'call' and 'read' create \
                 producers",
                masked(&self.uri)
            )));
        }
        Ok(BoxProcessor::new(McpProducer::new(
            self.operation.clone(),
            Arc::clone(&self.live_servers),
        )))
    }

    /// The producer connects to its remote at route start (fail-fast); the
    /// returned handle performs `RmcpClient::connect` and caches the client in
    /// the shared live map on `start()`. Consumer-shaped URIs have no
    /// producer lifecycle.
    fn lifecycle(&self) -> Option<Arc<dyn StepLifecycle>> {
        let server = match &self.operation {
            McpEndpointUri::Call { server, .. } | McpEndpointUri::Read { server, .. } => server,
            McpEndpointUri::Tool { .. } | McpEndpointUri::Resource { .. } => return None,
        };
        // Always `Some` for Call/Read (set by `create_endpoint`); defensive
        // for any future construction path.
        let remote = self.remote.as_ref()?;
        Some(Arc::new(McpProducerLifecycle::new(
            server.to_owned(),
            remote.clone(),
            Arc::clone(&self.live_servers),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Audit 2026-08-31 F5-4 (rc-a67at): every URI-echoing error path in
    // this module routes the raw URI through `masked` — query credentials
    // never survive into an error message.

    #[test]
    fn parse_error_masks_query_secrets() {
        // Undecodable percent-escape fails `parse_uri`; the echo must not
        // carry the sibling `password` value.
        let err = McpEndpointUri::parse("mcp:call?server=s&password=hunter2&x=%zz")
            .unwrap_err()
            .to_string();
        assert!(!err.contains("hunter2"), "secret leaked: {err}");
        assert!(err.contains("?[redacted]"), "sentinel missing: {err}");
    }

    #[test]
    fn unknown_path_error_masks_query_secrets() {
        let err = McpEndpointUri::parse("mcp:bad/path?password=hunter2")
            .unwrap_err()
            .to_string();
        assert!(!err.contains("hunter2"), "secret leaked: {err}");
        assert!(err.contains("?[redacted]"), "sentinel missing: {err}");
    }

    #[test]
    fn missing_schema_param_error_masks_query_secrets() {
        let err = McpEndpointUri::parse("mcp:myserver/tool/myname?password=hunter2")
            .unwrap_err()
            .to_string();
        assert!(!err.contains("hunter2"), "secret leaked: {err}");
        assert!(
            err.contains("schema"),
            "must still name the parameter: {err}"
        );
    }

    #[test]
    fn missing_required_param_error_masks_query_secrets() {
        // `call` without `tool`: `required_param` echoes the URI.
        let err = McpEndpointUri::parse("mcp:call?server=s&password=hunter2")
            .unwrap_err()
            .to_string();
        assert!(!err.contains("hunter2"), "secret leaked: {err}");
        assert!(err.contains("tool"), "must still name the parameter: {err}");
    }

    #[test]
    fn masked_fails_closed_on_authority_userinfo() {
        // An authority-shaped remainder carrying `@` renders wholesale as
        // `[redacted]` — nothing of it leaks.
        let rendered = masked("mcp:read?server=s&uri=http://user:pass@h/x");
        assert!(
            !rendered.contains("user:pass@"),
            "userinfo leaked: {rendered}"
        );
        assert_eq!(rendered, "[redacted]");
    }

    // ── Tool description/annotations metadata (Task 2.1) ──

    /// Percent-encode a query value exactly like the DSL lowering does.
    fn encode(value: &str) -> String {
        percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string()
    }

    fn tool_uri(extra: &str) -> String {
        let base = format!(
            "mcp:crm/tool/lookup?schema={}",
            encode(r#"{"type":"object"}"#)
        );
        if extra.is_empty() {
            base
        } else {
            format!("{base}&{extra}")
        }
    }

    #[test]
    fn endpoint_parses_declared_description_and_annotations() {
        let uri = tool_uri(&format!(
            "description={}&annotations={}",
            encode("Lookup a customer"),
            encode(r#"{"title":"Lookup","readOnlyHint":true}"#)
        ));

        let McpEndpointUri::Tool {
            description,
            annotations,
            ..
        } = McpEndpointUri::parse(&uri).expect("declared metadata must parse")
        else {
            panic!("expected a tool endpoint");
        };

        assert_eq!(description.as_deref(), Some("Lookup a customer"));
        assert_eq!(
            annotations,
            Some(McpToolAnnotationsSpec {
                title: Some("Lookup".to_string()),
                read_only_hint: Some(true),
                ..Default::default()
            })
        );
    }

    #[test]
    fn endpoint_rejects_unknown_annotation_key_in_uri() {
        let uri = tool_uri(&format!(
            "annotations={}",
            encode(r#"{"retriableHint":true}"#)
        ));

        let err = McpEndpointUri::parse(&uri)
            .expect_err("an unknown annotation key must fail the parse")
            .to_string();

        assert!(
            err.contains("retriableHint"),
            "error must name the offending key: {err}"
        );
        assert!(
            err.contains("mcp:crm/tool/lookup?[redacted]"),
            "error must carry the masked URI: {err}"
        );
    }

    #[test]
    fn endpoint_rejects_non_object_annotations_value() {
        // Serde's derived struct impl ALSO accepts a JSON sequence
        // (positional field order), so a hand-written URI could smuggle
        // `[null,true,null,null,null]` past the DSL's object-only contract.
        // The consumer must reject every non-object shape before the strict
        // struct deserialize runs.
        for (raw, kind) in [("[null,true,null,null,null]", "array"), ("\"x\"", "string")] {
            let uri = tool_uri(&format!("annotations={}", encode(raw)));

            let err = McpEndpointUri::parse(&uri)
                .expect_err("a non-object annotations value must fail the parse")
                .to_string();

            assert!(
                err.contains("annotations"),
                "error must name the annotations parameter: {err}"
            );
            assert!(
                err.contains("JSON object"),
                "error must state the object requirement: {err}"
            );
            assert!(
                err.contains(kind),
                "error must name the actual JSON kind ('{kind}'): {err}"
            );
            assert!(
                err.contains("mcp:crm/tool/lookup?[redacted]"),
                "error must carry the masked URI: {err}"
            );
            assert!(
                !err.contains("readOnlyHint"),
                "a positional array must never deserialize into a spec: {err}"
            );
        }
    }

    #[test]
    fn endpoint_rejects_duplicate_annotation_keys() {
        // `serde_json::Value` keeps only the LAST occurrence of a duplicate
        // key, so a Value-mediated typed parse never sees the earlier
        // invalid value: `{"readOnlyHint":"x","readOnlyHint":true}` collapsed
        // to `{"readOnlyHint":true}` and parsed clean. The typed deserialize
        // must stream the ORIGINAL raw string so the invalid string-for-bool
        // fails before the duplicate is reached.
        let uri = tool_uri(&format!(
            "annotations={}",
            encode(r#"{"readOnlyHint":"x","readOnlyHint":true}"#)
        ));

        let err = McpEndpointUri::parse(&uri)
            .expect_err("a duplicate-key annotations object with an invalid first value must fail")
            .to_string();

        assert!(
            err.contains("annotations"),
            "error must name the annotations parameter: {err}"
        );
        assert!(
            err.contains("mcp:crm/tool/lookup?[redacted]"),
            "error must carry the masked URI: {err}"
        );

        // No over-rejection: the same single-key value still parses.
        let good = tool_uri(&format!(
            "annotations={}",
            encode(r#"{"readOnlyHint":true}"#)
        ));
        let McpEndpointUri::Tool { annotations, .. } =
            McpEndpointUri::parse(&good).expect("a valid single-key annotations object must parse")
        else {
            panic!("expected a tool endpoint");
        };
        assert_eq!(annotations.and_then(|a| a.read_only_hint), Some(true));
    }

    #[test]
    fn endpoint_treats_absent_metadata_as_none() {
        let uri = tool_uri("");

        let McpEndpointUri::Tool {
            description,
            annotations,
            ..
        } = McpEndpointUri::parse(&uri).expect("metadata-less URI must parse")
        else {
            panic!("expected a tool endpoint");
        };

        assert_eq!(description, None);
        assert_eq!(annotations, None);
    }
}
