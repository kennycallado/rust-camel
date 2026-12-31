//! MCP DSL block types (`mcp:` in YAML/JSON).
//!
//! The MCP block is the transport- and version-agnostic declaration of a named
//! MCP server (Consumer role) and the tools and resources it exposes. It is
//! structurally analogous to the `rest:` block — a plain AST that a later
//! lowering pass turns into `mcp:<server>/tool/<name>` and
//! `mcp:<server>/resource/<name>` consumer routes. The block owns its
//! listener configuration (spec: MCP listener ownership): `bind` always,
//! and `tls`/`max_tools`/`max_resources` when declared, flow to the runtime
//! as `mcp.declared.*` endpoint parameters on every lowered route, and ARE
//! the runtime values for the shared listener. Caps and TLS are
//! presence-based: the lowering emits a `mcp.declared.*` parameter ONLY
//! when the block declares the value, so "declared" stays distinguishable
//! from "defaulted" at the consumer merge (a defaulted cap must never
//! conflict with — or overwrite — a TOML-declared one). The DSL carries no
//! session or protocol-version keys to lower, so any such key in the block
//! is a parse error via `deny_unknown_fields`.

use camel_api::CamelError;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use serde::Serialize;
use std::collections::BTreeMap;

use crate::route_ast::{RouteDslRoute, RouteDslSecurityPolicy, RouteDslStep, ToStep};

fn non_empty_path<'de, D>(deserializer: D, field: &'static str) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let path = String::deserialize(deserializer)?;
    let path = path.trim();
    if path.is_empty() {
        return Err(serde::de::Error::custom(format!(
            "{field} must not be empty"
        )));
    }
    Ok(path.to_owned())
}

fn deserialize_cert_path<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    non_empty_path(deserializer, "cert_path")
}

fn deserialize_key_path<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    non_empty_path(deserializer, "key_path")
}

/// Reject blank-after-trim values but return the RAW string — unlike
/// `non_empty_path` (which trims), the runtime consumers of `bind`/`name`
/// (`SocketAddr` parse, `validate_mcp_name` charset) use the verbatim value,
/// so trimming here would silently accept padded values the runtime rejects.
fn non_blank_verbatim<'de, D>(deserializer: D, field: &'static str) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = String::deserialize(deserializer)?;
    if value.trim().is_empty() {
        return Err(serde::de::Error::custom(format!(
            "{field} must not be empty"
        )));
    }
    Ok(value)
}

fn deserialize_mcp_name<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    non_blank_verbatim(deserializer, "name")
}

/// Deserialize the MCP server `bind` — two layers (design.md D3):
///
/// 1. Blank rejection (bd rc-sghtz): a blank-after-trim value fails, the
///    verbatim string is kept (never trimmed).
/// 2. `SocketAddr` grammar mirror (bd rc-38iiz): the runtime consumer
///    parses the identical string with `std::net::SocketAddr::from_str`
///    (camel-component-mcp `config.rs`), so the load side runs the same
///    predicate and rejects non-literals (hostnames, portless addresses,
///    padded values) with the runtime's own message text — zero drift by
///    construction. This moves the padded-bind fate to load: same verdict
///    the consumer start gave, earlier.
///
/// Returns the ORIGINAL untrimmed string on success.
fn deserialize_mcp_bind<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = non_blank_verbatim(deserializer, "bind")?;
    if value.parse::<std::net::SocketAddr>().is_err() {
        return Err(serde::de::Error::custom(format!(
            "bind '{value}' is not an IP:port literal (hostnames are not allowed)"
        )));
    }
    Ok(value)
}

/// TLS certificate and private-key paths declared by an MCP DSL server.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslMcpTlsConfig {
    /// PEM-encoded server certificate chain.
    #[cfg_attr(feature = "schema", schemars(regex(pattern = r"\S")))]
    #[serde(deserialize_with = "deserialize_cert_path")]
    pub cert_path: String,
    /// PEM-encoded server private key.
    #[cfg_attr(feature = "schema", schemars(regex(pattern = r"\S")))]
    #[serde(deserialize_with = "deserialize_key_path")]
    pub key_path: String,
}

/// A top-level MCP block (`mcp:` in YAML/JSON).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslMcp {
    /// Named server (Consumer) declaration.
    pub server: RouteDslMcpServer,
    /// Tools this server exposes.
    #[serde(default)]
    pub tools: Vec<RouteDslMcpTool>,
    /// Resources this server exposes.
    #[serde(default)]
    pub resources: Vec<RouteDslMcpResource>,
}

/// Server-role (Consumer) declaration for one named MCP server inside a
/// `mcp:` block.
///
/// The block owns its listener configuration the way `rest:` does (spec: MCP
/// listener ownership): `bind` always, and `tls`/`max_tools`/`max_resources`
/// when declared, are lowered onto every route of the block as
/// `mcp.declared.*` endpoint parameters and ARE the runtime values for
/// listener construction/lookup. TOML `mcp.servers.<name>` must still carry
/// the entry (the `name` MUST match a `mcp.servers.<name>` key or consumer
/// start fails) and remains the source for keys with no DSL counterpart
/// (`allowed_hosts`, `security_policy`); a key declared by BOTH sides with
/// different values fails consumer start with an error naming both sources —
/// no DSL field is silently ignored, and silence is never a disagreement
/// (a cap declared by one side only is that side's value).
/// The `security_policy` field is a real `RouteDslSecurityPolicy` (parse-time
/// validated, mirroring the route field) and it DOES flow to the lowered
/// consumer routes — enforcement is route-level (camel-api `SecurityPolicy`),
/// the same mechanism camel-http routes use.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslMcpServer {
    /// Name of the server (referenced by lowered `mcp:<name>/...` routes).
    #[cfg_attr(feature = "schema", schemars(regex(pattern = r"^[A-Za-z0-9._-]+$")))]
    #[serde(deserialize_with = "deserialize_mcp_name")]
    pub name: String,
    /// Streamable-HTTP listen address (IP:port literal).
    #[cfg_attr(
        feature = "schema",
        schemars(regex(pattern = r"^((\d{1,3}\.){3}\d{1,3}|\[[0-9A-Fa-f:.]+\]):\d{1,5}$"))
    )]
    #[serde(deserialize_with = "deserialize_mcp_bind")]
    pub bind: String,
    /// Optional TLS configuration.
    #[serde(default)]
    pub tls: Option<RouteDslMcpTlsConfig>,
    /// Route-level authorization policy, propagated to every lowered route
    /// (tools AND resources). Evaluated per request against the carried
    /// HTTP headers; absent means no route-level policy (the TOML
    /// `security_policy` presence gate still applies fail-closed).
    #[serde(default)]
    pub security_policy: Option<RouteDslSecurityPolicy>,
    /// Maximum number of tools this server may register (`None` when the
    /// block declares no cap — the runtime default then applies, and the
    /// lowering emits no `max_tools` parameter so a TOML-declared cap is
    /// kept).
    #[serde(default)]
    pub max_tools: Option<usize>,
    /// Maximum number of resources this server may register (`None` when
    /// the block declares no cap).
    #[serde(default)]
    pub max_resources: Option<usize>,
}

/// A single MCP tool declaration, carrying its input JSON Schema.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslMcpTool {
    /// Tool name (referenced by the lowered `mcp:<server>/tool/<name>` route).
    #[cfg_attr(feature = "schema", schemars(regex(pattern = r"^[A-Za-z0-9._-]+$")))]
    #[serde(deserialize_with = "deserialize_mcp_name")]
    pub name: String,
    /// Input JSON Schema for the tool's arguments.
    pub input_schema: serde_json::Value,
    /// Endpoint URI to route the tool call to (e.g. `direct:out`).
    #[serde(default)]
    pub to: Option<String>,
    /// Child sub-pipeline steps.
    #[serde(default)]
    pub steps: Vec<RouteDslStep>,
    /// Free-form human-readable description advertised by `tools/list`
    /// (operator-facing tool metadata; absent means no description is
    /// emitted — never an empty string fabricated here).
    #[serde(default)]
    pub description: Option<String>,
    /// Optional MCP behaviour hints advertised by `tools/list`
    /// (operator-facing tool metadata; absent means no annotation object is
    /// emitted at all).
    #[serde(default, deserialize_with = "deserialize_tool_annotations")]
    pub annotations: Option<RouteDslMcpToolAnnotations>,
}

/// Deserialize a tool's `annotations` value as a mapping only.
///
/// Serde's derived struct impl ALSO accepts a JSON/YAML sequence (positional
/// field order), so the JSON authoring path would otherwise accept
/// `annotations: [null, true, null, null, null]` with `read_only_hint =
/// true`. Both formats must behave identically and fail closed, so only a
/// mapping is forwarded to the strict, typed map deserialize.
///
/// The value is NOT materialized through `serde_json::Value` first: that hop
/// is last-wins for duplicate keys, so `{"readOnlyHint": "x", "readOnlyHint":
/// true}` would reach typed validation already collapsed and load
/// successfully. Streaming the map keeps every entry visible (bd rc-9vdsr
/// holistic round 3).
///
/// An explicit null is accepted as absent: the published DSL JSON schema
/// renders this `Option` field as `anyOf [$ref, null]`, so `annotations:
/// null` is schema-valid and deserializes to `None` (indistinguishable from
/// an omitted key), matching `Option` semantics.
fn deserialize_tool_annotations<'de, D>(
    deserializer: D,
) -> Result<Option<RouteDslMcpToolAnnotations>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct AnnotationsFieldVisitor;

    impl<'de> serde::de::Visitor<'de> for AnnotationsFieldVisitor {
        type Value = Option<RouteDslMcpToolAnnotations>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a mapping of MCP tool annotation hints or null")
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(None)
        }

        fn visit_none<E>(self) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(None)
        }

        fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
        where
            A: serde::de::MapAccess<'de>,
        {
            RouteDslMcpToolAnnotations::deserialize(serde::de::value::MapAccessDeserializer::new(
                map,
            ))
            .map(Some)
        }

        fn visit_seq<A>(self, _seq: A) -> Result<Self::Value, A::Error>
        where
            A: serde::de::SeqAccess<'de>,
        {
            Err(serde::de::Error::custom(
                "annotations must be a JSON object/mapping, got a JSON array",
            ))
        }

        fn visit_bool<E>(self, _value: bool) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Err(serde::de::Error::custom(
                "annotations must be a JSON object/mapping, got a JSON boolean",
            ))
        }

        fn visit_i64<E>(self, _value: i64) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Err(serde::de::Error::custom(
                "annotations must be a JSON object/mapping, got a JSON number",
            ))
        }

        fn visit_u64<E>(self, _value: u64) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Err(serde::de::Error::custom(
                "annotations must be a JSON object/mapping, got a JSON number",
            ))
        }

        fn visit_f64<E>(self, _value: f64) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Err(serde::de::Error::custom(
                "annotations must be a JSON object/mapping, got a JSON number",
            ))
        }

        fn visit_str<E>(self, _value: &str) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Err(serde::de::Error::custom(
                "annotations must be a JSON object/mapping, got a JSON string",
            ))
        }

        fn visit_string<E>(self, _value: String) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Err(serde::de::Error::custom(
                "annotations must be a JSON object/mapping, got a JSON string",
            ))
        }
    }

    deserializer.deserialize_any(AnnotationsFieldVisitor)
}

/// Optional behaviour hints for an MCP tool, mirroring the MCP
/// `ToolAnnotations` set 1:1.
///
/// The honoured keys are exactly `title`, `readOnlyHint`,
/// `destructiveHint`, `idempotentHint` and `openWorldHint`; any other key is
/// a load error via `deny_unknown_fields` (never dropped or forwarded).
/// Every hint is optional: an undeclared hint stays `None` and is skipped on
/// serialization, so a declared-empty `annotations: {}` lowers to `{}` while
/// an absent `annotations` emits no parameter at all.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[cfg_attr(feature = "schema", schemars(deny_unknown_fields))]
#[derive(Serialize, Default, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RouteDslMcpToolAnnotations {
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

/// Hand-written `Deserialize` for the annotation map (bd rc-9vdsr holistic
/// round 3).
///
/// The derived struct impl accepts maps AND positional sequences, and it
/// cannot fail closed on duplicate keys once the value has been materialized
/// into a `serde_json::Value` (last-wins): an invalid entry would be silently
/// overwritten by a later valid duplicate before typed validation ever sees
/// it. Reading every entry through its concrete type refuses the first
/// invalid entry, which matches what the endpoint path already does (it
/// streams the original raw `annotations=` string). Only a mapping is
/// accepted here; `null` is resolved by the field wrapper
/// `deserialize_tool_annotations`.
///
/// Every member is streamed as `Option<_>`, so a member-level `null`
/// (`{"readOnlyHint": null}`) deserializes as absent (`None`), matching the
/// published schema's `anyOf [<type>, null]` for each member and the
/// whole-field null handling in `deserialize_tool_annotations`. Invalid
/// values fail at the first read (no later duplicate can launder them), and
/// a repeated key is itself an error (`duplicate field \`readOnlyHint\``),
/// matching the endpoint's derive-based parse rather than silently
/// overwriting the earlier value (last-wins).
impl<'de> Deserialize<'de> for RouteDslMcpToolAnnotations {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct AnnotationsVisitor;

        impl<'de> serde::de::Visitor<'de> for AnnotationsVisitor {
            type Value = RouteDslMcpToolAnnotations;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a mapping of MCP tool annotation hints")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                // The honoured annotation set is closed: every other key is
                // a load error naming the key.
                const FIELDS: &[&str] = &[
                    "title",
                    "readOnlyHint",
                    "destructiveHint",
                    "idempotentHint",
                    "openWorldHint",
                ];
                // Which of the five closed keys have already been consumed:
                // a repeated key is an error, mirroring the endpoint's
                // derive-based parse (`duplicate field \`readOnlyHint\``)
                // instead of silently overwriting the earlier value.
                let mut seen_title = false;
                let mut seen_read_only_hint = false;
                let mut seen_destructive_hint = false;
                let mut seen_idempotent_hint = false;
                let mut seen_open_world_hint = false;
                let mut annotations = RouteDslMcpToolAnnotations::default();
                while let Some(key) = map.next_key::<String>()? {
                    // Each member streams as `Option<_>` so a member-level
                    // `null` deserializes as absent (`None`), mirroring the
                    // whole-field null handling in
                    // `deserialize_tool_annotations` and the published
                    // schema's `anyOf [<type>, null]`. A wrong non-null type
                    // still fails at that entry.
                    match key.as_str() {
                        "title" => {
                            if seen_title {
                                return Err(serde::de::Error::duplicate_field("title"));
                            }
                            seen_title = true;
                            annotations.title = map.next_value::<Option<String>>()?;
                        }
                        "readOnlyHint" => {
                            if seen_read_only_hint {
                                return Err(serde::de::Error::duplicate_field("readOnlyHint"));
                            }
                            seen_read_only_hint = true;
                            annotations.read_only_hint = map.next_value::<Option<bool>>()?;
                        }
                        "destructiveHint" => {
                            if seen_destructive_hint {
                                return Err(serde::de::Error::duplicate_field("destructiveHint"));
                            }
                            seen_destructive_hint = true;
                            annotations.destructive_hint = map.next_value::<Option<bool>>()?;
                        }
                        "idempotentHint" => {
                            if seen_idempotent_hint {
                                return Err(serde::de::Error::duplicate_field("idempotentHint"));
                            }
                            seen_idempotent_hint = true;
                            annotations.idempotent_hint = map.next_value::<Option<bool>>()?;
                        }
                        "openWorldHint" => {
                            if seen_open_world_hint {
                                return Err(serde::de::Error::duplicate_field("openWorldHint"));
                            }
                            seen_open_world_hint = true;
                            annotations.open_world_hint = map.next_value::<Option<bool>>()?;
                        }
                        other => return Err(serde::de::Error::unknown_field(other, FIELDS)),
                    }
                }
                Ok(annotations)
            }
        }

        deserializer.deserialize_map(AnnotationsVisitor)
    }
}

/// A single MCP resource declaration, carrying its MCP resource URI.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslMcpResource {
    /// Resource name (referenced by the lowered `mcp:<server>/resource/<name>` route).
    #[cfg_attr(feature = "schema", schemars(regex(pattern = r"^[A-Za-z0-9._-]+$")))]
    #[serde(deserialize_with = "deserialize_mcp_name")]
    pub name: String,
    /// The MCP resource URI (operator config, e.g. `crm://customers`).
    pub uri: String,
    /// Endpoint URI to route the resource read to (e.g. `direct:mirror`).
    #[serde(default)]
    pub to: Option<String>,
    /// Child sub-pipeline steps.
    #[serde(default)]
    pub steps: Vec<RouteDslStep>,
}

/// Validate an MCP server/tool/resource name against the closed charset
/// `[A-Za-z0-9._-]+` (bd rc-ap58).
///
/// Names travel verbatim into the lowered `mcp:<server>/tool/<name>` and
/// `mcp:<server>/resource/<name>` URI path segments — they are NOT
/// percent-encoded (only the schema and resource-URI query values are). A `?`
/// would silently truncate the URI and can shadow the `schema` param; a `/`
/// breaks the `<server>/<kind>/<name>` segment shape and fails consumer start
/// late. Rejecting at lowering names the offending key.
fn validate_mcp_name(kind: &str, name: &str) -> Result<(), CamelError> {
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if valid {
        Ok(())
    } else {
        Err(CamelError::RouteError(format!(
            "mcp {kind} name '{name}' is invalid: names must match [A-Za-z0-9._-]+ — \
             a '?' truncates the lowered URI and can shadow the schema param; a '/' \
             breaks the <server>/<kind>/<name> segment shape"
        )))
    }
}

/// Resolve the effective pipeline steps for an MCP tool/resource: `to` is
/// the single-endpoint shorthand, expanded to one `To` step exactly like
/// rest's `lower_operation` does; `steps` is the explicit pipeline and is
/// carried verbatim (no forking or wrapping). Declaring both is a lowering
/// error; neither is the identity default (an empty pipeline).
fn effective_steps(
    kind: &str,
    name: &str,
    to: &Option<String>,
    steps: &[RouteDslStep],
) -> Result<Vec<RouteDslStep>, CamelError> {
    match (to.as_ref(), steps.is_empty()) {
        (Some(_), false) => Err(CamelError::RouteError(format!(
            "mcp {kind} '{name}' cannot have both 'to' and 'steps'"
        ))),
        (Some(to), true) => Ok(vec![RouteDslStep::To(ToStep {
            to: to.clone(),
            parameters: BTreeMap::new(),
        })]),
        (None, _) => Ok(steps.to_vec()),
    }
}

/// Validate a tool's `input_schema` shape with the consumer's own predicate
/// (bd rc-ap58). The runtime rejects a decoded `schema` parameter that is
/// not a JSON object (`camel-component-mcp/src/endpoint.rs`,
/// `!input_schema.is_object()`); lowering runs the identical predicate so
/// the failure moves to parse time with the same verdict — and NO stricter
/// grammar: any JSON object passes, exactly what the consumer accepts.
fn validate_tool_input_schema(
    tool_name: &str,
    schema: &serde_json::Value,
) -> Result<(), CamelError> {
    let kind = match schema {
        serde_json::Value::Object(_) => return Ok(()),
        serde_json::Value::Array(_) => "array",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::Bool(_) => "boolean",
        serde_json::Value::Null => "null",
    };
    Err(CamelError::RouteError(format!(
        "mcp tool '{tool_name}' input_schema is invalid: must be a JSON object, \
         got a JSON {kind}"
    )))
}

/// Build the `mcp.declared.*` endpoint-parameter suffix carrying the block's
/// listener declaration (`bind`/`tls`/caps) — the DSL lowering channel the
/// consumer start merges into the TOML server config (spec: MCP listener
/// ownership). `bind` is always emitted; caps and TLS are presence-based (a
/// parameter is emitted ONLY when the block declares the value, so
/// "declared" stays distinguishable from "defaulted" at the consumer merge).
/// Values are percent-encoded like every other lowered parameter.
fn declared_params(server: &RouteDslMcpServer) -> String {
    let mut out = format!(
        "&mcp.declared.bind={}",
        utf8_percent_encode(&server.bind, NON_ALPHANUMERIC),
    );
    if let Some(max_tools) = server.max_tools {
        out.push_str(&format!("&mcp.declared.max_tools={max_tools}"));
    }
    if let Some(max_resources) = server.max_resources {
        out.push_str(&format!("&mcp.declared.max_resources={max_resources}"));
    }
    if let Some(tls) = &server.tls {
        out.push_str(&format!(
            "&mcp.declared.tls.cert_path={}&mcp.declared.tls.key_path={}",
            utf8_percent_encode(&tls.cert_path, NON_ALPHANUMERIC),
            utf8_percent_encode(&tls.key_path, NON_ALPHANUMERIC),
        ));
    }
    out
}

/// Build the presence-based tool-metadata suffix (`description`,
/// `annotations`) for a lowered tool route. A parameter is emitted ONLY when
/// the tool declares the field, so metadata-less tools keep the exact
/// pre-change URI shape. Values are percent-encoded like every other lowered
/// parameter; an undeclared hint inside `annotations` never serializes as
/// `null`, while a declared-empty `annotations: {}` rides as `{}`.
fn tool_metadata_params(tool: &RouteDslMcpTool) -> Result<String, CamelError> {
    let mut out = String::new();
    if let Some(description) = &tool.description {
        out.push_str(&format!(
            "&description={}",
            utf8_percent_encode(description, NON_ALPHANUMERIC),
        ));
    }
    if let Some(annotations) = &tool.annotations {
        let json = serde_json::to_string(annotations).map_err(|err| {
            CamelError::RouteError(format!(
                "mcp tool '{}' annotations could not be serialized: {err}",
                tool.name
            ))
        })?;
        out.push_str(&format!(
            "&annotations={}",
            utf8_percent_encode(&json, NON_ALPHANUMERIC),
        ));
    }
    Ok(out)
}

/// Lower ALL MCP blocks in a document into consumer route entries.
///
/// Each tool becomes a `mcp:<server>/tool/<name>?schema=<URL-encoded schema>`
/// consumer route and each resource becomes a
/// `mcp:<server>/resource/<name>?uri=<URL-encoded resource URI>` consumer
/// route. The schema and resource URI travel on the URI's query params — the
/// same structural choice `rest.rs` makes putting `httpMethod` in the `from`
/// query — never as Exchange headers or body content (the schema is operator
/// config, not wire content). The block's listener declaration
/// (`bind`/`tls`/caps) rides the same channel as `mcp.declared.*`
/// parameters so consumer start can enforce DSL listener ownership.
pub fn lower_all_mcp_to_routes(blocks: &[RouteDslMcp]) -> Result<Vec<RouteDslRoute>, CamelError> {
    let mut routes = Vec::new();

    for block in blocks {
        validate_mcp_name("server", &block.server.name)?;
        let security_policy = block.server.security_policy.clone();
        let declared = declared_params(&block.server);
        for tool in &block.tools {
            validate_mcp_name("tool", &tool.name)?;
            validate_tool_input_schema(&tool.name, &tool.input_schema)?;
            let schema =
                utf8_percent_encode(&tool.input_schema.to_string(), NON_ALPHANUMERIC).to_string();
            let metadata = tool_metadata_params(tool)?;
            let from = format!(
                "mcp:{}/tool/{}?schema={schema}{metadata}{declared}",
                block.server.name, tool.name
            );
            routes.push(consumer_route(
                &format!("mcp-{}-tool-{}", block.server.name, tool.name),
                from,
                security_policy.clone(),
                effective_steps("tool", &tool.name, &tool.to, &tool.steps)?,
            ));
        }
        for resource in &block.resources {
            validate_mcp_name("resource", &resource.name)?;
            let uri = utf8_percent_encode(&resource.uri, NON_ALPHANUMERIC).to_string();
            let from = format!(
                "mcp:{}/resource/{}?uri={uri}{declared}",
                block.server.name, resource.name
            );
            routes.push(consumer_route(
                &format!("mcp-{}-resource-{}", block.server.name, resource.name),
                from,
                security_policy.clone(),
                effective_steps("resource", &resource.name, &resource.to, &resource.steps)?,
            ));
        }
    }

    Ok(routes)
}

/// Expand MCP blocks into consumer route entries and append them to `routes`.
/// Shared by the YAML and JSON parsers so both run the MCP lowering on every
/// parse path. No-op when there are no MCP blocks.
pub fn expand_mcp_into(
    routes: &mut Vec<RouteDslRoute>,
    blocks: &[RouteDslMcp],
) -> Result<(), CamelError> {
    if blocks.is_empty() {
        return Ok(());
    }
    let lowered = lower_all_mcp_to_routes(blocks)?;
    routes.extend(lowered);
    Ok(())
}

/// Build a consumer-shaped `RouteDslRoute` carrying the effective pipeline
/// steps — the MCP consumer registers the tool/resource on the shared
/// listener and submits the tool call/read into the route pipeline as the
/// route's input. The block's server `security_policy` (when present) rides
/// on every lowered route so enforcement is route-level, not block-level.
fn consumer_route(
    id: &str,
    from: String,
    security_policy: Option<RouteDslSecurityPolicy>,
    steps: Vec<RouteDslStep>,
) -> RouteDslRoute {
    RouteDslRoute {
        id: id.to_string(),
        from,
        parameters: BTreeMap::new(),
        steps,
        auto_startup: true,
        startup_order: 0,
        sequential: false,
        concurrent: None,
        error_handler: None,
        circuit_breaker: None,
        security_policy,
        on_complete: None,
        on_failure: None,
        http_error_mapping: None,
        trace: None,
    }
}

#[cfg(test)]
mod tests {
    // serde_yml migrated to noyalib (compat-serde-yaml shim) — closes
    // RUSTSEC-2025-0068. Module alias preserves call-site paths byte-for-byte.
    use noyalib::compat::serde_yaml as serde_yml;

    use super::*;
    use crate::route_ast::{RouteDslRoute, RouteDslRoutes, SetHeaderData, SetHeaderStep};

    #[test]
    fn parse_mcp_block_from_yaml() {
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
      security_policy:
        roles: [admin]
    tools:
      - name: lookup
        input_schema:
          type: object
          properties:
            id:
              type: string
          required: [id]
    resources:
      - name: customers
        uri: crm://customers
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        assert_eq!(parsed.mcp.len(), 1);
        let mcp = &parsed.mcp[0];

        assert_eq!(mcp.server.name, "crm");
        assert_eq!(mcp.server.bind, "127.0.0.1:9100");
        assert_eq!(
            mcp.server
                .security_policy
                .as_ref()
                .and_then(|sp| sp.roles.clone()),
            Some(vec!["admin".to_string()])
        );
        assert!(mcp.server.tls.is_none());

        assert_eq!(mcp.tools.len(), 1);
        let tool = &mcp.tools[0];
        assert_eq!(tool.name, "lookup");
        assert_eq!(
            tool.input_schema,
            serde_json::json!({
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            })
        );

        assert_eq!(mcp.resources.len(), 1);
        let resource = &mcp.resources[0];
        assert_eq!(resource.name, "customers");
        assert_eq!(resource.uri, "crm://customers");
    }

    #[test]
    fn unknown_server_key_rejected() {
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
      session: true
"#;
        let result = serde_yml::from_str::<RouteDslRoutes>(yaml);
        assert!(result.is_err(), "session key must be rejected");
    }

    #[test]
    fn caps_default_to_none() {
        // A block with no cap keys parses to `None` caps — "declared" must
        // stay distinguishable from "defaulted" (the 128 default is applied
        // by the runtime after the TOML/DSL merge, never fabricated here).
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        let mcp = &parsed.mcp[0];
        assert_eq!(mcp.server.max_tools, None);
        assert_eq!(mcp.server.max_resources, None);
        assert!(mcp.tools.is_empty());
        assert!(mcp.resources.is_empty());
    }

    #[test]
    fn dsl_tls_block_parses_typed() {
        // A `tls:` DSL block parses to the typed shape (cert/key paths,
        // trimmed non-empty at deserialize) — Task 2.3 review follow-up.
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
      tls:
        cert_path: /etc/certs/crm.pem
        key_path: /etc/certs/crm-key.pem
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        let tls = parsed.mcp[0]
            .server
            .tls
            .as_ref()
            .expect("tls block must parse to Some");
        assert_eq!(tls.cert_path, "/etc/certs/crm.pem");
        assert_eq!(tls.key_path, "/etc/certs/crm-key.pem");
    }

    // ── Carried mandatory minors from 3.1 review (deny_unknown_fields pins) ──

    #[test]
    fn initialize_at_block_level_rejected() {
        // `initialize:` beside `server:` at block top level must be a parse
        // error — the DSL carries no session/protocol-version keys (block
        // docstring). Pins deny_unknown_fields beyond the server level.
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    initialize: true
"#;
        let result = serde_yml::from_str::<RouteDslRoutes>(yaml);
        assert!(
            result.is_err(),
            "initialize key at block level must be rejected"
        );
    }

    #[test]
    fn unknown_tool_key_rejected() {
        // An unknown key inside a tool entry must be a parse error — pins
        // deny_unknown_fields on RouteDslMcpTool.
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    tools:
      - name: lookup
        input_schema:
          type: object
        session: true
"#;
        let result = serde_yml::from_str::<RouteDslRoutes>(yaml);
        assert!(
            result.is_err(),
            "unknown key inside a tool must be rejected"
        );
    }

    // ── Lowering tests (Task 3.2) ──

    fn make_block() -> RouteDslMcp {
        RouteDslMcp {
            server: RouteDslMcpServer {
                name: "crm".to_string(),
                bind: "127.0.0.1:9100".to_string(),
                tls: None,
                security_policy: None,
                max_tools: None,
                max_resources: None,
            },
            tools: vec![],
            resources: vec![],
        }
    }

    fn make_existing_route() -> RouteDslRoute {
        RouteDslRoute {
            id: "existing".to_string(),
            from: "direct:existing".to_string(),
            parameters: BTreeMap::new(),
            steps: vec![],
            auto_startup: true,
            startup_order: 0,
            sequential: false,
            concurrent: None,
            error_handler: None,
            circuit_breaker: None,
            security_policy: None,
            on_complete: None,
            on_failure: None,
            http_error_mapping: None,
            trace: None,
        }
    }

    #[test]
    fn dsl_block_lowers_to_consumer_routes() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": { "id": { "type": "string" } },
            "required": ["id"]
        });
        let mut block = make_block();
        block.tools = vec![RouteDslMcpTool {
            name: "lookup".to_string(),
            input_schema: schema.clone(),
            to: None,
            steps: Vec::new(),
            description: None,
            annotations: None,
        }];

        let routes = lower_all_mcp_to_routes(&[block]).unwrap();
        let tool_route = routes
            .iter()
            .find(|r| r.from.starts_with("mcp:crm/tool/lookup?schema="))
            .expect("tool consumer route must be present");

        // The schema query param URL-decodes back to the declared schema
        // (the declared-params suffix behind the first `&` is not part of
        // the schema value).
        let encoded = tool_route
            .from
            .strip_prefix("mcp:crm/tool/lookup?schema=")
            .unwrap()
            .split('&')
            .next()
            .unwrap();
        let decoded = percent_encoding::percent_decode_str(encoded)
            .decode_utf8()
            .unwrap()
            .to_string();
        assert_eq!(decoded, schema.to_string());
    }

    #[test]
    fn lowering_carries_declared_params() {
        // The listener declaration rides the lowered from-URI as
        // `mcp.declared.*` parameters (percent-encoded values) — the channel
        // consumer start consumes for DSL listener ownership. Without this
        // pin a lowering regression could silently drop the declaration and
        // the block would fall back to TOML-only behavior.
        let mut block = make_block();
        block.server.bind = "127.0.0.1:9100".to_string();
        block.server.tls = Some(RouteDslMcpTlsConfig {
            cert_path: "/etc/certs/crm.pem".to_string(),
            key_path: "/etc/certs/crm-key.pem".to_string(),
        });
        block.server.max_tools = Some(200);
        block.server.max_resources = Some(64);
        block.tools = vec![RouteDslMcpTool {
            name: "lookup".to_string(),
            input_schema: serde_json::json!({ "type": "object" }),
            to: None,
            steps: Vec::new(),
            description: None,
            annotations: None,
        }];

        let routes = lower_all_mcp_to_routes(&[block]).unwrap();
        let from = &routes[0].from;
        // Decode round-trip instead of pinning the exact escape set: every
        // declared value must survive the URI encoding intact.
        let declared_value = |name: &str| {
            from.split('&')
                .find(|pair| pair.starts_with(name))
                .and_then(|pair| pair.split_once('='))
                .map(|(_, value)| {
                    percent_encoding::percent_decode_str(value)
                        .decode_utf8()
                        .unwrap()
                        .to_string()
                })
        };
        assert_eq!(
            declared_value("mcp.declared.bind").as_deref(),
            Some("127.0.0.1:9100"),
            "declared bind must ride the from-URI, got: {from}"
        );
        assert_eq!(
            declared_value("mcp.declared.max_tools").as_deref(),
            Some("200"),
            "declared max_tools must ride the from-URI, got: {from}"
        );
        assert_eq!(
            declared_value("mcp.declared.max_resources").as_deref(),
            Some("64"),
            "declared max_resources must ride the from-URI, got: {from}"
        );
        assert_eq!(
            declared_value("mcp.declared.tls.cert_path").as_deref(),
            Some("/etc/certs/crm.pem"),
            "declared tls cert path must ride the from-URI, got: {from}"
        );
        assert_eq!(
            declared_value("mcp.declared.tls.key_path").as_deref(),
            Some("/etc/certs/crm-key.pem"),
            "declared tls key path must ride the from-URI, got: {from}"
        );
    }

    #[test]
    fn resource_lowers_with_uri() {
        let mut block = make_block();
        block.resources = vec![RouteDslMcpResource {
            name: "customers".to_string(),
            uri: "crm://customers".to_string(),
            to: None,
            steps: Vec::new(),
        }];

        let routes = lower_all_mcp_to_routes(&[block]).unwrap();
        let resource_route = routes
            .iter()
            .find(|r| r.from.starts_with("mcp:crm/resource/customers?uri="))
            .expect("resource consumer route must be present");

        let encoded = resource_route
            .from
            .strip_prefix("mcp:crm/resource/customers?uri=")
            .unwrap()
            .split('&')
            .next()
            .unwrap();
        // The resource URI must be percent-encoded (non-alphanumerics escaped),
        // then decode back to the declared operator-config URI.
        assert!(
            encoded.contains('%'),
            "uri must be percent-encoded, got: {encoded}"
        );
        let decoded = percent_encoding::percent_decode_str(encoded)
            .decode_utf8()
            .unwrap()
            .to_string();
        assert_eq!(decoded, "crm://customers");
    }

    #[test]
    fn name_with_invalid_charset_rejected() {
        // A tool name carrying '?' would truncate the lowered URI (and can
        // shadow the `schema` param); '/' breaks the segment shape. Lowering
        // must reject it, naming the offending key (bd rc-ap58).
        let mut block = make_block();
        block.tools = vec![RouteDslMcpTool {
            name: "bad?name".to_string(),
            input_schema: serde_json::json!({ "type": "object" }),
            to: None,
            steps: Vec::new(),
            description: None,
            annotations: None,
        }];
        let err = lower_all_mcp_to_routes(&[block])
            .err()
            .expect("tool name with '?' must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("bad?name"),
            "error must name the offending key, got: {msg}"
        );
    }

    #[test]
    fn schema_not_in_headers_or_body() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": { "id": { "type": "string" } },
            "required": ["id"]
        });
        let mut block = make_block();
        block.tools = vec![RouteDslMcpTool {
            name: "lookup".to_string(),
            input_schema: schema.clone(),
            to: None,
            steps: Vec::new(),
            description: None,
            annotations: None,
        }];

        let routes = lower_all_mcp_to_routes(&[block]).unwrap();
        let route = &routes[0];
        // The schema lives in operator config (the from-URI query), never on
        // the wire as an Exchange header or body template step.
        let schema_str = schema.to_string();
        assert!(
            route
                .steps
                .iter()
                .all(|s| !format!("{s:?}").contains(&schema_str)),
            "schema value must not leak into any header or body step"
        );
    }

    #[test]
    fn expand_mcp_into_appends_to_routes() {
        let mut routes = vec![make_existing_route()];
        let mut block = make_block();
        block.tools = vec![RouteDslMcpTool {
            name: "lookup".to_string(),
            input_schema: serde_json::json!({ "type": "object" }),
            to: None,
            steps: Vec::new(),
            description: None,
            annotations: None,
        }];
        block.resources = vec![RouteDslMcpResource {
            name: "customers".to_string(),
            uri: "crm://customers".to_string(),
            to: None,
            steps: Vec::new(),
        }];

        expand_mcp_into(&mut routes, &[block]).unwrap();

        // Existing route + one tool route + one resource route.
        assert_eq!(routes.len(), 3);
        assert_eq!(routes[0].id, "existing");
        assert!(
            routes
                .iter()
                .any(|r| r.from.starts_with("mcp:crm/tool/lookup?"))
        );
        assert!(
            routes
                .iter()
                .any(|r| r.from.starts_with("mcp:crm/resource/customers?"))
        );
    }

    #[test]
    fn expand_mcp_into_is_noop_for_empty() {
        let mut routes = vec![make_existing_route()];
        let len = routes.len();
        expand_mcp_into(&mut routes, &[]).unwrap();
        assert_eq!(routes.len(), len, "existing routes must be untouched");
        assert!(lower_all_mcp_to_routes(&[]).unwrap().is_empty());
    }

    #[test]
    fn dsl_policy_propagates_to_lowered_routes() {
        let policy = RouteDslSecurityPolicy {
            roles: Some(vec!["mcp-client".to_string()]),
            scopes: None,
            all_required: None,
            r#ref: None,
            wasm: None,
            config: None,
            permission: None,
            credential_sources: None,
            provider: None,
            audiences: None,
        };
        let mut block = make_block();
        block.server.security_policy = Some(policy);
        block.tools = vec![RouteDslMcpTool {
            name: "lookup".to_string(),
            input_schema: serde_json::json!({ "type": "object" }),
            to: None,
            steps: Vec::new(),
            description: None,
            annotations: None,
        }];
        block.resources = vec![RouteDslMcpResource {
            name: "customers".to_string(),
            uri: "crm://customers".to_string(),
            to: None,
            steps: Vec::new(),
        }];

        let routes = lower_all_mcp_to_routes(&[block]).unwrap();
        // One tool route + one resource route, each carrying the block policy.
        assert_eq!(routes.len(), 2);
        for route in &routes {
            let sp = route
                .security_policy
                .as_ref()
                .expect("every lowered route must carry the block policy");
            assert_eq!(
                sp.roles,
                Some(vec!["mcp-client".to_string()]),
                "lowered route '{}' must carry the roles policy",
                route.id
            );
        }
        assert!(
            routes
                .iter()
                .any(|r| r.from.starts_with("mcp:crm/tool/lookup?")),
            "the tool route must be present"
        );
        assert!(
            routes
                .iter()
                .any(|r| r.from.starts_with("mcp:crm/resource/customers?")),
            "the resource route must be present"
        );
    }

    // ── Blank bind/name rejection at load (bd rc-sghtz) ──

    #[test]
    fn blank_server_name_rejected_at_load() {
        let yaml = r#"
mcp:
  - server:
      name: ""
      bind: 127.0.0.1:9100
"#;
        let err = serde_yml::from_str::<RouteDslRoutes>(yaml)
            .err()
            .expect("blank server name must be rejected at load");
        assert!(
            err.to_string().contains("name must not be empty"),
            "error must name the blank field, got: {err}"
        );
    }

    #[test]
    fn blank_server_bind_whitespace_rejected_at_load() {
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: "   "
"#;
        let err = serde_yml::from_str::<RouteDslRoutes>(yaml)
            .err()
            .expect("whitespace-only server bind must be rejected at load");
        assert!(
            err.to_string().contains("bind must not be empty"),
            "error must name the blank field, got: {err}"
        );
    }

    #[test]
    fn blank_tool_and_resource_names_rejected_at_load() {
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    tools:
      - name: ""
        input_schema:
          type: object
    resources:
      - name: "  "
        uri: crm://customers
"#;
        let err = serde_yml::from_str::<RouteDslRoutes>(yaml)
            .err()
            .expect("blank tool/resource names must be rejected at load");
        assert!(
            err.to_string().contains("name must not be empty"),
            "error must name the blank field, got: {err}"
        );
    }

    #[test]
    fn padded_name_loads_verbatim_and_padded_bind_rejected_at_load() {
        // Two fates, split by field (design.md D4):
        // - Padded NAME still loads verbatim (rc-sghtz): the runtime
        //   charset consumes the raw string, so trimming at deserialize
        //   would silently accept values lowering rejects.
        // - Padded BIND moved fate in rc-38iiz: the load side now runs
        //   the runtime's own `SocketAddr` parse, so `" 127.0.0.1:9100 "`
        //   fails at DSL load with the runtime's message — same verdict
        //   consumer start used to give, earlier.
        let yaml = r#"
mcp:
  - server:
      name: " crm "
      bind: 127.0.0.1:9100
"#;
        let parsed: RouteDslRoutes =
            serde_yml::from_str(yaml).expect("padded non-blank name must still parse");
        assert_eq!(parsed.mcp[0].server.name, " crm ");

        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: " 127.0.0.1:9100 "
"#;
        let err = serde_yml::from_str::<RouteDslRoutes>(yaml)
            .err()
            .expect("padded bind must be rejected at load (rc-38iiz fate move)");
        assert!(
            err.to_string().contains("not an IP:port literal"),
            "error must carry the runtime's message, got: {err}"
        );
    }

    // ── Bind grammar mirror at load (bd rc-38iiz) ──

    #[test]
    fn bind_grammar_hostname_rejected_at_load() {
        // The runtime consumer rejects hostname binds (`SocketAddr` parse
        // in config.rs `validate_server_policy`); the load side runs the
        // same predicate with the runtime's message — exact mirror, zero
        // drift.
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: localhost:9100
"#;
        let err = serde_yml::from_str::<RouteDslRoutes>(yaml)
            .err()
            .expect("hostname bind must be rejected at load");
        assert!(
            err.to_string().contains("not an IP:port literal"),
            "error must carry the runtime's message, got: {err}"
        );
    }

    #[test]
    fn bind_grammar_portless_rejected_at_load() {
        // A portless address is not a `SocketAddr` literal — same
        // rejection shape as the hostname case.
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: "127.0.0.1"
"#;
        let err = serde_yml::from_str::<RouteDslRoutes>(yaml)
            .err()
            .expect("portless bind must be rejected at load");
        assert!(
            err.to_string().contains("not an IP:port literal"),
            "error must carry the runtime's message, got: {err}"
        );
    }

    #[test]
    fn bind_v6_literal_loads_verbatim() {
        // Bracketed IPv6 literals are valid `SocketAddr` strings and must
        // load byte-equal (verbatim contract unchanged for valid binds).
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: "[::1]:9100"
"#;
        let parsed: RouteDslRoutes =
            serde_yml::from_str(yaml).expect("bracketed v6 literal must parse");
        assert_eq!(parsed.mcp[0].server.bind, "[::1]:9100");
    }

    #[test]
    fn blank_name_still_rejected_at_lowering() {
        // Lowering is untouched by the load-time fix: a blank name injected
        // past serde (struct built directly) must still fail the charset
        // validation, naming the offending key.
        let mut block = make_block();
        block.server.name = String::new();
        block.tools = vec![RouteDslMcpTool {
            name: "lookup".to_string(),
            input_schema: serde_json::json!({ "type": "object" }),
            to: None,
            steps: Vec::new(),
            description: None,
            annotations: None,
        }];
        let err = lower_all_mcp_to_routes(&[block])
            .err()
            .expect("blank server name must still be rejected at lowering");
        let msg = err.to_string();
        assert!(
            msg.contains("name") && msg.contains("invalid"),
            "lowering error must name the invalid value, got: {msg}"
        );
    }

    // ── input_schema object-ness at lowering (bd rc-ap58) ──

    #[test]
    fn input_schema_non_object_kinds_rejected_at_lowering() {
        // Every non-object JSON kind must fail at lowering with an error
        // naming the tool, the object requirement and the actual kind —
        // the same predicate the consumer applies at start (endpoint.rs
        // `is_object`), applied earlier (bd rc-ap58).
        let cases = vec![
            (serde_json::json!("not an object"), "string"),
            (serde_json::json!([1, 2]), "array"),
            (serde_json::json!(7), "number"),
            (serde_json::json!(true), "boolean"),
            (serde_json::json!(null), "null"),
        ];
        for (schema, kind) in cases {
            let mut block = make_block();
            block.tools = vec![RouteDslMcpTool {
                name: "lookup".to_string(),
                input_schema: schema,
                to: None,
                steps: Vec::new(),
                description: None,
                annotations: None,
            }];
            let err = lower_all_mcp_to_routes(&[block])
                .err()
                .unwrap_or_else(|| panic!("{kind} input_schema must be rejected at lowering"));
            let msg = err.to_string();
            assert!(
                msg.contains("lookup")
                    && msg.contains("must be a JSON object")
                    && msg.contains(kind),
                "error must name the tool, the object requirement and the kind '{kind}', got: {msg}"
            );
        }
    }

    #[test]
    fn input_schema_rejection_is_lowering_owned_at_load() {
        // Load stays permissive: a non-object input_schema deserializes
        // verbatim into the AST; the rejection is lowering-owned (bd
        // rc-ap58, design.md D1).
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    tools:
      - name: lookup
        input_schema: "not an object"
"#;
        let parsed: RouteDslRoutes =
            serde_yml::from_str(yaml).expect("non-object input_schema must load verbatim");
        assert_eq!(
            parsed.mcp[0].tools[0].input_schema,
            serde_json::Value::String("not an object".to_string())
        );
        let err = lower_all_mcp_to_routes(&parsed.mcp)
            .err()
            .expect("non-object input_schema must be rejected at lowering");
        let msg = err.to_string();
        assert!(
            msg.contains("lookup"),
            "lowering error must name the tool, got: {msg}"
        );
    }

    #[test]
    fn input_schema_empty_object_still_lowers() {
        // The predicate is `is_object()` exactly (design.md D2): an EMPTY
        // object is still an object and must lower like any other schema
        // the consumer would accept — no stricter grammar.
        let mut block = make_block();
        block.tools = vec![RouteDslMcpTool {
            name: "lookup".to_string(),
            input_schema: serde_json::json!({}),
            to: None,
            steps: Vec::new(),
            description: None,
            annotations: None,
        }];
        let routes = lower_all_mcp_to_routes(&[block]).expect("empty object schema must lower");
        assert_eq!(routes.len(), 1);
        assert!(
            routes[0].from.starts_with("mcp:crm/tool/lookup?schema="),
            "tool route must be present, got: {}",
            routes[0].from
        );
    }

    // ── Charset-class witnesses for the landed mcpchars behavior ──

    #[test]
    fn slash_hash_percent_tool_names_rejected_at_lowering() {
        // Witness tests for the mcpchars charset classes (bd rc-ap58):
        // '/' breaks the <server>/<kind>/<name> segment shape, '#' and '%'
        // corrupt the lowered URI's query part. The charset behavior is
        // already in place; these are the missing DSL unit tests.
        for name in ["a/b", "a#b", "a%b"] {
            let mut block = make_block();
            block.tools = vec![RouteDslMcpTool {
                name: name.to_string(),
                input_schema: serde_json::json!({ "type": "object" }),
                to: None,
                steps: Vec::new(),
                description: None,
                annotations: None,
            }];
            let err = lower_all_mcp_to_routes(&[block])
                .err()
                .unwrap_or_else(|| panic!("tool name '{name}' must be rejected at lowering"));
            let msg = err.to_string();
            assert!(
                msg.contains(name) && msg.contains("is invalid"),
                "error must name the offending name '{name}' and say 'is invalid', got: {msg}"
            );
        }
    }

    #[test]
    fn server_and_resource_name_charset_rejected_at_lowering() {
        // Charset validation covers all three name kinds at lowering —
        // the server name lands in every lowered route prefix and the
        // resource name lands in the resource route path (bd rc-ap58).
        let mut block = make_block();
        block.server.name = "bad/name".to_string();
        block.tools = vec![RouteDslMcpTool {
            name: "lookup".to_string(),
            input_schema: serde_json::json!({ "type": "object" }),
            to: None,
            steps: Vec::new(),
            description: None,
            annotations: None,
        }];
        let err = lower_all_mcp_to_routes(&[block])
            .err()
            .expect("invalid server name must be rejected at lowering");
        let msg = err.to_string();
        assert!(
            msg.contains("server") && msg.contains("bad/name"),
            "error must name the server kind and the offending value, got: {msg}"
        );

        let mut block = make_block();
        block.resources = vec![RouteDslMcpResource {
            name: "bad?name".to_string(),
            uri: "crm://x".to_string(),
            to: None,
            steps: Vec::new(),
        }];
        let err = lower_all_mcp_to_routes(&[block])
            .err()
            .expect("invalid resource name must be rejected at lowering");
        let msg = err.to_string();
        assert!(
            msg.contains("resource") && msg.contains("bad?name"),
            "error must name the resource kind and the offending value, got: {msg}"
        );
    }

    // ── Opt-in `to`/`steps` passthrough (Task 1.1, bd rc-23y2) ──

    #[test]
    fn tool_with_steps_lowers_to_pipeline() {
        let mut block = make_block();
        block.tools = vec![RouteDslMcpTool {
            name: "lookup".to_string(),
            input_schema: serde_json::json!({ "type": "object" }),
            to: None,
            steps: vec![RouteDslStep::To(ToStep {
                to: "log:audit".into(),
                parameters: BTreeMap::new(),
            })],
            description: None,
            annotations: None,
        }];

        let routes = lower_all_mcp_to_routes(&[block]).unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].id, "mcp-crm-tool-lookup");
        assert!(
            routes[0].from.starts_with("mcp:crm/tool/lookup?schema="),
            "tool route must be present, got: {}",
            routes[0].from
        );
        assert_eq!(routes[0].steps.len(), 1);
        match &routes[0].steps[0] {
            RouteDslStep::To(step) => assert_eq!(step.to, "log:audit"),
            other => panic!("expected a single To step, got {other:?}"),
        }
    }

    #[test]
    fn tool_with_to_shorthand_lowers_single_to_step() {
        let mut block = make_block();
        block.tools = vec![RouteDslMcpTool {
            name: "lookup".to_string(),
            input_schema: serde_json::json!({ "type": "object" }),
            to: Some("direct:out".into()),
            steps: Vec::new(),
            description: None,
            annotations: None,
        }];

        let routes = lower_all_mcp_to_routes(&[block]).unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].steps.len(), 1);
        match &routes[0].steps[0] {
            RouteDslStep::To(step) => {
                assert_eq!(step.to, "direct:out");
                assert!(step.parameters.is_empty());
            }
            other => panic!("expected a single To step, got {other:?}"),
        }
    }

    #[test]
    fn resource_with_to_shorthand_lowers_single_to_step() {
        let mut block = make_block();
        block.resources = vec![RouteDslMcpResource {
            name: "customers".to_string(),
            uri: "crm://customers".to_string(),
            to: Some("direct:mirror".into()),
            steps: Vec::new(),
        }];

        let routes = lower_all_mcp_to_routes(&[block]).unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].id, "mcp-crm-resource-customers");
        assert_eq!(routes[0].steps.len(), 1);
        match &routes[0].steps[0] {
            RouteDslStep::To(step) => assert_eq!(step.to, "direct:mirror"),
            other => panic!("expected a single To step, got {other:?}"),
        }
    }

    #[test]
    fn resource_with_steps_lowers_to_pipeline() {
        // `SetHeaderData` derives no `Default`, so every optional field is
        // populated explicitly — only `key` is required.
        let mut block = make_block();
        block.resources = vec![RouteDslMcpResource {
            name: "customers".to_string(),
            uri: "crm://customers".to_string(),
            to: None,
            steps: vec![RouteDslStep::SetHeader(SetHeaderStep {
                set_header: SetHeaderData {
                    key: "X-Source".to_string(),
                    value: Some(serde_json::json!("mcp")),
                    language: None,
                    source: None,
                    source_file: None,
                    simple: None,
                    rhai: None,
                    jsonpath: None,
                    xpath: None,
                    js: None,
                    minijinja: None,
                },
            })],
        }];

        let routes = lower_all_mcp_to_routes(&[block]).unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].id, "mcp-crm-resource-customers");
        assert_eq!(routes[0].steps.len(), 1);
        match &routes[0].steps[0] {
            RouteDslStep::SetHeader(step) => {
                assert_eq!(step.set_header.key, "X-Source");
                assert_eq!(step.set_header.value, Some(serde_json::json!("mcp")));
            }
            other => panic!("expected a SetHeader step, got {other:?}"),
        }
    }

    #[test]
    fn identity_default_steps_empty_without_to_or_steps() {
        // Neither `to` nor `steps` declared: the identity default — lowered
        // routes carry the exact pre-change from-URIs and empty pipelines.
        let mut block = make_block();
        block.tools = vec![RouteDslMcpTool {
            name: "lookup".to_string(),
            input_schema: serde_json::json!({ "type": "object" }),
            to: None,
            steps: Vec::new(),
            description: None,
            annotations: None,
        }];
        block.resources = vec![RouteDslMcpResource {
            name: "customers".to_string(),
            uri: "crm://customers".to_string(),
            to: None,
            steps: Vec::new(),
        }];

        let routes = lower_all_mcp_to_routes(&[block]).unwrap();
        assert_eq!(routes.len(), 2);
        assert_eq!(routes[0].id, "mcp-crm-tool-lookup");
        assert_eq!(
            routes[0].from,
            "mcp:crm/tool/lookup?schema=%7B%22type%22%3A%22object%22%7D\
             &mcp.declared.bind=127%2E0%2E0%2E1%3A9100"
        );
        assert!(routes[0].steps.is_empty());
        assert_eq!(routes[1].id, "mcp-crm-resource-customers");
        assert_eq!(
            routes[1].from,
            "mcp:crm/resource/customers?uri=crm%3A%2F%2Fcustomers\
             &mcp.declared.bind=127%2E0%2E0%2E1%3A9100"
        );
        assert!(routes[1].steps.is_empty());
    }

    #[test]
    fn tool_to_and_steps_both_rejected_at_lowering() {
        let mut block = make_block();
        block.tools = vec![RouteDslMcpTool {
            name: "lookup".to_string(),
            input_schema: serde_json::json!({ "type": "object" }),
            to: Some("direct:out".into()),
            steps: vec![RouteDslStep::To(ToStep {
                to: "log:audit".into(),
                parameters: BTreeMap::new(),
            })],
            description: None,
            annotations: None,
        }];
        let err = lower_all_mcp_to_routes(&[block])
            .err()
            .expect("tool with both 'to' and 'steps' must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("cannot have both 'to' and 'steps'") && msg.contains("lookup"),
            "error must name the conflict and the tool, got: {msg}"
        );
    }

    #[test]
    fn resource_to_and_steps_both_rejected_at_lowering() {
        let mut block = make_block();
        block.resources = vec![RouteDslMcpResource {
            name: "customers".to_string(),
            uri: "crm://customers".to_string(),
            to: Some("direct:mirror".into()),
            steps: vec![RouteDslStep::To(ToStep {
                to: "direct:mirror".into(),
                parameters: BTreeMap::new(),
            })],
        }];
        let err = lower_all_mcp_to_routes(&[block])
            .err()
            .expect("resource with both 'to' and 'steps' must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("cannot have both 'to' and 'steps'") && msg.contains("customers"),
            "error must name the conflict and the resource, got: {msg}"
        );
    }

    #[test]
    fn invalid_step_shape_rejected_at_document_load() {
        // Witness test (green before AND after implementation): malformed
        // step shapes are load-owned — the shared untagged `RouteDslStep`
        // serde rejects them at document load with the parser's
        // location-carrying error. Rejection is the contract; the exact
        // message text is not pinned.
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    tools:
      - name: lookup
        input_schema:
          type: object
        steps:
          - bogus_step: {}
"#;
        let result = serde_yml::from_str::<RouteDslRoutes>(yaml);
        assert!(
            result.is_err(),
            "a step shape with no RouteDslStep variant must be rejected at load"
        );
    }

    // ── Tool description/annotations metadata (Task 1.1) ──

    /// Parse a fixture document, expand its MCP blocks onto a fresh route
    /// list, and return the `from` URI of the lowered `mcp:crm/tool/lookup`
    /// route.
    fn lowered_lookup_from(yaml: &str) -> String {
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).expect("fixture must parse");
        let mut routes = Vec::new();
        expand_mcp_into(&mut routes, &parsed.mcp).expect("fixture must lower");
        routes
            .into_iter()
            .find(|route| route.from.starts_with("mcp:crm/tool/lookup?"))
            .expect("lowered tool route must be present")
            .from
    }

    /// Extract and percent-decode one query parameter from a lowered URI.
    fn decoded_param(from: &str, name: &str) -> Option<String> {
        from.split_once('?')
            .map(|(_, query)| query)
            .into_iter()
            .flat_map(|query| query.split('&'))
            .filter_map(|pair| pair.split_once('='))
            .find_map(|(key, value)| (key == name).then_some(value))
            .map(|value| {
                percent_encoding::percent_decode_str(value)
                    .decode_utf8()
                    .expect("query param value must decode as UTF-8")
                    .into_owned()
            })
    }

    #[test]
    fn unknown_annotation_key_is_rejected_at_load() {
        // The honoured annotation set is exactly the five MCP keys; anything
        // else is a load error naming the offending key, never a silent
        // drop or pass-through (spec: no invented annotation keys).
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    tools:
      - name: lookup
        input_schema:
          type: object
        annotations:
          readOnlyHint: true
          retriableHint: true
"#;
        let err = serde_yml::from_str::<RouteDslRoutes>(yaml)
            .err()
            .expect("an unknown annotation key must fail the load");
        assert!(
            err.to_string().contains("retriableHint"),
            "error must name the unknown annotation key, got: {err}"
        );
    }

    #[test]
    fn json_dsl_rejects_positional_annotation_arrays() {
        // Serde's derived struct impl ALSO accepts a JSON/YAML sequence
        // (positional field order), so the JSON authoring path used to
        // accept `annotations: [null, true, null, null, null]` with
        // `read_only_hint = true`. Both formats must fail closed at load.
        let json = r#"{
            "mcp": [
                {
                    "server": { "name": "crm", "bind": "127.0.0.1:9100" },
                    "tools": [
                        {
                            "name": "lookup",
                            "input_schema": { "type": "object" },
                            "annotations": [null, true, null, null, null]
                        }
                    ]
                }
            ]
        }"#;
        let err = serde_json::from_str::<RouteDslRoutes>(json)
            .err()
            .expect("a positional annotation array must fail the JSON load");
        assert!(
            err.to_string().contains("annotations"),
            "error must name the annotations field, got: {err}"
        );
    }

    #[test]
    fn yaml_dsl_rejects_positional_annotation_arrays() {
        // Pins the previously-accidental YAML rejection: the custom
        // deserializer keeps both load paths failing identically.
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    tools:
      - name: lookup
        input_schema:
          type: object
        annotations: [null, true, null, null, null]
"#;
        let err = serde_yml::from_str::<RouteDslRoutes>(yaml)
            .err()
            .expect("a positional annotation array must fail the YAML load");
        assert!(
            err.to_string().contains("annotations"),
            "error must name the annotations field, got: {err}"
        );
    }

    #[test]
    fn json_dsl_rejects_invalid_duplicate_annotation_keys() {
        // A duplicate annotation key must not launder an invalid value: the
        // entry is typed as it is read, so `"readOnlyHint": "x"` fails at
        // load even though a later `"readOnlyHint": true` would overwrite it
        // in any last-wins materialized map (bd rc-9vdsr holistic round 3).
        let json = r#"{
            "mcp": [
                {
                    "server": { "name": "crm", "bind": "127.0.0.1:9100" },
                    "tools": [
                        {
                            "name": "lookup",
                            "input_schema": { "type": "object" },
                            "annotations": {
                                "readOnlyHint": "x",
                                "readOnlyHint": true
                            }
                        }
                    ]
                }
            ]
        }"#;
        let err = serde_json::from_str::<RouteDslRoutes>(json)
            .err()
            .expect("an invalid duplicate annotation key must fail the JSON load");
        let message = err.to_string();
        assert!(
            message.contains("annotations") || message.contains("boolean"),
            "error must pin the invalid annotation entry, got: {message}"
        );
    }

    #[test]
    fn dsl_rejects_valid_duplicate_annotation_keys() {
        // Parity with the component endpoint: its derive-based parse rejects
        // ANY repeated annotation key (`duplicate field \`readOnlyHint\``),
        // even when both occurrences carry individually valid values. The
        // DSL's hand-written visitor used to accept valid duplicates
        // last-wins, so `{true, false}` silently became `false`.
        let json = r#"{
            "mcp": [
                {
                    "server": { "name": "crm", "bind": "127.0.0.1:9100" },
                    "tools": [
                        {
                            "name": "lookup",
                            "input_schema": { "type": "object" },
                            "annotations": {
                                "readOnlyHint": true,
                                "readOnlyHint": false
                            }
                        }
                    ]
                }
            ]
        }"#;
        let err = serde_json::from_str::<RouteDslRoutes>(json)
            .err()
            .expect("a repeated annotation key must fail the JSON load, both values valid");
        let message = err.to_string();
        assert!(
            message.contains("duplicate field") && message.contains("readOnlyHint"),
            "error must name the repeated key with serde's derive wording, got: {message}"
        );
    }

    #[test]
    #[ignore = "blocked: noyalib's serde_yaml compat shim parses YAML to a deduping \
                IndexMap AST (policy Last) before serde runs, so mcp.rs cannot observe \
                this duplicate; needs a document-level DuplicateKeyPolicy::Error in \
                crates/camel-dsl/src/yaml.rs (out of this change's boundary)"]
    fn yaml_dsl_rejects_valid_duplicate_annotation_keys() {
        // Same contract on the YAML load path.
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    tools:
      - name: lookup
        input_schema:
          type: object
        annotations:
          readOnlyHint: true
          readOnlyHint: false
"#;
        let err = serde_yml::from_str::<RouteDslRoutes>(yaml)
            .err()
            .expect("a repeated annotation key must fail the YAML load, both values valid");
        let message = err.to_string();
        assert!(
            message.contains("duplicate field") && message.contains("readOnlyHint"),
            "error must name the repeated key with serde's derive wording, got: {message}"
        );
    }

    #[test]
    #[ignore = "blocked: noyalib's serde_yaml compat shim parses YAML to a deduping \
                IndexMap AST (policy Last) before serde runs, so mcp.rs cannot observe \
                this duplicate; needs a document-level DuplicateKeyPolicy::Error in \
                crates/camel-dsl/src/yaml.rs (out of this change's boundary)"]
    fn yaml_dsl_rejects_invalid_duplicate_annotation_keys() {
        // Same fail-closed contract on the YAML load path: the duplicate
        // must not collapse through a last-wins map before typing.
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    tools:
      - name: lookup
        input_schema:
          type: object
        annotations:
          readOnlyHint: "x"
          readOnlyHint: true
"#;
        let err = serde_yml::from_str::<RouteDslRoutes>(yaml)
            .err()
            .expect("an invalid duplicate annotation key must fail the YAML load");
        let message = err.to_string();
        assert!(
            message.contains("annotations") || message.contains("boolean"),
            "error must pin the invalid annotation entry, got: {message}"
        );
    }

    #[test]
    fn dsl_still_accepts_valid_single_annotation_keys() {
        // No over-rejection: the typed visitor must accept each of the five
        // honoured keys exactly once with their declared types.
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    tools:
      - name: lookup
        input_schema:
          type: object
        annotations:
          title: "Lookup"
          readOnlyHint: true
          destructiveHint: false
          idempotentHint: true
          openWorldHint: false
"#;
        let parsed: RouteDslRoutes =
            serde_yml::from_str(yaml).expect("valid annotations must load");
        let annotations = parsed.mcp[0].tools[0]
            .annotations
            .as_ref()
            .expect("annotations must deserialize to Some");
        assert_eq!(annotations.title.as_deref(), Some("Lookup"));
        assert_eq!(annotations.read_only_hint, Some(true));
        assert_eq!(annotations.destructive_hint, Some(false));
        assert_eq!(annotations.idempotent_hint, Some(true));
        assert_eq!(annotations.open_world_hint, Some(false));
    }

    #[test]
    fn explicit_null_annotations_deserialize_to_none() {
        // The published DSL JSON schema renders the `Option` field as
        // `anyOf [$ref, null]`, so an explicit null is schema-valid and must
        // deserialize to "absent" (`None`) on BOTH load paths — a YAML
        // fixture with a valueless `annotations:` key and a JSON document
        // carrying `"annotations": null`.
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    tools:
      - name: lookup
        input_schema:
          type: object
        annotations:
"#;
        let parsed: RouteDslRoutes =
            serde_yml::from_str(yaml).expect("explicit null annotations must load as absent");
        assert_eq!(
            parsed.mcp[0].tools[0].annotations, None,
            "YAML explicit null annotations must deserialize to None"
        );

        let json = r#"{
            "mcp": [
                {
                    "server": { "name": "crm", "bind": "127.0.0.1:9100" },
                    "tools": [
                        {
                            "name": "lookup",
                            "input_schema": { "type": "object" },
                            "annotations": null
                        }
                    ]
                }
            ]
        }"#;
        let parsed: RouteDslRoutes =
            serde_json::from_str(json).expect("explicit null annotations must load as absent");
        assert_eq!(
            parsed.mcp[0].tools[0].annotations, None,
            "JSON explicit null annotations must deserialize to None"
        );
    }

    #[test]
    fn dsl_accepts_null_annotation_members() {
        // The published annotation object renders every member as
        // `anyOf [<type>, null]` (schemars `Option`), and the component's URI
        // parser reads a `null` member as absent, so a schema-valid config
        // with member-level nulls must load on BOTH DSL paths (bd rc-9vdsr
        // holistic round 4).
        let json = r#"{
            "mcp": [
                {
                    "server": { "name": "crm", "bind": "127.0.0.1:9100" },
                    "tools": [
                        {
                            "name": "lookup",
                            "input_schema": { "type": "object" },
                            "annotations": { "readOnlyHint": null, "title": null }
                        }
                    ]
                }
            ]
        }"#;
        let parsed: RouteDslRoutes = serde_json::from_str(json)
            .expect("member-level null annotations must load as absent members");
        let annotations = parsed.mcp[0].tools[0]
            .annotations
            .as_ref()
            .expect("a mapping with null members must still deserialize to Some");
        assert_eq!(
            annotations.read_only_hint, None,
            "JSON null readOnlyHint must deserialize to None"
        );
        assert_eq!(
            annotations.title, None,
            "JSON null title must deserialize to None"
        );

        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    tools:
      - name: lookup
        input_schema:
          type: object
        annotations:
          readOnlyHint: null
          title: null
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml)
            .expect("member-level null annotations must load as absent members");
        let annotations = parsed.mcp[0].tools[0]
            .annotations
            .as_ref()
            .expect("a mapping with null members must still deserialize to Some");
        assert_eq!(
            annotations.read_only_hint, None,
            "YAML null readOnlyHint must deserialize to None"
        );
        assert_eq!(
            annotations.title, None,
            "YAML null title must deserialize to None"
        );
    }

    #[test]
    fn lowering_emits_declared_description_and_annotations() {
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    tools:
      - name: lookup
        input_schema:
          type: object
        description: "Lookup a customer"
        annotations:
          title: "Lookup"
          readOnlyHint: true
"#;
        let from = lowered_lookup_from(yaml);

        let description =
            decoded_param(&from, "description").expect("description param must ride the URI");
        assert_eq!(description, "Lookup a customer");

        let annotations =
            decoded_param(&from, "annotations").expect("annotations param must ride the URI");
        let annotations: serde_json::Value =
            serde_json::from_str(&annotations).expect("annotations param must be JSON");
        assert_eq!(
            annotations,
            serde_json::json!({ "title": "Lookup", "readOnlyHint": true }),
            "annotations param must carry exactly the declared keys"
        );
    }

    #[test]
    fn lowering_omits_params_when_metadata_absent() {
        // Metadata-less tools keep the exact pre-change URI shape: no
        // `description=`, no `annotations=` substrings.
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    tools:
      - name: lookup
        input_schema:
          type: object
"#;
        let from = lowered_lookup_from(yaml);
        assert!(
            !from.contains("description="),
            "absent description must emit no param, got: {from}"
        );
        assert!(
            !from.contains("annotations="),
            "absent annotations must emit no param, got: {from}"
        );
    }

    #[test]
    fn lowered_metadata_survives_the_percent_encoding_round_trip() {
        // D5 encoding probe: every URI-significant byte must survive the
        // encode/decode round trip byte-identically.
        let value = "a&b = c+d #e %f\nline two é";
        // The YAML scalar carries the escaped form (`\n`); the decoded value
        // must come back with the real newline.
        let yaml_value = value.replace('\n', "\\n");
        let yaml = format!(
            r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    tools:
      - name: lookup
        input_schema:
          type: object
        description: "{yaml_value}"
        annotations:
          title: "{yaml_value}"
"#
        );
        let from = lowered_lookup_from(&yaml);

        let description =
            decoded_param(&from, "description").expect("description param must ride the URI");
        assert_eq!(description, value, "description must decode verbatim");

        let annotations =
            decoded_param(&from, "annotations").expect("annotations param must ride the URI");
        let annotations: serde_json::Value =
            serde_json::from_str(&annotations).expect("annotations param must be JSON");
        assert_eq!(
            annotations["title"],
            serde_json::Value::String(value.to_string()),
            "annotation values must decode verbatim"
        );
    }

    #[test]
    fn all_five_annotation_keys_serialize_to_the_lowered_param() {
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    tools:
      - name: lookup
        input_schema:
          type: object
        annotations:
          title: "Lookup"
          readOnlyHint: true
          destructiveHint: false
          idempotentHint: true
          openWorldHint: false
"#;
        let from = lowered_lookup_from(yaml);
        let annotations =
            decoded_param(&from, "annotations").expect("annotations param must ride the URI");
        let annotations: serde_json::Value =
            serde_json::from_str(&annotations).expect("annotations param must be JSON");
        assert_eq!(
            annotations,
            serde_json::json!({
                "title": "Lookup",
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false,
            }),
            "all five MCP annotation keys must serialize with their declared values"
        );
    }

    #[test]
    fn declared_empty_annotations_are_emitted_verbatim() {
        // Declared-empty is verbatim: `{}` must ride the URI as `{}`, not
        // vanish and not become `null` (design.md D4).
        let yaml = r#"
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
    tools:
      - name: lookup
        input_schema:
          type: object
        annotations: {}
"#;
        let from = lowered_lookup_from(yaml);
        let annotations = decoded_param(&from, "annotations")
            .expect("declared-empty annotations must be emitted");
        assert_eq!(annotations, "{}");
    }
}
