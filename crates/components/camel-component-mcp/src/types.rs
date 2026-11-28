//! Component-local MCP boundary types (Camel-shaped, adapter-agnostic).
//!
//! These are the types that cross the adapter boundary (ADR-0020): the
//! dispatch layer (Tasks 2.6/2.7) receives a route's answer through the
//! oneshot `reply` channel, and the consumer bridge (Task 2.4) sends it back.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

/// Strict, rmcp-free form of the MCP `ToolAnnotations` set.
///
/// Mirrors the DSL's `RouteDslMcpToolAnnotations` 1:1 (same five camelCase
/// keys). The JSON rides the lowered tool consumer URI's `annotations`
/// parameter percent-encoded; [`crate::endpoint::McpEndpointUri::parse`]
/// deserializes it with `deny_unknown_fields`, so any key outside the set is
/// an endpoint parse error naming that key — never silently dropped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct McpToolAnnotationsSpec {
    /// Human-readable title for the tool, intended for UI display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Whether the tool does not modify its environment; defaults to
    /// `false` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only_hint: Option<bool>,
    /// Whether the tool may perform destructive updates; meaningful only
    /// when `read_only_hint` is `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destructive_hint: Option<bool>,
    /// Whether repeated calls with the same arguments have no additional
    /// effect; meaningful only when `read_only_hint` is `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotent_hint: Option<bool>,
    /// Whether the tool interacts with an open world of external entities;
    /// defaults to `true` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_world_hint: Option<bool>,
}

/// Operator-declared metadata for one tool, assembled from the lowered
/// endpoint URI's optional `description`/`annotations` parameters.
///
/// Both fields are `None` when the route declares no metadata, which keeps
/// the metadata-less `tools/list` shape byte-identical to the pre-metadata
/// behaviour (no empty strings or empty annotation objects fabricated here).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToolMetadata {
    /// Free-form human-readable description advertised by `tools/list`.
    pub description: Option<String>,
    /// Optional behaviour hints advertised by `tools/list`.
    pub annotations: Option<McpToolAnnotationsSpec>,
}

/// Inbound HTTP request headers (name → value), lowercased names.
///
/// Carried from the wire into the dispatch payload so the route-level
/// `SecurityPolicy` evaluates credentials against the Exchange exactly as
/// camel-http routes do (the `AuthorizationHeader` source reads
/// `Authorization`). The names are lowercased (hyper normalization).
pub type McpRequestHeaders = HashMap<String, String>;

/// A tool-call invocation dispatched to a tool route.
///
/// Not `Clone`/`Sync` — the `oneshot::Sender` reply channel is neither.
pub struct McpToolInvocation {
    /// Tool name (route key).
    pub name: String,
    /// Tool arguments as a JSON value (validated against the input schema).
    pub arguments: serde_json::Value,
    /// Inbound HTTP request headers, set as Exchange input headers by the
    /// bridge before the pipeline (and its `SecurityPolicy`) runs.
    pub headers: McpRequestHeaders,
    /// Kernel-minted principal (Task 2.6): the adapter authenticates per
    /// invocation (`kernel_authenticate`) BEFORE dispatch; the bridge
    /// installs it as the Exchange's typed carrier via `install_carrier`
    /// so the route pipeline (and Task 2.9's dispatch check) sees a
    /// verified identity. `None` for Public plans and unregistered routes
    /// (pass-through, no extraction).
    pub principal: Option<camel_auth::AuthenticatedPrincipal>,
    /// One-shot reply channel carrying the route's [`McpToolResult`].
    pub reply: oneshot::Sender<McpToolResult>,
}

/// Manual `Debug` — the kernel-minted principal is a sealed type without
/// `Debug` (its contents never render); the presence bit is enough.
impl std::fmt::Debug for McpToolInvocation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpToolInvocation")
            .field("name", &self.name)
            .field("arguments", &self.arguments)
            .field("headers", &self.headers)
            .field(
                "principal",
                &self.principal.as_ref().map(|_| "<authenticated>"),
            )
            .field("reply", &"<oneshot>")
            .finish()
    }
}

/// The result of a tool invocation, returned by the tool route.
#[derive(Debug, Clone)]
pub struct McpToolResult {
    /// Tool output content as a JSON value.
    pub content: serde_json::Value,
    /// Structured failure signal: true when the tool route failed. Set by the
    /// bridge at the genuine failure sites only — never sniffed from
    /// `content` (a successful `{"error": null}` must stay success).
    pub is_error: bool,
}

/// A resource read dispatched to a resource route.
///
/// Not `Clone`/`Sync` — the `oneshot::Sender` reply channel is neither.
pub struct McpResourceRead {
    /// The declared MCP resource URI to read.
    pub uri: String,
    /// Inbound HTTP request headers, set as Exchange input headers by the
    /// bridge before the pipeline (and its `SecurityPolicy`) runs.
    pub headers: McpRequestHeaders,
    /// Kernel-minted principal (Task 2.6) — see
    /// [`McpToolInvocation::principal`].
    pub principal: Option<camel_auth::AuthenticatedPrincipal>,
    /// One-shot reply channel carrying the route's [`McpResource`].
    pub reply: oneshot::Sender<McpResource>,
}

/// Manual `Debug` — see [`McpToolInvocation`].
impl std::fmt::Debug for McpResourceRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpResourceRead")
            .field("uri", &self.uri)
            .field("headers", &self.headers)
            .field(
                "principal",
                &self.principal.as_ref().map(|_| "<authenticated>"),
            )
            .field("reply", &"<oneshot>")
            .finish()
    }
}

/// A resource returned by a resource route.
#[derive(Debug, Clone)]
pub struct McpResource {
    /// The resource URI this content belongs to.
    pub uri: String,
    /// Raw resource bytes.
    pub content: Vec<u8>,
    /// MIME type of the resource content.
    pub mime_type: String,
}
