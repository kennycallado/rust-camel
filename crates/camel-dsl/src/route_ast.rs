// serde_yml migrated to noyalib (compat-serde-yaml shim) — closes RUSTSEC-2025-0068.
// Module alias preserves call-site paths byte-for-byte.
use noyalib::compat::serde_yaml as serde_yml;

use std::collections::BTreeMap;

use camel_api::routing_slip::DEFAULT_MAX_HOPS;
use serde::Deserialize;
#[cfg(feature = "schema")]
use serde_json::json;

use crate::mcp::RouteDslMcp;

// ---------------------------------------------------------------------------
// `parameters` map deserialization
//
// Endpoint-bearing DSL structs accept a `parameters: BTreeMap<String, String>`
// map. A non-string value (e.g. YAML `retries: 3`) must be rejected with an
// error that NAMES the offending key, so authors get an actionable message
// instead of a generic type error. The plain `BTreeMap<String, String>`
// deserialize path cannot do this — its "invalid type" errors carry no key.
// ---------------------------------------------------------------------------

/// A string-only value guard used inside `deserialize_string_parameters`.
/// Accepts only `str`/`String` values; anything else fails deserialization,
/// which the map visitor turns into a key-naming error.
struct ParameterValue(String);

impl<'de> Deserialize<'de> for ParameterValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct ParameterValueVisitor;

        impl<'de> serde::de::Visitor<'de> for ParameterValueVisitor {
            type Value = ParameterValue;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a string")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(ParameterValue(value.to_owned()))
            }

            fn visit_string<E>(self, value: String) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(ParameterValue(value))
            }
        }

        deserializer.deserialize_any(ParameterValueVisitor)
    }
}

/// Deserializes a `parameters` map whose values must all be strings.
///
/// On a non-string value, returns an error naming the offending key:
/// `parameter \`retries\` must be a string; quote the value (e.g. `retries:
/// "3"`)`. Absent fields are handled by `#[serde(default)]` (the function
/// only runs when the field is present). Null handling is format-specific:
/// serde_json rejects `parameters: null` up front, while noyalib routes
/// YAML null through `deserialize_map` to an empty map. The
/// `visit_unit`/`visit_none` arms accept null as an empty map for
/// deserializers that route null there (pinned by the direct-deserializer
/// tests).
fn deserialize_string_parameters<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<String, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct StringParametersVisitor;

    impl<'de> serde::de::Visitor<'de> for StringParametersVisitor {
        type Value = BTreeMap<String, String>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a map of string parameter values")
        }

        fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
        where
            M: serde::de::MapAccess<'de>,
        {
            let mut parameters = BTreeMap::new();
            while let Some(key) = map.next_key::<String>()? {
                match map.next_value::<ParameterValue>() {
                    Ok(ParameterValue(value)) => {
                        parameters.insert(key, value);
                    }
                    Err(_) => {
                        return Err(serde::de::Error::custom(format!(
                            "parameter `{key}` must be a string; quote the value (e.g. `{key}: \"3\"`)"
                        )));
                    }
                }
            }
            Ok(parameters)
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(BTreeMap::new())
        }

        fn visit_none<E>(self) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(BTreeMap::new())
        }
    }

    deserializer.deserialize_map(StringParametersVisitor)
}

/// A route document AST.
///
/// The document root must be a mapping (JSON object / YAML mapping) per
/// `schemas/dsl/route-schema.json` (`type: object`). Deserialization
/// deliberately rejects positional sequences: the derive-generated
/// `visit_seq` accepted any seq whose elements satisfy the field order
/// when every field carries a default (e.g. the 2-byte JSON `[]`),
/// while the YAML front-end rejected the same documents (rc-m5ah).
#[derive(Clone)]
pub struct RouteDslRoutes {
    /// Optional JSON Schema URL (ignored by the parser; consumed by SDKs/editors).
    pub schema_url: Option<String>,

    pub routes: Vec<RouteDslRoute>,
    pub templates: Vec<RouteDslTemplate>,
    pub templated_routes: Vec<RouteDslTemplatedRoute>,
    pub rest: Vec<RouteDslRest>,
    pub mcp: Vec<RouteDslMcp>,
}

/// Field-for-field mirror of [`RouteDslRoutes`] carrying the serde field
/// attributes; the mapping-only enforcement lives in the manual
/// `Deserialize` impl below.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteDslRoutesMapping {
    #[serde(default, rename = "$schema")]
    schema_url: Option<String>,

    #[serde(default)]
    routes: Vec<RouteDslRoute>,
    #[serde(default)]
    templates: Vec<RouteDslTemplate>,
    #[serde(default)]
    templated_routes: Vec<RouteDslTemplatedRoute>,
    #[serde(default)]
    rest: Vec<RouteDslRest>,
    #[serde(default)]
    mcp: Vec<RouteDslMcp>,
}

impl From<RouteDslRoutesMapping> for RouteDslRoutes {
    fn from(mapping: RouteDslRoutesMapping) -> Self {
        Self {
            schema_url: mapping.schema_url,
            routes: mapping.routes,
            templates: mapping.templates,
            templated_routes: mapping.templated_routes,
            rest: mapping.rest,
            mcp: mapping.mcp,
        }
    }
}

impl<'de> Deserialize<'de> for RouteDslRoutes {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        /// Accepts mappings only. Sequences, scalars, and `null` fail with
        /// the visitor's `expecting` message, so both serde front-ends
        /// reject the same document shapes by construction.
        struct RouteDslRoutesVisitor;

        impl<'de> serde::de::Visitor<'de> for RouteDslRoutesVisitor {
            type Value = RouteDslRoutes;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a route document mapping (JSON object or YAML mapping)")
            }

            fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                RouteDslRoutesMapping::deserialize(serde::de::value::MapAccessDeserializer::new(
                    map,
                ))
                .map(Into::into)
            }
        }

        deserializer.deserialize_map(RouteDslRoutesVisitor)
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslRoute {
    pub id: String,
    pub from: String,
    #[serde(default, deserialize_with = "deserialize_string_parameters")]
    pub parameters: BTreeMap<String, String>,
    #[serde(default)]
    pub steps: Vec<RouteDslStep>,
    #[serde(default = "default_true")]
    pub auto_startup: bool,
    #[serde(default = "default_startup_order")]
    pub startup_order: i32,
    #[serde(default)]
    pub sequential: bool,
    #[serde(default)]
    pub concurrent: Option<usize>,
    #[serde(default)]
    pub error_handler: Option<RouteDslErrorHandler>,
    #[serde(default)]
    pub circuit_breaker: Option<RouteDslCircuitBreaker>,
    #[serde(default)]
    pub security_policy: Option<RouteDslSecurityPolicy>,
    #[serde(default)]
    pub on_complete: Option<String>,
    #[serde(default)]
    pub on_failure: Option<String>,
    /// Programmatic-only carriage for the REST lowering seam
    /// (business-error-model Task 2.2): the route-level business error to
    /// HTTP status mapping that rest lowering sets on EVERY lowered route
    /// (`Some(_)` with empty tables when the block declares none, review C1).
    /// Not authorable in YAML — plain-route authoring is deferred to the
    /// phase-3 errors catalog (owner decision Q5) and `deny_unknown_fields`
    /// rejects the key on route documents. Schema-skipped like the
    /// `UnmarshalStep::request_borne` internal-field pattern.
    #[serde(skip_deserializing)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    #[cfg_attr(feature = "schema", ts(skip))]
    pub http_error_mapping: Option<camel_api::HttpErrorMapping>,
    /// Route-level trace metadata (`trace.attributes`) validated at route
    /// load and stored on the route definition; not attached to spans by this
    /// change (Follow-up B owns root-span attachment). Raw capture preserves
    /// malformed and duplicate map entries for route-and-path diagnostics; an
    /// explicit `null` is preserved (`deserialize_present_trace`) and rejected
    /// by the loader as a non-map shape.
    #[serde(default, deserialize_with = "deserialize_present_trace")]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "RouteDslTrace", skip_serializing_if = "Option::is_none")
    )]
    #[cfg_attr(
        feature = "schema",
        ts(
            type = "{ attributes?: { [key in string]: string | number | boolean } }",
            optional
        )
    )]
    pub trace: Option<RouteDslRawValue>,
}

/// Format-neutral raw value captured for route-level `trace` blocks.
///
/// Unlike [`serde_json::Value`], the map representation keeps entry order and
/// duplicate keys, and map keys are raw values themselves. This lets
/// `parse_trace_block` report malformed-key shape diagnostics naming the route
/// id and document path, and apply the loader's last-wins semantics to
/// duplicate entries before validation.
#[derive(Clone, Debug, PartialEq)]
pub enum RouteDslRawValue {
    /// Explicit null.
    Null,
    /// Boolean scalar.
    Bool(bool),
    /// Numeric scalar.
    Number(serde_json::Number),
    /// Non-finite floating-point scalar (YAML `.inf`, `-.inf`, `.nan`).
    ///
    /// Kept as raw material so unrelated documents still deserialize;
    /// `parse_trace_block` rejects it as a non-scalar trace attribute value.
    NonFiniteNumber(f64),
    /// String scalar.
    String(String),
    /// Sequence of raw values.
    Seq(Vec<RouteDslRawValue>),
    /// Ordered map entries; keys are raw values and duplicates are preserved.
    Map(Vec<(RouteDslRawValue, RouteDslRawValue)>),
}

impl<'de> Deserialize<'de> for RouteDslRawValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct RawValueVisitor;

        impl<'de> serde::de::Visitor<'de> for RawValueVisitor {
            type Value = RouteDslRawValue;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("any YAML or JSON value")
            }

            fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(RouteDslRawValue::Bool(value))
            }

            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(RouteDslRawValue::Number(serde_json::Number::from(value)))
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(RouteDslRawValue::Number(serde_json::Number::from(value)))
            }

            fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(match serde_json::Number::from_f64(value) {
                    Some(number) => RouteDslRawValue::Number(number),
                    None => RouteDslRawValue::NonFiniteNumber(value),
                })
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(RouteDslRawValue::String(value.to_owned()))
            }

            fn visit_string<E>(self, value: String) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(RouteDslRawValue::String(value))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(RouteDslRawValue::Null)
            }

            fn visit_none<E>(self) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(RouteDslRawValue::Null)
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                let mut values = Vec::new();
                while let Some(value) = seq.next_element::<RouteDslRawValue>()? {
                    values.push(value);
                }
                Ok(RouteDslRawValue::Seq(values))
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut entries = Vec::new();
                while let Some(key) = map.next_key::<RouteDslRawValue>()? {
                    let value = map.next_value::<RouteDslRawValue>()?;
                    entries.push((key, value));
                }
                Ok(RouteDslRawValue::Map(entries))
            }
        }

        deserializer.deserialize_any(RawValueVisitor)
    }
}

/// Schema-only shape of the route `trace` block: a single optional
/// `attributes` map of scalar values. Read by `schemars` schema generation
/// only; the loader validates the raw [`RouteDslRoute::trace`] value itself so
/// errors name the route id and document path.
#[cfg(feature = "schema")]
#[allow(dead_code)] // read by schemars schema generation only
#[derive(schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct RouteDslTrace {
    #[serde(default)]
    attributes: BTreeMap<String, camel_api::TraceAttributeValue>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslSecurityPolicy {
    #[serde(default)]
    pub roles: Option<Vec<String>>,
    #[serde(default)]
    pub scopes: Option<Vec<String>>,
    #[serde(default)]
    pub all_required: Option<bool>,
    #[serde(default)]
    pub r#ref: Option<String>,
    #[serde(default)]
    pub wasm: Option<String>,
    #[serde(default)]
    pub config: Option<std::collections::HashMap<String, String>>,
    #[serde(default)]
    pub permission: Option<RouteDslPermissionPolicy>,
    /// Declared extraction sources for the route's credential, in order.
    /// Absent → compile-time default `[authorization_header]`. Valid only with
    /// the `roles`/`scopes` forms (validated at load time in `yaml.rs`).
    #[serde(default)]
    pub credential_sources: Option<Vec<CredentialSourceDsl>>,
    /// Named authenticator provider to resolve the route's authenticator from
    /// `SecurityCompileContext::providers`. Absent → sole provider (or legacy
    /// single-authenticator) resolution. Valid only with the `roles`/`scopes`
    /// forms (validated at load time in `yaml.rs`), mirroring
    /// `credential_sources`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Route-level audience override for the compiled security plan. When
    /// present the plan's `audience_binding.audiences` uses these values
    /// (issuers still come from the provider); when absent the resolved
    /// provider's binding is copied verbatim. Valid only with the
    /// `roles`/`scopes` forms (validated at load time in `yaml.rs`),
    /// mirroring `provider`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audiences: Option<Vec<String>>,
}

/// Extraction source for a route's credential, as declared in YAML.
///
/// Accepted forms: `authorization_header` (bare string),
/// `{ query_param: { param: token } }`, `{ cookie: { name: session } }`,
/// `{ header: { name: X-API-Key } }`. The field values are the user-declared
/// parameter/cookie/header names; they must be non-empty after trimming and,
/// for `header`, a valid RFC 9110 token (validated at load time in `yaml.rs`).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CredentialSourceDsl {
    /// Extract the token from the `Authorization` header (Bearer scheme).
    AuthorizationHeader,
    /// Extract the token from a query parameter with the given name.
    QueryParam { param: String },
    /// Extract the token from a cookie with the given name.
    Cookie { name: String },
    /// Extract the token from a named request header (API-key style).
    Header { name: String },
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslPermissionPolicy {
    pub policy: String,
    #[serde(default)]
    pub resource: Option<RouteDslPermissionValueSource>,
    #[serde(default)]
    pub action: Option<RouteDslPermissionValueSource>,
    #[serde(default)]
    pub scopes: Option<Vec<String>>,
    #[serde(default)]
    pub context: Option<RouteDslPermissionContext>,
    #[serde(default)]
    pub cache_ttl_secs: Option<u64>,
    #[serde(default)]
    pub cache_negative_ttl_secs: Option<u64>,
}

/// Permission value source for a route permission: exactly one of `literal`,
/// `header`, or `property` must be non-null (the other two absent or null).
/// Runtime anchor: `yaml_source_to_value_source` in `camel-dsl/src/yaml.rs`
/// (rc-gddb2, reject-on-ambiguity).
// NOTE: must stay below the `derive(schemars::JsonSchema, ..)` line — a derive
// helper attribute is rejected above the derive that introduces it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[cfg_attr(feature = "schema", schemars(transform = permission_value_source_oneof))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslPermissionValueSource {
    #[serde(default)]
    pub literal: Option<String>,
    #[serde(default)]
    pub header: Option<String>,
    #[serde(default)]
    pub property: Option<String>,
}

/// Encodes the exactly-one-non-null contract of `RouteDslPermissionValueSource`
/// into its generated JSON Schema node: exactly one of `literal`, `header`, or
/// `property` must be present and non-null.
#[cfg(feature = "schema")]
fn permission_value_source_oneof(schema: &mut schemars::Schema) {
    schema.insert(
        "oneOf".to_owned(),
        serde_json::json!([
            {
                "properties": {
                    "literal": {"type": "string"},
                    "header": {"type": "null"},
                    "property": {"type": "null"}
                },
                "required": ["literal"]
            },
            {
                "properties": {
                    "literal": {"type": "null"},
                    "header": {"type": "string"},
                    "property": {"type": "null"}
                },
                "required": ["header"]
            },
            {
                "properties": {
                    "literal": {"type": "null"},
                    "header": {"type": "null"},
                    "property": {"type": "string"}
                },
                "required": ["property"]
            }
        ]),
    );
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslPermissionContext {
    #[serde(default)]
    pub headers: Vec<String>,
    #[serde(default)]
    pub properties: Vec<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslErrorHandler {
    #[serde(default)]
    pub dead_letter_channel: Option<String>,
    #[serde(default)]
    pub retry: Option<RouteDslRedeliveryPolicy>,
    #[serde(default)]
    pub on_exceptions: Option<Vec<RouteDslOnException>>,
    #[serde(default)]
    pub use_original_message: bool,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslOnException {
    /// Restricts the clause to a business error whose `code` equals this value.
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub message_contains: Option<String>,
    /// Inclusive HTTP status range the clause matches: `"LO-HI"` (for example
    /// `"400-499"`) or a single status (`"503"`). Matches only
    /// `CamelError::HttpOperationFailed` whose `status_code` is inside the
    /// range; reads the primary error, so a cleanup carry is transparent.
    #[serde(default)]
    pub status_range: Option<String>,
    #[serde(default)]
    pub retry: Option<RouteDslRedeliveryPolicy>,
    #[serde(default)]
    pub steps: Vec<RouteDslStep>,
    #[serde(default)]
    pub handled: Option<bool>,
    #[serde(default)]
    pub continued: Option<bool>,
    #[serde(default)]
    pub handled_by: Option<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslRedeliveryPolicy {
    pub max_attempts: u32,
    #[serde(default = "default_initial_delay_ms")]
    pub initial_delay_ms: u64,
    #[serde(default = "default_multiplier")]
    pub multiplier: f64,
    #[serde(default = "default_max_delay_ms")]
    pub max_delay_ms: u64,
    #[serde(default = "default_jitter_factor")]
    pub jitter_factor: f64,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslCircuitBreaker {
    #[serde(default = "default_failure_threshold")]
    pub failure_threshold: u32,
    #[serde(default = "default_open_duration_ms")]
    pub open_duration_ms: u64,
    #[serde(default)]
    pub fallback: Vec<RouteDslStep>,
}

fn default_true() -> bool {
    true
}

fn default_startup_order() -> i32 {
    1000
}

fn default_initial_delay_ms() -> u64 {
    100
}

fn default_multiplier() -> f64 {
    2.0
}

fn default_max_delay_ms() -> u64 {
    10_000
}

fn default_jitter_factor() -> f64 {
    0.0
}

fn default_failure_threshold() -> u32 {
    5
}

fn default_open_duration_ms() -> u64 {
    30_000
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct DelayStep {
    pub delay: DelayBody,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(untagged)]
#[cfg_attr(feature = "schema", schemars(untagged))]
pub enum DelayBody {
    Short(u64),
    Full(DelayFullConfig),
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct DelayFullConfig {
    pub delay_ms: u64,
    #[serde(default)]
    pub dynamic_header: Option<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct LoopStep {
    #[serde(rename = "loop")]
    pub loop_data: LoopData,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(untagged)]
#[cfg_attr(feature = "schema", schemars(untagged))]
pub enum LoopData {
    /// Shorthand: `loop: 3`
    Count(usize),
    /// Full form with config block. Boxed so the one-shot config block does
    /// not bloat the enum beside the `Count` shorthand
    /// (clippy::large_enum_variant); the AST is parse-time only.
    Full(Box<LoopFullConfig>),
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct LoopFullConfig {
    /// Fixed iteration count. Mutually exclusive with `while`.
    pub count: Option<usize>,
    /// While condition — expression-only (no nested steps).
    #[serde(rename = "while")]
    pub while_expr: Option<LoopWhileExpr>,
    #[serde(default)]
    pub steps: Vec<RouteDslStep>,
    #[serde(default)]
    pub max_iterations: Option<usize>,
}

/// Expression-only predicate for loop while condition.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct LoopWhileExpr {
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// Path to a script file, resolved relative to the route file and read at
    /// load time; the extension picks the language unless `language` is set.
    #[serde(default)]
    pub source_file: Option<String>,
    #[serde(default)]
    pub simple: Option<String>,
    #[serde(default)]
    pub rhai: Option<String>,
    #[serde(default)]
    pub jsonpath: Option<String>,
    #[serde(default)]
    pub xpath: Option<String>,
    /// Inline JavaScript expression shorthand; lowers to language `js`.
    #[serde(default)]
    pub js: Option<String>,
    /// Inline MiniJinja template shorthand; lowers to language `minijinja`.
    #[serde(default)]
    pub minijinja: Option<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(untagged)]
#[cfg_attr(feature = "schema", schemars(untagged))]
pub enum RouteDslStep {
    To(ToStep),
    SetHeader(SetHeaderStep),
    /// Authored `throw` step.
    Throw(ThrowStep),
    #[serde(skip_deserializing)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    #[cfg_attr(feature = "schema", ts(skip))]
    SetHeaderIfAbsent(SetHeaderStep),
    #[serde(skip_deserializing)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    #[cfg_attr(feature = "schema", ts(skip))]
    ContentNegotiation(ContentNegotiationStep),
    #[serde(skip_deserializing)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    #[cfg_attr(feature = "schema", ts(skip))]
    /// Internal REST response-encoding step. Injected by REST lowering only;
    /// not authorable in YAML. Behaves like [`RouteDslStep::Marshal`] but
    /// compiles to a response-side marshal whose failures map to HTTP 500.
    ResponseMarshal(MarshalStep),
    RemoveHeader(RemoveHeaderStep),
    SetProperty(SetPropertyStep),
    SetBody(SetBodyStep),
    Bean(BeanStep),
    Choice(ChoiceStep),
    DynamicRouter(DynamicRouterStep),
    Filter(FilterStep),
    Function(FunctionStep),
    LoadBalance(LoadBalanceStep),
    Log(LogStep),
    Split(SplitStep),
    Aggregate(AggregateStep),
    WireTap(WireTapStep),
    Multicast(MulticastStep),
    Transacted(TransactedStep),
    RoutingSlip(RoutingSlipStep),
    RecipientList(RecipientListStep),
    ScatterGather(ScatterGatherStep),
    Stop(StopStep),
    StreamCache(StreamCacheStep),
    Throttle(ThrottleStep),
    Transform(TransformStep),
    Script(ScriptStep),
    ConvertBodyTo(ConvertBodyToStep),
    Marshal(MarshalStep),
    Unmarshal(UnmarshalStep),
    Delay(DelayStep),
    DoTry(DoTryStep),
    Loop(LoopStep),
    Validate(ValidateStep),
    Enrich(EnrichStep),
    PollEnrich(PollEnrichStep),
    IdempotentConsumer(IdempotentConsumerStep),
    Cache(CacheStep),
    CacheInvalidate(CacheInvalidateStep),
    CachePeekStale(CachePeekStaleStep),
    CacheClear(CacheClearStep),
    CacheStats(CacheStatsStep),
    ClaimCheck(ClaimCheckStep),
    Sampling(SamplingStep),
    Sort(SortStep),
    Resequence(ResequenceStep),
    Metric(MetricStep),
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct FunctionStep {
    pub function: FunctionData,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct FunctionData {
    pub runtime: String,
    pub source: String,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ToStep {
    pub to: String,
    #[serde(default, deserialize_with = "deserialize_string_parameters")]
    pub parameters: BTreeMap<String, String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct SetHeaderStep {
    pub set_header: SetHeaderData,
}

/// Authored `throw` step. `code` and `kind` are literal config; `message` is
/// a Simple template; `data` is an object whose string leaves are Simple
/// templates interpolated at runtime.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ThrowStep {
    /// The committed `throw` payload.
    pub throw: ThrowData,
}

/// Authored `throw` payload: business `code`, `kind`, message, and diagnostics.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ThrowData {
    /// Stable machine-readable business code. Required and non-blank.
    #[serde(default)]
    pub code: Option<String>,
    /// Optional business kind; defaults to `failed`. Non-blank when present.
    #[serde(default)]
    pub kind: Option<String>,
    /// Optional Simple message template; defaults to the `code` value.
    #[serde(default)]
    pub message: Option<String>,
    /// Optional object of diagnostics; string leaves are Simple templates.
    #[serde(default)]
    pub data: Option<serde_json::Value>,
}

/// REST strict content-negotiation gate descriptor. Constructed by REST
/// lowering only — never deserialized from authored YAML/JSON (the
/// `RouteDslStep` arm is `skip_deserializing`).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ContentNegotiationStep {
    pub consumes: String,
    pub produces: String,
    pub check_content_type: bool,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RemoveHeaderStep {
    pub remove_header: RemoveHeaderData,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RemoveHeaderData {
    pub key: String,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct SetPropertyStep {
    pub set_property: SetPropertyData,
}

/// Deserialize a value-source `value` field, preserving an explicit JSON
/// `null` as a provided literal distinct from an absent field (rc-4dh4c).
///
/// serde calls this hook only when the key is present; an absent key takes
/// `#[serde(default)]` and stays `None`. A present `null` therefore yields
/// `Some(Value::Null)` and counts as one value source, while absence
/// counts as none.
fn deserialize_present_value<'de, D>(deserializer: D) -> Result<Option<serde_json::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    serde_json::Value::deserialize(deserializer).map(Some)
}

/// Deserialize the raw route `trace` block, preserving an explicit `null` as
/// `Some(RouteDslRawValue::Null)` distinct from an absent field (`None`).
fn deserialize_present_trace<'de, D>(deserializer: D) -> Result<Option<RouteDslRawValue>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    RouteDslRawValue::deserialize(deserializer).map(Some)
}

/// Deserialize an `Option<String>` value-source field, preserving an
/// explicit JSON/YAML `null` as `Some(None)`, distinct from an absent
/// field (`None`) (rc-16tpl).
///
/// serde calls this hook only when the key is present; an absent key
/// takes `#[serde(default)]` and stays `None`.
fn deserialize_present_string<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct SetHeaderData {
    pub key: String,
    #[serde(default, deserialize_with = "deserialize_present_value")]
    pub value: Option<serde_json::Value>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// Path to a script file, resolved relative to the route file and read at
    /// load time; the extension picks the language unless `language` is set.
    #[serde(default)]
    pub source_file: Option<String>,
    #[serde(default)]
    pub simple: Option<String>,
    #[serde(default)]
    pub rhai: Option<String>,
    #[serde(default)]
    pub jsonpath: Option<String>,
    #[serde(default)]
    pub xpath: Option<String>,
    /// Inline JavaScript expression shorthand; lowers to language `js`.
    #[serde(default)]
    pub js: Option<String>,
    /// Inline MiniJinja template shorthand; lowers to language `minijinja`.
    #[serde(default)]
    pub minijinja: Option<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct SetPropertyData {
    pub name: String,
    #[serde(default, deserialize_with = "deserialize_present_value")]
    pub value: Option<serde_json::Value>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// Path to a script file, resolved relative to the route file and read at
    /// load time; the extension picks the language unless `language` is set.
    #[serde(default)]
    pub source_file: Option<String>,
    #[serde(default)]
    pub simple: Option<String>,
    #[serde(default)]
    pub rhai: Option<String>,
    #[serde(default)]
    pub jsonpath: Option<String>,
    #[serde(default)]
    pub xpath: Option<String>,
    /// Inline JavaScript expression shorthand; lowers to language `js`.
    #[serde(default)]
    pub js: Option<String>,
    /// Inline MiniJinja template shorthand; lowers to language `minijinja`.
    #[serde(default)]
    pub minijinja: Option<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct SetBodyStep {
    pub set_body: SetBodyData,
}

/// `transform:` step — alias for `set_body:`, reuses all SetBodyData types.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct TransformStep {
    pub transform: SetBodyData,
}

#[cfg_attr(feature = "schema", derive(ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(untagged)]
// Parse-tree enum: the config variant carries the full inline-expression
// field set; boxing it would churn every pattern match for no parse-time gain.
#[allow(clippy::large_enum_variant)]
pub enum SetBodyData {
    // A mapping under `set_body`/`transform` is always value-source
    // `SetBodyConfig`, never an implicit literal object: the JSON schema
    // restricts the Literal branch to non-object types, and an object literal
    // body requires the explicit wrapper `set_body: { value: { ... } }`.
    //
    // Config must be tried BEFORE Literal: serde_json::Value matches any YAML value (including
    // objects), so it would greedily swallow `{ simple: "..." }` as a Literal JSON object
    // instead of a SetBodyConfig. By placing Config first, structured forms like
    // `set_body: { simple: "..." }` deserialize correctly.
    Config(SetBodyConfig),
    Literal(serde_json::Value),
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for SetBodyData {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "SetBodyData".into()
    }

    fn schema_id() -> std::borrow::Cow<'static, str> {
        concat!(module_path!(), "::SetBodyData").into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let config = generator.subschema_for::<SetBodyConfig>();
        schemars::json_schema!({
            "anyOf": [ config, { "type": ["string", "number", "boolean", "array", "null"] } ]
        })
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct SetBodyConfig {
    #[serde(default, deserialize_with = "deserialize_present_value")]
    pub value: Option<serde_json::Value>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// Path to a script file, resolved relative to the route file and read at
    /// load time; the extension picks the language unless `language` is set.
    #[serde(default)]
    pub source_file: Option<String>,
    #[serde(default)]
    pub simple: Option<String>,
    #[serde(default)]
    pub rhai: Option<String>,
    #[serde(default)]
    pub jsonpath: Option<String>,
    #[serde(default)]
    pub xpath: Option<String>,
    /// Inline JavaScript expression shorthand; lowers to language `js`.
    #[serde(default)]
    pub js: Option<String>,
    /// Inline MiniJinja template shorthand; lowers to language `minijinja`.
    #[serde(default)]
    pub minijinja: Option<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(untagged)]
#[cfg_attr(feature = "schema", schemars(untagged))]
// Parse-tree enum: the config variant carries the full inline-expression
// field set; boxing it would churn every pattern match for no parse-time gain.
#[allow(clippy::large_enum_variant)]
pub enum LogBody {
    Message(String),
    Config(LogConfig),
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct LogConfig {
    /// The log message. Can be a plain string literal or a nested expression object.
    pub message: LogMessageData,
    #[serde(default)]
    pub level: Option<String>,
}

/// The `message` field inside a `log: { message: ... }` config block.
/// Either a bare string literal or a value-source expression (simple, rhai, language+source).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(untagged)]
#[cfg_attr(feature = "schema", schemars(untagged))]
// Parse-tree enum: the config variant carries the full inline-expression
// field set; boxing it would churn every pattern match for no parse-time gain.
#[allow(clippy::large_enum_variant)]
pub enum LogMessageData {
    Literal(String),
    Expr(LogMessageExpr),
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, serde::Serialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct LogMessageExpr {
    #[serde(
        default,
        deserialize_with = "deserialize_present_string",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Option<String>", !skip_serializing_if)
    )]
    #[cfg_attr(feature = "schema", ts(type = "string | null", optional = false))]
    pub value: Option<Option<String>>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// Path to a script file, resolved relative to the route file and read at
    /// load time; the extension picks the language unless `language` is set.
    #[serde(default)]
    pub source_file: Option<String>,
    #[serde(default)]
    pub simple: Option<String>,
    #[serde(default)]
    pub rhai: Option<String>,
    #[serde(default)]
    pub jsonpath: Option<String>,
    #[serde(default)]
    pub xpath: Option<String>,
    /// Inline JavaScript expression shorthand; lowers to language `js`.
    #[serde(default)]
    pub js: Option<String>,
    /// Inline MiniJinja template shorthand; lowers to language `minijinja`.
    #[serde(default)]
    pub minijinja: Option<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct LogStep {
    pub log: LogBody,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct FilterStep {
    pub filter: PredicateBlock,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct PredicateBlock {
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// Path to a script file, resolved relative to the route file and read at
    /// load time; the extension picks the language unless `language` is set.
    #[serde(default)]
    pub source_file: Option<String>,
    #[serde(default)]
    pub simple: Option<String>,
    #[serde(default)]
    pub rhai: Option<String>,
    #[serde(default)]
    pub jsonpath: Option<String>,
    #[serde(default)]
    pub xpath: Option<String>,
    /// Inline JavaScript expression shorthand; lowers to language `js`.
    #[serde(default)]
    pub js: Option<String>,
    /// Inline MiniJinja template shorthand; lowers to language `minijinja`.
    #[serde(default)]
    pub minijinja: Option<String>,
    #[serde(default)]
    pub steps: Vec<RouteDslStep>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ChoiceStep {
    pub choice: ChoiceData,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ChoiceData {
    #[serde(default)]
    pub when: Vec<PredicateBlock>,
    #[serde(default)]
    pub otherwise: Option<Vec<RouteDslStep>>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct DoTryStep {
    pub do_try: DoTryData,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct DoTryData {
    pub steps: Vec<RouteDslStep>,
    #[serde(default)]
    pub catch: Vec<CatchClauseData>,
    #[serde(default)]
    pub finally: Option<FinallyData>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct CatchClauseData {
    pub exception: Option<Vec<String>>,
    pub when: Option<String>,
    /// Match a `CamelError::Business` by its `code` payload.
    pub code: Option<String>,
    /// Match a `CamelError::Business` by its `kind` payload.
    pub business_kind: Option<String>,
    pub on_when: Option<String>,
    #[serde(default = "default_handled_disposition")]
    pub disposition: camel_api::error_handler::ExceptionDisposition,
    pub steps: Vec<RouteDslStep>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct FinallyData {
    pub on_when: Option<String>,
    pub steps: Vec<RouteDslStep>,
}

fn default_handled_disposition() -> camel_api::error_handler::ExceptionDisposition {
    camel_api::error_handler::ExceptionDisposition::Handled
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct SplitStep {
    pub split: SplitData,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct SplitData {
    #[serde(default)]
    pub expression: Option<SplitExpressionYaml>,
    #[serde(default = "default_split_aggregation")]
    pub aggregation: String,
    #[serde(default)]
    pub parallel: bool,
    #[serde(default)]
    pub parallel_limit: Option<usize>,
    #[serde(default)]
    pub trace_item_threshold: Option<usize>,
    #[serde(default = "default_true")]
    pub stop_on_exception: bool,
    #[serde(default)]
    pub steps: Vec<RouteDslStep>,
    #[serde(default)]
    pub streaming: bool,
    #[serde(default)]
    pub stream: Option<StreamConfigYaml>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Default, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct StreamConfigYaml {
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub max_record_bytes: Option<usize>,
    #[serde(default)]
    pub batch_size: Option<usize>,
    #[serde(default)]
    pub chunk_size: Option<usize>,
    /// Maximum number of attachment fragments emitted by the MIME splitter.
    #[serde(default)]
    pub max_parts: Option<usize>,
    /// Maximum decoded size of a single MIME part, in bytes.
    #[serde(default)]
    pub max_part_size: Option<usize>,
    /// Allowlist of declared `type/subtype` attachment types to emit.
    #[serde(default)]
    pub content_types: Option<Vec<String>>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(untagged)]
#[cfg_attr(feature = "schema", schemars(untagged))]
pub enum SplitExpressionYaml {
    Simple(String),
    Config(SplitExpressionConfig),
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct SplitExpressionConfig {
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// Path to a script file, resolved relative to the route file and read at
    /// load time; the extension picks the language unless `language` is set.
    #[serde(default)]
    pub source_file: Option<String>,
    #[serde(default)]
    pub simple: Option<String>,
    #[serde(default)]
    pub rhai: Option<String>,
    #[serde(default)]
    pub jsonpath: Option<String>,
    #[serde(default)]
    pub xpath: Option<String>,
    /// Inline JavaScript expression shorthand; lowers to language `js`.
    #[serde(default)]
    pub js: Option<String>,
    /// Inline MiniJinja template shorthand; lowers to language `minijinja`.
    #[serde(default)]
    pub minijinja: Option<String>,
}

fn default_split_aggregation() -> String {
    "last_wins".to_string()
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct AggregateStep {
    pub aggregate: AggregateData,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct AggregateData {
    #[serde(default)]
    pub header: String,
    #[serde(default)]
    pub correlation_key: Option<String>,
    #[serde(default)]
    pub completion_size: Option<usize>,
    #[serde(default)]
    pub completion_timeout_ms: Option<u64>,
    #[serde(default)]
    pub completion_predicate: Option<PredicateBlock>,
    #[serde(default = "default_aggregate_strategy")]
    pub strategy: String,
    #[serde(default)]
    pub max_buckets: Option<usize>,
    /// Upper bound on exchanges buffered inside one correlation bucket
    /// (audit 2026-08-31, F6-2). Absent = builder default (10_000).
    #[serde(default)]
    pub max_bucket_size: Option<usize>,
    #[serde(default)]
    pub bucket_ttl_ms: Option<u64>,
    #[serde(default)]
    pub force_completion_on_stop: Option<bool>,
    #[serde(default)]
    pub discard_on_timeout: Option<bool>,
}

fn default_aggregate_strategy() -> String {
    "collect_all".to_string()
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WireTapStep {
    pub wire_tap: String,
    #[serde(default, deserialize_with = "deserialize_string_parameters")]
    pub parameters: BTreeMap<String, String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct MulticastStep {
    pub multicast: MulticastData,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct MulticastData {
    #[serde(default)]
    pub parallel: bool,
    #[serde(default)]
    pub parallel_limit: Option<usize>,
    #[serde(default)]
    pub stop_on_exception: bool,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default = "default_multicast_aggregation")]
    pub aggregation: String,
    #[serde(default)]
    pub steps: Vec<RouteDslStep>,
}

fn default_multicast_aggregation() -> String {
    "last_wins".to_string()
}

/// Authored `transacted:` block (sqltrans, slice 1).
///
/// Mirrors the sibling composite steps ([`MulticastStep`]): the enum payload
/// wraps the authored key, and [`TransactedData`] carries the block body.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct TransactedStep {
    /// The authored `transacted:` block body.
    pub transacted: TransactedData,
}

/// Body of an authored `transacted:` block.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct TransactedData {
    /// Datasource whose transaction manager scopes the block.
    pub datasource: String,
    /// Block body, compiled as one transacted section.
    #[serde(default)]
    pub steps: Vec<RouteDslStep>,
}

/// Keys a `transacted:` block accepts; everything else is an authoring error.
const TRANSACTED_KEYS: [&str; 2] = ["datasource", "steps"];

/// Reject unknown keys inside every `transacted:` block, naming each one.
///
/// [`RouteDslStep`] is `#[serde(untagged)]`, which swallows the per-variant
/// `unknown_field` message (the same limitation pinned by
/// `yaml_rejects_authored_request_borne_marker` in `yaml.rs`): a typo inside a
/// block would surface only as "did not match any variant". The raw document
/// is therefore inspected before typed conversion — map keys are collected,
/// the known set is subtracted, and the unknown keys are named. Requires no
/// schema knowledge: any mapping whose `transacted` value is a mapping is
/// checked, wherever it appears in the document.
///
/// Malformed YAML returns `Ok(())` on purpose: the typed parse owns that error
/// (and its logging policy), so this pre-scan never masks or reclassifies it.
/// The JSON loader calls this on its own document text — JSON is a YAML 1.2
/// subset, and a malformed document fails the same way.
pub(crate) fn reject_unknown_transacted_keys(yaml: &str) -> Result<(), String> {
    // Cheap guard: the typed parse is the hot path and most documents have no
    // block at all. A bean/header/etc. literally named `transacted` elsewhere
    // also trips it: a harmless extra re-parse, the typed parse owns the
    // verdict — accepted coupling.
    if !yaml.contains("transacted") {
        return Ok(());
    }
    let Ok(doc) = serde_yml::from_str::<serde_yml::Value>(yaml) else {
        return Ok(());
    };
    let mut unknown = std::collections::BTreeSet::new();
    collect_unknown_transacted_keys(&doc, &mut unknown);
    if unknown.is_empty() {
        return Ok(());
    }
    Err(format!(
        "transacted: unknown key(s) inside the block: {} (expected: datasource, steps)",
        unknown.into_iter().collect::<Vec<_>>().join(", ")
    ))
}

fn collect_unknown_transacted_keys(
    value: &serde_yml::Value,
    unknown: &mut std::collections::BTreeSet<String>,
) {
    match value {
        serde_yml::Value::Mapping(map) => {
            if let Some(serde_yml::Value::Mapping(block)) = map.get("transacted") {
                for key in block.keys() {
                    if TRANSACTED_KEYS.contains(&key.as_str()) {
                        continue;
                    }
                    unknown.insert(key.to_string());
                }
            }
            for nested in map.values() {
                collect_unknown_transacted_keys(nested, unknown);
            }
        }
        serde_yml::Value::Sequence(items) => {
            for item in items {
                collect_unknown_transacted_keys(item, unknown);
            }
        }
        _ => {}
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ScatterGatherStep {
    pub scatter_gather: ScatterGatherData,
}

/// Scatter-Gather EIP — stateless parallel fan-out + gather.
/// Lowers to Multicast with aggregation. No correlation key
/// (spec §5 "correlation key" wording corrected: stateless form
/// has none; stateful aggregation is the separate Aggregator EIP).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ScatterGatherData {
    #[serde(default)]
    pub endpoints: Vec<String>,
    #[serde(default = "default_multicast_aggregation")]
    pub aggregation: String,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct StopStep {
    pub stop: bool,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct StreamCacheStep {
    pub stream_cache: StreamCacheBody,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(untagged)]
#[cfg_attr(feature = "schema", schemars(untagged))]
pub enum StreamCacheBody {
    Enabled(bool),
    Config(StreamCacheConfig),
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct StreamCacheConfig {
    #[serde(default)]
    pub threshold: Option<usize>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ScriptStep {
    pub script: ScriptData,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ConvertBodyToStep {
    pub convert_body_to: String,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct MarshalStep {
    pub marshal: String,
    #[serde(default)]
    pub config: Option<serde_json::Value>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct UnmarshalStep {
    pub unmarshal: String,
    /// Optional JSON Schema. When present, the compiled UnmarshalService is
    /// wrapped with a `JsonSchemaValidateService` that returns
    /// `CamelError::ValidationError` (→ 400 Bad Request) on a mismatch.
    /// Only effective when the format parses to `Body::Json` (currently `json`
    /// is the only format that produces JSON in v1).
    #[serde(default)]
    pub schema: Option<serde_json::Value>,
    #[serde(default)]
    pub config: Option<serde_json::Value>,
    /// Programmatic-only marker for the REST binding-injected request
    /// unmarshal (ADR-0096): distinguishes the framework-generated step from
    /// an authored `unmarshal` when mapping fault blame. Not authorable in
    /// YAML — `deny_unknown_fields` rejects it in route files.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    #[cfg_attr(feature = "schema", ts(skip))]
    pub request_borne: bool,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ValidateStep {
    pub validate: String,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ClaimCheckStep {
    pub claim_check: ClaimCheckBody,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ClaimCheckBody {
    /// Name of the registered ClaimCheckRepository (e.g. "memory").
    pub repository: String,
    /// Operation: "set", "get", "get_and_remove", "push", "pop".
    pub operation: String,
    /// Simple-language expression for the claim-check key (e.g. "${header.claimKey}").
    pub key: String,
    /// Optional filter string for selective merge-back during checkout operations.
    /// Grammar: comma-separated tokens with optional `+`/`-`/`--` prefix.
    #[serde(default)]
    pub filter: Option<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct SamplingStep {
    pub sampling: SamplingBody,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(untagged)]
#[cfg_attr(feature = "schema", schemars(untagged))]
pub enum SamplingBody {
    /// Shorthand: `sampling: 5` (period)
    Short(usize),
    /// Full form: `sampling: { period: 5 }`
    Full(SamplingConfig),
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct SamplingConfig {
    pub period: usize,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct SortStep {
    pub sort: SortBody,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct SortBody {
    /// Expression that extracts a sort key from each body element (e.g. simple: "${body.field}").
    pub expression: String,
    /// Reverse (descending) sort. Default false.
    #[serde(default)]
    pub reverse: bool,
    /// Optional language specification (default: "simple").
    #[serde(default)]
    pub language: Option<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct IdempotentConsumerStep {
    pub idempotent_consumer: IdempotentConsumerBody,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct IdempotentConsumerBody {
    /// Name of the registered IdempotentRepository (e.g. `"memory"`).
    pub repository: String,
    /// Simple-language expression that extracts the message-id (e.g. `"${header.messageId}"`).
    pub expression: String,
    /// Child sub-pipeline executed on first-time (non-duplicate) exchanges.
    #[serde(default)]
    pub steps: Vec<RouteDslStep>,
    /// Reserve the key before running the child (default `false`).
    #[serde(default)]
    pub eager: Option<bool>,
    /// When `eager`, remove the key if the child fails (default: `true` under
    /// `eager`, `false` otherwise). An explicit `false` under `eager` keeps an
    /// at-most-once contract and emits a load-time warning.
    #[serde(default)]
    pub remove_on_failure: Option<bool>,
    /// Missing-key policy: `"fail"` (default) or `"process"`. Invalid values
    /// fail compile (canonical/programmatic path) with an error naming the
    /// field. `null` is valid and means the default.
    #[cfg_attr(
        feature = "schema",
        schemars(extend("enum" = json!(["fail", "process", null])))
    )]
    #[serde(default)]
    pub on_missing_key: Option<String>,
    /// Optional namespace prefix: when set, the step composes
    /// `{namespace}:{key}` for every repository operation (including `claim`,
    /// `take_over`, `commit`, and `release`), so two steps with different
    /// namespaces never treat each other's keys as duplicates on a shared
    /// repository. Must match `^[A-Za-z0-9._-]{1,64}$`; invalid values fail
    /// route compile.
    #[serde(default)]
    pub namespace: Option<String>,
    /// Lease duration for the eager claim (ADR-0105); humantime string,
    /// default `300s`, bounds `1s..=24h`; validated at route compile.
    #[serde(default)]
    pub reservation_ttl: Option<String>,
}

/// Cache EIP step — puts/stores an exchange result in a `CacheRepository`.
///
/// Short-hand (`cache: "redis-cache"`) uses the URI directly as repository
/// name. Full form (`cache: { repository: ..., key: ..., ... }`) supplies the
/// full configuration with an `on_miss` sub-pipeline.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct CacheStep {
    pub cache: CacheBody,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(untagged)]
#[cfg_attr(feature = "schema", schemars(untagged))]
pub enum CacheBody {
    /// Shorthand: `cache: "redis-cache"` (repository name).
    Uri(String),
    /// Full form: `cache: { repository: ..., key: ..., ... }`.
    Full(CacheConfig),
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct CacheConfig {
    /// Name of the registered CacheRepository (optional; defaults to system default).
    pub repository: Option<String>,
    /// Simple-language expression for the cache key.
    pub key: String,
    /// Optional TTL expression/"duration string" (e.g. "60s", "5m").
    #[serde(default)]
    pub ttl: Option<String>,
    /// Maximum bytes per cache entry (optional).
    #[serde(default)]
    pub max_entry_bytes: Option<usize>,
    /// Coalesce concurrent misses on the same key into a single `on_miss` run
    /// (singleflight). Absent/null means `false`.
    #[serde(default)]
    pub coalesce_misses: Option<bool>,
    /// Child sub-pipeline executed on cache miss.
    #[serde(default)]
    pub on_miss: Vec<RouteDslStep>,
}

/// Cache Invalidate step — removes an entry from a CacheRepository.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct CacheInvalidateStep {
    pub cache_invalidate: CacheInvalidateBody,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct CacheInvalidateBody {
    /// Name of the registered CacheRepository (optional; defaults to system default).
    pub repository: Option<String>,
    /// Simple-language expression for the exact cache key to invalidate.
    /// Mutually exclusive with `key_prefix` (exactly one of the two).
    #[serde(default)]
    pub key: Option<String>,
    /// Simple-language expression for the namespace prefix to invalidate.
    /// Mutually exclusive with `key` (exactly one of the two).
    #[serde(default)]
    pub key_prefix: Option<String>,
}

/// Cache Peek Stale step — returns cached data even if TTL has expired.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct CachePeekStaleStep {
    pub cache_peek_stale: CachePeekStaleBody,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct CachePeekStaleBody {
    /// Name of the registered CacheRepository (optional; defaults to system default).
    pub repository: Option<String>,
    /// Simple-language expression for the cache key to peek.
    pub key: String,
    /// On-miss policy: `"stop"` (default) or `"continue"`. Invalid values fail YAML
    /// conversion (named value) and compile (canonical/programmatic path).
    /// `null` is valid and means the default.
    #[cfg_attr(
        feature = "schema",
        schemars(extend("enum" = json!(["stop", "continue", null])))
    )]
    pub on_miss: Option<String>,
}

/// Cache Clear step — removes all entries from a CacheRepository.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct CacheClearStep {
    pub cache_clear: CacheClearBody,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct CacheClearBody {
    /// Name of the registered CacheRepository (optional; defaults to system default).
    pub repository: Option<String>,
}

/// Cache Stats step — emits the repository stats as a JSON body.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct CacheStatsStep {
    pub cache_stats: CacheStatsBody,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct CacheStatsBody {
    /// Name of the registered CacheRepository (optional; defaults to system default).
    pub repository: Option<String>,
}

/// `metric:` step — declares user telemetry instruments for the route.
///
/// The body is the validated-at-load grammar owned by
/// [`camel_api::user_metrics`]: an optional counter (`inc`) and an optional
/// histogram (`record`), at least one of which must be present. The
/// `at-least-one` rule is enforced at load, not by the derived schema.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct MetricStep {
    /// The declared instruments (`inc` and/or `record`).
    pub metric: camel_api::user_metrics::MetricStepSpec,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct EnrichStep {
    pub enrich: EnrichBody,
    #[serde(default, deserialize_with = "deserialize_string_parameters")]
    pub parameters: BTreeMap<String, String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct PollEnrichStep {
    pub poll_enrich: EnrichBody,
    #[serde(default, deserialize_with = "deserialize_string_parameters")]
    pub parameters: BTreeMap<String, String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(untagged)]
#[cfg_attr(feature = "schema", schemars(untagged))]
pub enum EnrichBody {
    /// Shorthand: `enrich: "file:..."` or `poll_enrich: "file:..."`
    Uri(String),
    /// Full form: `enrich: { uri: "...", strategy: "...", timeout: ... }`
    Full(EnrichConfig),
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct EnrichConfig {
    pub uri: String,
    #[serde(default)]
    pub strategy: Option<String>,
    #[serde(default)]
    pub timeout: Option<u64>,
    #[serde(default, deserialize_with = "deserialize_string_parameters")]
    pub parameters: BTreeMap<String, String>,
}

/// `script:` step payload. Exactly one source form: `language`+`source`, or
/// `source_file` (with optional `language`) which resolves to inline source
/// at load time.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct ScriptData {
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// Path to a script file, resolved relative to the route file and read at
    /// load time; the extension picks the language unless `language` is set.
    #[serde(default)]
    pub source_file: Option<String>,
    /// Inline JavaScript expression shorthand; lowers to language `js`.
    #[serde(default)]
    pub js: Option<String>,
    /// Inline MiniJinja template shorthand; lowers to language `minijinja`.
    #[serde(default)]
    pub minijinja: Option<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ThrottleStep {
    pub throttle: ThrottleData,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ThrottleData {
    pub max_requests: usize,
    #[serde(default = "default_throttle_period_secs")]
    pub period_secs: u64,
    #[serde(default)]
    pub strategy: Option<String>,
    #[serde(default)]
    pub steps: Vec<RouteDslStep>,
}

fn default_throttle_period_secs() -> u64 {
    1
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct LoadBalanceStep {
    pub load_balance: LoadBalanceData,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct LoadBalanceData {
    #[serde(default = "default_lb_strategy")]
    pub strategy: String,
    #[serde(default)]
    pub distribution_ratio: Option<String>,
    #[serde(default)]
    pub steps: Vec<RouteDslStep>,
}

fn default_lb_strategy() -> String {
    "round_robin".to_string()
}

// ---------------------------------------------------------------------------
// Template support types (Phase 4)
// ---------------------------------------------------------------------------

/// A reusable route template declared in YAML/JSON.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslTemplate {
    pub id: String,
    #[serde(default)]
    pub parameters: Vec<RouteDslTemplateParameter>,
    #[serde(default)]
    pub routes: Vec<serde_yml::Value>,
}

/// A single parameter that a route template accepts.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslTemplateParameter {
    /// The parameter name (used inside `{{name}}` placeholders).
    pub name: String,
    /// Optional default value used when the caller does not supply one.
    #[serde(default)]
    pub default_value: Option<String>,
    /// Optional human-readable description.
    #[serde(default)]
    pub description: Option<String>,
    /// The declared data type of this parameter.
    #[serde(default, rename = "type")]
    pub parameter_type: camel_api::template::TemplateParamType,
}

/// A request to instantiate a template with concrete parameter values.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslTemplatedRoute {
    pub route_template_ref: String,
    /// Optional explicit route id for the resulting instance.
    #[serde(default)]
    pub route_id: Option<String>,
    /// Concrete parameter values keyed by parameter name.
    #[serde(default)]
    pub parameters: BTreeMap<String, String>,
}

// ---------------------------------------------------------------------------
// REST DSL types (Phase 1)
// ---------------------------------------------------------------------------

/// A top-level REST block (`rest:` in YAML/JSON).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslRest {
    /// Listen host address.
    #[serde(default = "default_rest_host")]
    pub host: String,
    /// Listen port.
    #[serde(default = "default_rest_port")]
    pub port: u16,
    /// Base path for all operations in this block (e.g. `/api/users`).
    #[serde(default)]
    pub path: String,
    /// Route-level authorization policy applied to EVERY operation in this
    /// block (`unify-transport-auth`, Task 2.10). Lowering copies it onto
    /// each lowered route, so enforcement is route-level — the same
    /// mechanism `http:` routes use. Same surface and load-time validation
    /// as `RouteDslRoute.security_policy` (the lowered routes run the shared
    /// conversion in `yaml.rs`). Absent means the lowered routes carry no
    /// policy (Public under the kernel gate).
    #[serde(default)]
    pub security_policy: Option<RouteDslSecurityPolicy>,
    /// Route-level business error to HTTP status mapping for EVERY operation
    /// in this block (business-error-model Task 2.2). The table mirrors
    /// [`camel_api::HttpErrorMapping`] with serde maps; lowering validates it
    /// with the same load-time rules as the camel-api type (non-blank keys,
    /// 400-599 values) and copies it onto each lowered route's
    /// `http_error_mapping` seam field. This rest block is the ONLY
    /// document-level authoring path — plain-route YAML authoring is deferred
    /// to the phase-3 errors catalog (owner decision Q5), and
    /// `deny_unknown_fields` keeps the key rejected on route documents.
    #[serde(default)]
    pub error_mapping: Option<HttpErrorMappingTable>,
    /// Operations for this block, each carrying its own HTTP method.
    #[serde(default)]
    pub operations: Vec<RouteDslRestOperation>,
}

/// The DSL-side serde surface of a business error to HTTP status table
/// (review m2): mirrors [`camel_api::HttpErrorMapping`]'s `{codes, kinds}`
/// with plain serde maps so the rest block stays schema/ts-derived. Both
/// tables are exact, case-sensitive string keys to client/server statuses;
/// load-time validation rejects blank keys and values outside `400..=599`.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HttpErrorMappingTable {
    /// Exact business error code to HTTP status.
    #[serde(default)]
    pub codes: std::collections::BTreeMap<String, u16>,
    /// Exact business error kind to HTTP status.
    #[serde(default)]
    pub kinds: std::collections::BTreeMap<String, u16>,
}

/// Binding mode for a REST operation: automatic structured binding (`json`,
/// `form`, or `xml`), or `raw` passthrough with no automatic binding steps.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RouteDslRestBinding {
    /// Automatic JSON unmarshal/marshal pipeline (v1 behavior; default).
    Json,
    /// application/x-www-form-urlencoded structured binding (form ⇄ JSON object).
    Form,
    /// XML structured binding (XML body -> JSON -> XML body).
    Xml,
    /// No automatic binding steps; declared media used verbatim.
    Raw,
}

/// A single REST operation (identified by its `method` field).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslRestOperation {
    /// HTTP method for this operation (e.g. `GET`, `post`). Case-insensitive;
    /// validated against the known-verb set during lowering.
    pub method: String,
    /// Sub-path relative to the parent RouteDslRest path.
    #[serde(default = "default_operation_path")]
    pub path: String,
    /// Optional unique identifier for this operation.
    #[serde(default)]
    pub operation_id: Option<String>,
    /// Endpoint URI to route matching requests to (e.g. `bean:userService`).
    #[serde(default)]
    pub to: Option<String>,
    /// Child sub-pipeline steps.
    #[serde(default)]
    pub steps: Vec<RouteDslStep>,
    /// Default content-type consumed by this operation.
    #[serde(default = "default_consumes")]
    pub consumes: String,
    /// Default content-type produced by this operation.
    #[serde(default = "default_produces")]
    pub produces: String,
    /// Optional binding mode: `json` (default), `raw`, `form`, or `xml`.
    /// Never inferred from media type.
    #[serde(default)]
    pub binding: Option<RouteDslRestBinding>,
    /// Expected success HTTP status code (e.g. 200, 201).
    #[serde(default)]
    pub success_status: Option<u16>,
    /// Optional request body schema.
    #[serde(default)]
    pub request_schema: Option<serde_json::Value>,
    /// Response definition.
    #[serde(default)]
    pub response: Option<RouteDslRestResponse>,
    /// Optional description of this operation.
    #[serde(default)]
    pub description: Option<String>,
    /// Additional operation parameters.
    #[serde(default)]
    pub parameters: BTreeMap<String, serde_json::Value>,
}

/// Response definition for a REST operation.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RouteDslRestResponse {
    /// Optional response description.
    #[serde(default)]
    pub description: Option<String>,
    /// Response body schema.
    #[serde(default)]
    pub schema: Option<serde_json::Value>,
    /// Response headers map.
    #[serde(default)]
    pub headers: BTreeMap<String, serde_json::Value>,
}

fn default_rest_host() -> String {
    "0.0.0.0".to_string()
}

fn default_rest_port() -> u16 {
    8080
}

fn default_operation_path() -> String {
    "/".to_string()
}

fn default_consumes() -> String {
    "application/json".to_string()
}

fn default_produces() -> String {
    "application/json".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_values() {
        assert!(default_true());
        assert_eq!(default_startup_order(), 1000);
        assert_eq!(default_initial_delay_ms(), 100);
        assert_eq!(default_multiplier(), 2.0);
        assert_eq!(default_max_delay_ms(), 10_000);
        assert_eq!(default_jitter_factor(), 0.0);
        assert_eq!(default_failure_threshold(), 5);
        assert_eq!(default_open_duration_ms(), 30_000);
        assert_eq!(default_split_aggregation(), "last_wins");
        assert_eq!(default_aggregate_strategy(), "collect_all");
        assert_eq!(default_multicast_aggregation(), "last_wins");
        assert_eq!(default_throttle_period_secs(), 1);
        assert_eq!(default_lb_strategy(), "round_robin");
        assert_eq!(default_uri_delimiter(), ",");
        assert_eq!(default_cache_size(), 1000);
        assert_eq!(default_max_iterations(), 1000);
        assert_eq!(default_rest_host(), "0.0.0.0");
        assert_eq!(default_rest_port(), 8080);
        assert_eq!(default_operation_path(), "/");
        assert_eq!(default_consumes(), "application/json");
        assert_eq!(default_produces(), "application/json");
    }

    #[test]
    fn parse_minimal_route() {
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        assert_eq!(parsed.routes.len(), 1);
        assert_eq!(parsed.routes[0].id, "r1");
        assert_eq!(parsed.routes[0].from, "direct:start");
        assert!(parsed.routes[0].auto_startup);
        assert_eq!(parsed.routes[0].startup_order, 1000);
        assert!(parsed.routes[0].steps.is_empty());
    }

    #[test]
    fn parse_route_with_concurrency() {
        let yaml = r#"
routes:
  - id: r2
    from: timer:tick
    concurrent: 4
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        assert_eq!(parsed.routes[0].concurrent, Some(4));
        assert!(!parsed.routes[0].sequential);
    }

    #[test]
    fn parse_route_with_error_handler() {
        let yaml = r#"
routes:
  - id: r3
    from: direct:in
    error_handler:
      dead_letter_channel: log:dlq
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        let eh = parsed.routes[0].error_handler.as_ref().unwrap();
        assert_eq!(eh.dead_letter_channel.as_deref(), Some("log:dlq"));
    }

    #[test]
    fn parse_route_with_circuit_breaker() {
        let yaml = r#"
routes:
  - id: r4
    from: direct:in
    circuit_breaker:
      failure_threshold: 3
      open_duration_ms: 5000
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        let cb = parsed.routes[0].circuit_breaker.as_ref().unwrap();
        assert_eq!(cb.failure_threshold, 3);
        assert_eq!(cb.open_duration_ms, 5000);
    }

    #[test]
    fn parse_circuit_breaker_defaults() {
        let yaml = r#"
routes:
  - id: r5
    from: direct:in
    circuit_breaker: {}
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        let cb = parsed.routes[0].circuit_breaker.as_ref().unwrap();
        assert_eq!(cb.failure_threshold, 5);
        assert_eq!(cb.open_duration_ms, 30_000);
    }

    #[test]
    fn parse_to_step() {
        let yaml = r#"
routes:
  - id: r6
    from: direct:start
    steps:
      - to: log:out
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        assert_eq!(parsed.routes[0].steps.len(), 1);
    }

    #[test]
    fn parse_delay_short_form() {
        let yaml = r#"
routes:
  - id: r7
    from: direct:start
    steps:
      - delay: 500
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        match &parsed.routes[0].steps[0] {
            RouteDslStep::Delay(d) => match &d.delay {
                DelayBody::Short(ms) => assert_eq!(*ms, 500),
                _ => panic!("expected short form"),
            },
            _ => panic!("expected delay step"),
        }
    }

    #[test]
    fn parse_delay_full_form() {
        let yaml = r#"
routes:
  - id: r8
    from: direct:start
    steps:
      - delay:
          delay_ms: 200
          dynamic_header: X-Delay
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        match &parsed.routes[0].steps[0] {
            RouteDslStep::Delay(d) => match &d.delay {
                DelayBody::Full(cfg) => {
                    assert_eq!(cfg.delay_ms, 200);
                    assert_eq!(cfg.dynamic_header.as_deref(), Some("X-Delay"));
                }
                _ => panic!("expected full form"),
            },
            _ => panic!("expected delay step"),
        }
    }

    #[test]
    fn parse_redelivery_policy_defaults() {
        let yaml = r#"
routes:
  - id: r9
    from: direct:in
    error_handler:
      retry:
        max_attempts: 3
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        let retry = parsed.routes[0]
            .error_handler
            .as_ref()
            .unwrap()
            .retry
            .as_ref()
            .unwrap();
        assert_eq!(retry.max_attempts, 3);
        assert_eq!(retry.initial_delay_ms, 100);
        assert_eq!(retry.multiplier, 2.0);
        assert_eq!(retry.max_delay_ms, 10_000);
        assert_eq!(retry.jitter_factor, 0.0);
    }

    #[test]
    fn parse_stream_cache_bool() {
        let yaml = r#"
routes:
  - id: r10
    from: direct:start
    steps:
      - stream_cache: true
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        match &parsed.routes[0].steps[0] {
            RouteDslStep::StreamCache(s) => match &s.stream_cache {
                StreamCacheBody::Enabled(b) => assert!(*b),
                _ => panic!("expected enabled"),
            },
            _ => panic!("expected stream_cache"),
        }
    }

    #[test]
    fn parse_stop_step() {
        let yaml = r#"
routes:
  - id: r11
    from: direct:start
    steps:
      - stop: true
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        match &parsed.routes[0].steps[0] {
            RouteDslStep::Stop(s) => assert!(s.stop),
            _ => panic!("expected stop"),
        }
    }

    #[test]
    fn parse_convert_body_to() {
        let yaml = r#"
routes:
  - id: r12
    from: direct:start
    steps:
      - convert_body_to: json
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        match &parsed.routes[0].steps[0] {
            RouteDslStep::ConvertBodyTo(s) => assert_eq!(s.convert_body_to, "json"),
            _ => panic!("expected convert_body_to"),
        }
    }

    #[test]
    fn parse_marshal_unmarshal() {
        let yaml = r#"
routes:
  - id: r13
    from: direct:start
    steps:
      - marshal: protobuf
      - unmarshal: protobuf
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        assert_eq!(parsed.routes[0].steps.len(), 2);
    }

    #[test]
    fn parse_bean_step() {
        let yaml = r#"
routes:
  - id: r14
    from: direct:start
    steps:
      - bean:
          name: myBean
          method: handle
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        match &parsed.routes[0].steps[0] {
            RouteDslStep::Bean(b) => {
                assert_eq!(b.bean.name, "myBean");
                assert_eq!(b.bean.method, "handle");
            }
            _ => panic!("expected bean"),
        }
    }

    #[test]
    fn parse_script_step() {
        let yaml = r#"
routes:
  - id: r15
    from: direct:start
    steps:
      - script:
          language: rhai
          source: "1 + 1"
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        match &parsed.routes[0].steps[0] {
            RouteDslStep::Script(s) => {
                assert_eq!(s.script.language.as_deref(), Some("rhai"));
                assert_eq!(s.script.source.as_deref(), Some("1 + 1"));
            }
            _ => panic!("expected script"),
        }
    }

    // --- Template AST tests (Phase 4) ---

    #[test]
    fn parse_yaml_with_templates_and_templated_routes() {
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
templates:
  - id: http-route
    parameters:
      - name: path
        default_value: /api
        description: The REST path
    routes:
      - id: "instance-route"
        from: "rest:{{path}}"
        steps:
          - to: "log:info"
templated_routes:
  - route_template_ref: http-route
    route_id: my-http-route
    parameters:
      path: /users
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        assert_eq!(parsed.routes.len(), 1);
        assert_eq!(parsed.templates.len(), 1);
        assert_eq!(parsed.templated_routes.len(), 1);

        let tpl = &parsed.templates[0];
        assert_eq!(tpl.id, "http-route");
        assert_eq!(tpl.parameters.len(), 1);
        assert_eq!(tpl.parameters[0].name, "path");
        assert_eq!(tpl.parameters[0].default_value.as_deref(), Some("/api"));
        assert_eq!(
            tpl.parameters[0].description.as_deref(),
            Some("The REST path")
        );

        let tr = &parsed.templated_routes[0];
        assert_eq!(tr.route_template_ref, "http-route");
        assert_eq!(tr.route_id.as_deref(), Some("my-http-route"));
        assert_eq!(tr.parameters["path"], "/users");
    }

    #[test]
    fn parse_yaml_backward_compat_no_templates() {
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - to: log:info
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        assert_eq!(parsed.routes.len(), 1);
        assert!(parsed.templates.is_empty());
        assert!(parsed.templated_routes.is_empty());
    }

    #[test]
    fn parse_yaml_template_with_empty_parameters() {
        let yaml = r#"
routes: []
templates:
  - id: simple-tpl
    routes:
      - id: simple-route
        from: timer:tick
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        assert_eq!(parsed.templates.len(), 1);
        assert!(parsed.templates[0].parameters.is_empty());
    }

    #[test]
    fn parse_yaml_templated_routes_with_defaults() {
        let yaml = r#"
routes: []
templated_routes:
  - route_template_ref: my-tpl
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        assert_eq!(parsed.templated_routes.len(), 1);
        let tr = &parsed.templated_routes[0];
        assert_eq!(tr.route_template_ref, "my-tpl");
        assert!(tr.route_id.is_none());
        assert!(tr.parameters.is_empty());
    }

    // ── REST DSL tests (Phase 1) ──

    #[test]
    fn parse_rest_block_basic() {
        let yaml = r#"
rest:
  - host: 0.0.0.0
    port: 8080
    path: /users
    operations:
      - method: GET
        path: /{id}
        operation_id: getUser
        to: bean:userService
        produces: application/json
      - method: POST
        operation_id: createUser
        consumes: application/json
        produces: application/json
        success_status: 201
        to: bean:createUser
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        assert_eq!(parsed.rest.len(), 1);
        let rest = &parsed.rest[0];
        assert_eq!(rest.host, "0.0.0.0");
        assert_eq!(rest.port, 8080);
        assert_eq!(rest.path, "/users");
        assert_eq!(rest.operations.len(), 2);

        let get_op = &rest.operations[0];
        assert_eq!(get_op.method, "GET");
        assert_eq!(get_op.path, "/{id}");
        assert_eq!(get_op.operation_id.as_deref(), Some("getUser"));
        assert_eq!(get_op.to.as_deref(), Some("bean:userService"));
        assert_eq!(get_op.produces, "application/json");

        let post_op = &rest.operations[1];
        assert_eq!(post_op.method, "POST");
        assert_eq!(post_op.operation_id.as_deref(), Some("createUser"));
        assert_eq!(post_op.consumes, "application/json");
        assert_eq!(post_op.produces, "application/json");
        assert_eq!(post_op.success_status, Some(201));
        assert_eq!(post_op.to.as_deref(), Some("bean:createUser"));
    }

    #[test]
    fn parse_rest_defaults() {
        let yaml = r#"
rest:
  - path: /api
    operations:
      - method: GET
        to: direct:handler
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        let rest = &parsed.rest[0];
        assert_eq!(rest.host, "0.0.0.0");
        assert_eq!(rest.port, 8080);
        assert_eq!(rest.path, "/api");
        let op = &rest.operations[0];
        assert_eq!(op.method, "GET");
        assert_eq!(op.path, "/");
        assert_eq!(op.consumes, "application/json");
        assert_eq!(op.produces, "application/json");
        assert!(op.success_status.is_none());
        assert!(op.response.is_none());
        assert!(op.steps.is_empty());
    }

    #[test]
    fn parse_rest_binding_default_is_none() {
        let yaml = r#"
rest:
  - path: /api
    operations:
      - method: GET
        to: direct:handler
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        let op = &parsed.rest[0].operations[0];
        assert!(op.binding.is_none());
    }

    #[test]
    fn parse_rest_binding_explicit_raw() {
        let yaml = r#"
rest:
  - path: /api
    operations:
      - method: GET
        to: direct:handler
        binding: raw
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        let op = &parsed.rest[0].operations[0];
        assert_eq!(op.binding, Some(RouteDslRestBinding::Raw));
    }

    #[test]
    fn parse_rest_binding_explicit_json() {
        let yaml = r#"
rest:
  - path: /api
    operations:
      - method: GET
        to: direct:handler
        binding: json
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        let op = &parsed.rest[0].operations[0];
        assert_eq!(op.binding, Some(RouteDslRestBinding::Json));
    }

    #[test]
    fn parse_rest_binding_invalid_value_fails() {
        let yaml = r#"
rest:
  - path: /api
    operations:
      - method: GET
        to: direct:handler
        binding: yaml
"#;
        let result = serde_yml::from_str::<RouteDslRoutes>(yaml);
        let err = result.err().expect("invalid binding value must fail");
        let msg = err.to_string();
        assert!(msg.contains("unknown variant"), "got: {msg}");
        assert!(msg.contains("json"), "got: {msg}");
        assert!(msg.contains("raw"), "got: {msg}");
    }

    #[test]
    fn parse_rest_binding_xml() {
        let yaml = r#"
rest:
  - path: /api
    operations:
      - method: GET
        to: direct:handler
        binding: xml
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        let op = &parsed.rest[0].operations[0];
        assert_eq!(op.binding, Some(RouteDslRestBinding::Xml));
    }

    #[test]
    fn parse_rest_empty() {
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        assert!(parsed.rest.is_empty());
    }

    #[test]
    fn parse_rest_multiple_blocks() {
        let yaml = r#"
rest:
  - path: /users
    operations:
      - method: GET
        to: direct:handleUsers
  - path: /orders
    operations:
      - method: GET
        to: direct:handleOrders
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        assert_eq!(parsed.rest.len(), 2);
        assert_eq!(parsed.rest[0].path, "/users");
        assert_eq!(parsed.rest[1].path, "/orders");
    }

    #[test]
    fn parse_rest_backward_compat_no_rest() {
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - to: log:info
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        assert_eq!(parsed.routes.len(), 1);
        assert!(parsed.rest.is_empty());
    }

    #[test]
    fn parse_rest_and_routes_together() {
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - to: log:info
rest:
  - host: localhost
    port: 3000
    path: /api
    operations:
      - method: GET
        to: direct:apiHandler
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        assert_eq!(parsed.routes.len(), 1);
        assert_eq!(parsed.rest.len(), 1);
        assert_eq!(parsed.rest[0].host, "localhost");
        assert_eq!(parsed.rest[0].port, 3000);
        assert_eq!(parsed.rest[0].path, "/api");
        assert_eq!(parsed.rest[0].operations.len(), 1);
        assert_eq!(parsed.rest[0].operations[0].method, "GET");
    }

    #[test]
    fn parse_rest_with_response() {
        let yaml = r#"
rest:
  - path: /api
    operations:
      - method: GET
        path: /items
        to: direct:listItems
        response:
          description: A list of items
          schema:
            type: array
            items:
              type: string
          headers:
            X-Total-Count:
              type: integer
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        let rest = &parsed.rest[0];
        let op = &rest.operations[0];
        let resp = op.response.as_ref().unwrap();
        assert_eq!(resp.description.as_deref(), Some("A list of items"));
        assert!(resp.schema.is_some());
        assert!(resp.headers.contains_key("X-Total-Count"));
    }

    #[test]
    fn parse_rest_with_request_schema_and_parameters() {
        let yaml = r#"
rest:
  - path: /api
    operations:
      - method: POST
        path: /create
        to: direct:create
        request_schema:
          type: object
          properties:
            name:
              type: string
        parameters:
          limit:
            type: integer
          offset:
            type: integer
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        let op = &parsed.rest[0].operations[0];
        assert!(op.request_schema.is_some());
        assert!(op.parameters.contains_key("limit"));
        assert!(op.parameters.contains_key("offset"));
    }

    #[test]
    fn circuit_breaker_rejects_typo_field() {
        let yaml = r#"
failure_threshhold: 5
open_duration_ms: 10000
"#;
        let result: Result<RouteDslCircuitBreaker, _> = serde_yml::from_str(yaml);
        assert!(
            result.is_err(),
            "typo 'failure_threshhold' must be rejected by deny_unknown_fields"
        );
    }

    #[test]
    fn parse_rest_multiple_verbs_in_one_block() {
        let yaml = r#"
rest:
  - path: /api
    operations:
      - method: GET
        path: /items
        to: direct:getItems
      - method: POST
        path: /items
        to: direct:createItem
      - method: PUT
        path: /items/{id}
        to: direct:updateItem
      - method: DELETE
        path: /items/{id}
        to: direct:deleteItem
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        let ops = &parsed.rest[0].operations;
        assert_eq!(ops.len(), 4);
        assert_eq!(ops[0].method, "GET");
        assert_eq!(ops[1].method, "POST");
        assert_eq!(ops[2].method, "PUT");
        assert_eq!(ops[3].method, "DELETE");
    }

    #[cfg(feature = "schema")]
    #[test]
    fn schema_excludes_set_header_if_absent() {
        let schema = schemars::schema_for!(RouteDslStep);
        let json = serde_json::to_string(&schema).unwrap();
        assert!(
            !json.contains("set_header_if_absent"),
            "JSON schema must NOT contain set_header_if_absent"
        );
    }

    #[cfg(feature = "schema")]
    #[test]
    fn schema_set_body_data_restricts_literal_branch() {
        let value = serde_json::to_value(schemars::schema_for!(RouteDslStep)).unwrap();
        let any_of = value
            .pointer("/$defs/SetBodyData/anyOf")
            .and_then(serde_json::Value::as_array)
            .expect("$defs/SetBodyData/anyOf must be an array");
        assert_eq!(
            any_of.len(),
            2,
            "SetBodyData must have exactly two branches"
        );
        assert_eq!(
            any_of[1]["type"],
            serde_json::json!(["string", "number", "boolean", "array", "null"]),
            "literal branch must be restricted to non-object JSON types"
        );
        assert!(
            any_of
                .iter()
                .all(|branch| branch != &serde_json::Value::Bool(true)),
            "SetBodyData must not contain a free-form `true` branch"
        );
    }

    #[cfg(feature = "schema")]
    #[test]
    fn schema_permission_value_source_oneof_exactly_one_of() {
        let value =
            serde_json::to_value(schemars::schema_for!(RouteDslPermissionValueSource)).unwrap();
        let branches = value
            .pointer("/oneOf")
            .and_then(serde_json::Value::as_array)
            .expect("/oneOf must be an array");
        assert_eq!(
            branches.len(),
            3,
            "permission value source must have exactly three branches"
        );
        let fields = ["literal", "header", "property"];
        for (i, field) in fields.iter().enumerate() {
            let branch = &branches[i];
            assert_eq!(
                branch["required"],
                serde_json::json!([*field]),
                "branch {i} must require exactly `{field}`"
            );
            for sibling in fields.iter().filter(|other| *other != field) {
                assert_eq!(
                    branch["properties"][*sibling]["type"],
                    serde_json::json!("null"),
                    "branch {i} sibling `{sibling}` must be null"
                );
            }
        }
    }

    #[test]
    fn resequence_stream_defaults_are_pinned() {
        let yaml = r#"
routes:
  - id: r
    from: timer:t
    steps:
      - resequence:
          stream:
            sequence: "header.seq"
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        let stream = match &parsed.routes[0].steps[0] {
            RouteDslStep::Resequence(step) => step.resequence.stream.as_ref().unwrap(),
            _ => panic!("expected resequence"),
        };
        assert_eq!(stream.capacity, 1000);
        assert_eq!(stream.gap_timeout, 5000);
    }

    #[test]
    fn parameters_scalar_rejected_by_yaml_frontend() {
        let yaml = r#"
routes:
  - id: r
    from: timer:t
    parameters: "x"
"#;
        let rejected = serde_yml::from_str::<RouteDslRoutes>(yaml).is_err();
        assert!(
            rejected,
            "scalar `parameters` must be rejected by the front-end"
        );
    }

    #[test]
    fn string_parameters_expecting_message_is_pinned() {
        // noyalib reports its own "type mismatch" text without consulting the
        // visitor's `expecting`, so surface the message by driving
        // `deserialize_string_parameters` with a string deserializer.
        let err = match deserialize_string_parameters(serde::de::value::StrDeserializer::<
            serde::de::value::Error,
        >::new("x"))
        {
            Ok(_) => panic!("expected parameters expecting error"),
            Err(err) => err.to_string(),
        };
        assert!(err.contains("a map of string parameter values"), "{err}");
    }

    #[test]
    fn non_string_parameter_value_names_key() {
        let yaml = r#"
routes:
  - id: r
    from: timer:t
    parameters:
      retries: 3
"#;
        let err = match serde_yml::from_str::<RouteDslRoutes>(yaml) {
            Ok(_) => panic!("expected key-naming error"),
            Err(err) => err.to_string(),
        };
        assert!(err.contains("`retries`"), "{err}");
        assert!(err.contains("must be a string"), "{err}");
    }

    #[test]
    fn parameter_value_expects_a_string() {
        // Isolated pin for ParameterValueVisitor::expecting: through the
        // front-ends the inner expecting text is swallowed by the outer
        // key-naming error, so drive the visitor directly with an integer.
        let err = match ParameterValue::deserialize(serde::de::value::U64Deserializer::<
            serde::de::value::Error,
        >::new(3))
        {
            Ok(_) => panic!("expected type error"),
            Err(err) => err.to_string(),
        };
        assert!(err.contains("a string"), "{err}");
    }

    #[test]
    fn null_parameters_route_through_null_visitor_arms() {
        // YAML `null` routes through noyalib's `deserialize_map`, which
        // calls `visit_map(EmptyMapAccess)` and deserializes to an empty
        // map (serde_json rejects null up front — see the
        // `deserialize_string_parameters` doc comment). The
        // direct-deserializer twins below pin `visit_unit`/`visit_none`
        // independent of front-end routing.
        let yaml = r#"
routes:
  - id: r
    from: timer:t
    parameters: ~
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        assert!(
            parsed.routes[0].parameters.is_empty(),
            "null parameters must deserialize to an empty map"
        );
    }

    #[test]
    fn unit_deserializer_yields_empty_parameters() {
        let params = deserialize_string_parameters(serde::de::value::UnitDeserializer::<
            serde::de::value::Error,
        >::new())
        .unwrap();
        assert!(params.is_empty());
    }

    #[test]
    fn none_deserializer_yields_empty_parameters() {
        struct NoneDeserializer;

        impl<'de> serde::Deserializer<'de> for NoneDeserializer {
            type Error = serde::de::value::Error;

            fn deserialize_any<V>(self, visitor: V) -> Result<V::Value, Self::Error>
            where
                V: serde::de::Visitor<'de>,
            {
                visitor.visit_none()
            }

            serde::forward_to_deserialize_any! {
                bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str
                string bytes byte_buf option unit unit_struct newtype_struct seq
                tuple tuple_struct map struct enum identifier ignored_any
            }
        }

        let params = deserialize_string_parameters(NoneDeserializer).unwrap();
        assert!(params.is_empty());
    }

    #[test]
    fn non_mapping_root_reports_expecting_message() {
        // noyalib reports its own "type mismatch" text for a seq root without
        // consulting the visitor's `expecting`, so surface the message by
        // deserializing through a seq value deserializer (serde's default
        // `visit_seq` fallback reports `invalid_type` with the expecting text).
        let de = serde::de::value::SeqDeserializer::new(std::iter::empty::<
            serde::de::value::UnitDeserializer<serde::de::value::Error>,
        >());
        let err = match RouteDslRoutes::deserialize(de) {
            Ok(_) => panic!("expected root-shape error"),
            Err(err) => err.to_string(),
        };
        assert!(err.contains("a route document mapping"), "{err}");
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct DynamicRouterStep {
    pub dynamic_router: DynamicRouterData,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct DynamicRouterData {
    #[serde(default)]
    pub simple: Option<String>,
    #[serde(default)]
    pub rhai: Option<String>,
    /// Inline JavaScript expression shorthand; lowers to language `js`.
    #[serde(default)]
    pub js: Option<String>,
    /// Inline MiniJinja template shorthand; lowers to language `minijinja`.
    #[serde(default)]
    pub minijinja: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// Path to a script file, resolved relative to the route file and read at
    /// load time; the extension picks the language unless `language` is set.
    #[serde(default)]
    pub source_file: Option<String>,
    #[serde(default = "default_uri_delimiter")]
    pub uri_delimiter: String,
    #[serde(default = "default_cache_size")]
    pub cache_size: i32,
    #[serde(default)]
    pub ignore_invalid_endpoints: bool,
    #[serde(default = "default_max_iterations")]
    pub max_iterations: usize,
}

fn default_uri_delimiter() -> String {
    ",".to_string()
}

fn default_cache_size() -> i32 {
    1000
}

fn default_max_iterations() -> usize {
    1000
}

fn default_max_hops() -> usize {
    DEFAULT_MAX_HOPS
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RoutingSlipStep {
    pub routing_slip: RoutingSlipData,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RoutingSlipData {
    #[serde(default)]
    pub simple: Option<String>,
    #[serde(default)]
    pub rhai: Option<String>,
    /// Inline JavaScript expression shorthand; lowers to language `js`.
    #[serde(default)]
    pub js: Option<String>,
    /// Inline MiniJinja template shorthand; lowers to language `minijinja`.
    #[serde(default)]
    pub minijinja: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// Path to a script file, resolved relative to the route file and read at
    /// load time; the extension picks the language unless `language` is set.
    #[serde(default)]
    pub source_file: Option<String>,
    #[serde(default = "default_uri_delimiter")]
    pub uri_delimiter: String,
    #[serde(default = "default_cache_size")]
    pub cache_size: i32,
    #[serde(default)]
    pub ignore_invalid_endpoints: bool,
    /// Maximum number of non-empty slip segments the routing slip may contain;
    /// defaults to `camel_api::routing_slip::DEFAULT_MAX_HOPS`.
    #[serde(default = "default_max_hops")]
    pub max_hops: usize,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RecipientListStep {
    pub recipient_list: RecipientListData,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct RecipientListData {
    #[serde(default)]
    pub simple: Option<String>,
    #[serde(default)]
    pub rhai: Option<String>,
    /// Inline JavaScript expression shorthand; lowers to language `js`.
    #[serde(default)]
    pub js: Option<String>,
    /// Inline MiniJinja template shorthand; lowers to language `minijinja`.
    #[serde(default)]
    pub minijinja: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// Path to a script file, resolved relative to the route file and read at
    /// load time; the extension picks the language unless `language` is set.
    #[serde(default)]
    pub source_file: Option<String>,
    #[serde(default = "default_uri_delimiter")]
    pub delimiter: String,
    #[serde(default)]
    pub parallel: bool,
    #[serde(default)]
    pub parallel_limit: Option<usize>,
    #[serde(default)]
    pub stop_on_exception: bool,
    #[serde(default)]
    pub strategy: Option<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct BeanStep {
    pub bean: BeanStepData,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct BeanStepData {
    pub name: String,
    pub method: String,
}

// ── Resequence step (Phase 3) ──

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ResequenceStep {
    pub resequence: ResequenceData,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ResequenceData {
    #[serde(default)]
    pub batch: Option<ResequenceBatchYaml>,
    #[serde(default)]
    pub stream: Option<ResequenceStreamYaml>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ResequenceBatchYaml {
    pub correlation: String,
    pub sort: String,
    pub completion: ResequenceCompletionYaml,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ResequenceCompletionYaml {
    #[serde(default)]
    pub size: Option<usize>,
    #[serde(default)]
    pub timeout: Option<u64>,
    #[serde(default)]
    pub size_or_timeout: Option<Vec<u64>>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ResequenceStreamYaml {
    pub sequence: String,
    #[serde(default = "default_stream_capacity")]
    pub capacity: usize,
    #[serde(default = "default_gap_timeout")]
    pub gap_timeout: u64,
    #[serde(default)]
    pub on_gap: StreamGapPolicyYaml,
    #[serde(default)]
    pub on_capacity_exceeded: StreamCapacityPolicyYaml,
    #[serde(default)]
    pub dedup: bool,
}

fn default_stream_capacity() -> usize {
    1000
}

fn default_gap_timeout() -> u64 {
    5000
}

/// Stream resequencer gap policy (YAML representation).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StreamGapPolicyYaml {
    #[default]
    EmitPartial,
    DropAndLog,
}

/// Stream resequencer capacity policy (YAML representation).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]
#[derive(Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StreamCapacityPolicyYaml {
    #[default]
    LogAndDrop,
    DropOldest,
}

// ---------------------------------------------------------------------------
// Post-rejection step diagnostics (crate-private)
//
// The `#[serde(untagged)]` derives above remain the sole acceptance
// authority. These helpers only render a fixed-form, value-free cause for
// an already-failed typed replay; see
// `openspec/changes/dsl-step-inner-diagnostics/design.md`.
// ---------------------------------------------------------------------------
pub(crate) mod diagnostics {
    use super::*;
    use crate::input_format::InputFormat;
    use std::collections::HashSet;

    use camel_api::CamelError;

    /// Rendering policy for the diagnostic suffix. Unrelated to the
    /// scalar-path `ProvenancePath` used by env interpolation repair: this
    /// only decides whether field names may be rendered in the cause.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum KeyProvenance {
        /// Direct author string parser: field names may render (bounded,
        /// identifier-like).
        SourceAuthored,
        /// Interpolated / machine-assembled input: cause renders the shape
        /// category only, name-free and pathless.
        Substituted,
    }

    /// One tag per `RouteDslStep` variant (49 = 46 authorable + 3 inert
    /// `skip_deserializing` arms).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum StepTag {
        To,
        SetHeader,
        Throw,
        #[cfg_attr(not(test), allow(dead_code))]
        SetHeaderIfAbsent,
        #[cfg_attr(not(test), allow(dead_code))]
        ContentNegotiation,
        #[cfg_attr(not(test), allow(dead_code))]
        ResponseMarshal,
        RemoveHeader,
        SetProperty,
        SetBody,
        Bean,
        Choice,
        DynamicRouter,
        Filter,
        Function,
        LoadBalance,
        Log,
        Split,
        Aggregate,
        WireTap,
        Multicast,
        Transacted,
        RoutingSlip,
        RecipientList,
        ScatterGather,
        Stop,
        StreamCache,
        Throttle,
        Transform,
        Script,
        ConvertBodyTo,
        Marshal,
        Unmarshal,
        Delay,
        DoTry,
        Loop,
        Validate,
        Enrich,
        PollEnrich,
        IdempotentConsumer,
        Cache,
        CacheInvalidate,
        CachePeekStale,
        CacheClear,
        CacheStats,
        ClaimCheck,
        Sampling,
        Sort,
        Resequence,
        Metric,
    }

    impl StepTag {
        /// Wire key of the tag (the `Loop` variant's renamed `loop` key).
        /// Inert skip arms report the key of their wrapper struct; they never
        /// enter `STEP_TAG_TABLE`.
        pub(crate) fn wire_key(self) -> &'static str {
            match self {
                StepTag::To => "to",
                StepTag::SetHeader => "set_header",
                StepTag::Throw => "throw",
                StepTag::SetHeaderIfAbsent => "set_header",
                StepTag::ContentNegotiation => "consumes",
                StepTag::ResponseMarshal => "marshal",
                StepTag::RemoveHeader => "remove_header",
                StepTag::SetProperty => "set_property",
                StepTag::SetBody => "set_body",
                StepTag::Bean => "bean",
                StepTag::Choice => "choice",
                StepTag::DynamicRouter => "dynamic_router",
                StepTag::Filter => "filter",
                StepTag::Function => "function",
                StepTag::LoadBalance => "load_balance",
                StepTag::Log => "log",
                StepTag::Split => "split",
                StepTag::Aggregate => "aggregate",
                StepTag::WireTap => "wire_tap",
                StepTag::Multicast => "multicast",
                StepTag::Transacted => "transacted",
                StepTag::RoutingSlip => "routing_slip",
                StepTag::RecipientList => "recipient_list",
                StepTag::ScatterGather => "scatter_gather",
                StepTag::Stop => "stop",
                StepTag::StreamCache => "stream_cache",
                StepTag::Throttle => "throttle",
                StepTag::Transform => "transform",
                StepTag::Script => "script",
                StepTag::ConvertBodyTo => "convert_body_to",
                StepTag::Marshal => "marshal",
                StepTag::Unmarshal => "unmarshal",
                StepTag::Delay => "delay",
                StepTag::DoTry => "do_try",
                StepTag::Loop => "loop",
                StepTag::Validate => "validate",
                StepTag::Enrich => "enrich",
                StepTag::PollEnrich => "poll_enrich",
                StepTag::IdempotentConsumer => "idempotent_consumer",
                StepTag::Cache => "cache",
                StepTag::CacheInvalidate => "cache_invalidate",
                StepTag::CachePeekStale => "cache_peek_stale",
                StepTag::CacheClear => "cache_clear",
                StepTag::CacheStats => "cache_stats",
                StepTag::ClaimCheck => "claim_check",
                StepTag::Sampling => "sampling",
                StepTag::Sort => "sort",
                StepTag::Resequence => "resequence",
                StepTag::Metric => "metric",
            }
        }

        #[cfg_attr(not(test), allow(dead_code))]
        pub(crate) fn is_skip_arm(self) -> bool {
            matches!(
                self,
                StepTag::SetHeaderIfAbsent | StepTag::ContentNegotiation | StepTag::ResponseMarshal
            )
        }
    }

    /// Diagnostic-only mapping of the 46 authorable wire keys to tags.
    pub(crate) const STEP_TAG_TABLE: &[(&str, StepTag)] = &[
        ("to", StepTag::To),
        ("set_header", StepTag::SetHeader),
        ("throw", StepTag::Throw),
        ("remove_header", StepTag::RemoveHeader),
        ("set_property", StepTag::SetProperty),
        ("set_body", StepTag::SetBody),
        ("bean", StepTag::Bean),
        ("choice", StepTag::Choice),
        ("dynamic_router", StepTag::DynamicRouter),
        ("filter", StepTag::Filter),
        ("function", StepTag::Function),
        ("load_balance", StepTag::LoadBalance),
        ("log", StepTag::Log),
        ("split", StepTag::Split),
        ("aggregate", StepTag::Aggregate),
        ("wire_tap", StepTag::WireTap),
        ("multicast", StepTag::Multicast),
        ("transacted", StepTag::Transacted),
        ("routing_slip", StepTag::RoutingSlip),
        ("recipient_list", StepTag::RecipientList),
        ("scatter_gather", StepTag::ScatterGather),
        ("stop", StepTag::Stop),
        ("stream_cache", StepTag::StreamCache),
        ("throttle", StepTag::Throttle),
        ("transform", StepTag::Transform),
        ("script", StepTag::Script),
        ("convert_body_to", StepTag::ConvertBodyTo),
        ("marshal", StepTag::Marshal),
        ("unmarshal", StepTag::Unmarshal),
        ("delay", StepTag::Delay),
        ("do_try", StepTag::DoTry),
        ("loop", StepTag::Loop),
        ("validate", StepTag::Validate),
        ("enrich", StepTag::Enrich),
        ("poll_enrich", StepTag::PollEnrich),
        ("idempotent_consumer", StepTag::IdempotentConsumer),
        ("cache", StepTag::Cache),
        ("cache_invalidate", StepTag::CacheInvalidate),
        ("cache_peek_stale", StepTag::CachePeekStale),
        ("cache_clear", StepTag::CacheClear),
        ("cache_stats", StepTag::CacheStats),
        ("claim_check", StepTag::ClaimCheck),
        ("sampling", StepTag::Sampling),
        ("sort", StepTag::Sort),
        ("resequence", StepTag::Resequence),
        ("metric", StepTag::Metric),
    ];

    /// Typed wrapper dispatch for the YAML compat value (owned, matching the
    /// `serde_yml::from_value` compat signature). Never string-keyed.
    pub(crate) fn replay_step_tag(
        tag: StepTag,
        v: serde_yml::Value,
    ) -> Result<(), serde_yml::Error> {
        match tag {
            StepTag::To => serde_yml::from_value::<ToStep>(v).map(drop),
            StepTag::SetHeader => serde_yml::from_value::<SetHeaderStep>(v).map(drop),
            StepTag::Throw => serde_yml::from_value::<ThrowStep>(v).map(drop),
            StepTag::SetHeaderIfAbsent => serde_yml::from_value::<SetHeaderStep>(v).map(drop),
            StepTag::ContentNegotiation => {
                serde_yml::from_value::<ContentNegotiationStep>(v).map(drop)
            }
            StepTag::ResponseMarshal => serde_yml::from_value::<MarshalStep>(v).map(drop),
            StepTag::RemoveHeader => serde_yml::from_value::<RemoveHeaderStep>(v).map(drop),
            StepTag::SetProperty => serde_yml::from_value::<SetPropertyStep>(v).map(drop),
            StepTag::SetBody => serde_yml::from_value::<SetBodyStep>(v).map(drop),
            StepTag::Bean => serde_yml::from_value::<BeanStep>(v).map(drop),
            StepTag::Choice => serde_yml::from_value::<ChoiceStep>(v).map(drop),
            StepTag::DynamicRouter => serde_yml::from_value::<DynamicRouterStep>(v).map(drop),
            StepTag::Filter => serde_yml::from_value::<FilterStep>(v).map(drop),
            StepTag::Function => serde_yml::from_value::<FunctionStep>(v).map(drop),
            StepTag::LoadBalance => serde_yml::from_value::<LoadBalanceStep>(v).map(drop),
            StepTag::Log => serde_yml::from_value::<LogStep>(v).map(drop),
            StepTag::Split => serde_yml::from_value::<SplitStep>(v).map(drop),
            StepTag::Aggregate => serde_yml::from_value::<AggregateStep>(v).map(drop),
            StepTag::WireTap => serde_yml::from_value::<WireTapStep>(v).map(drop),
            StepTag::Multicast => serde_yml::from_value::<MulticastStep>(v).map(drop),
            StepTag::Transacted => serde_yml::from_value::<TransactedStep>(v).map(drop),
            StepTag::RoutingSlip => serde_yml::from_value::<RoutingSlipStep>(v).map(drop),
            StepTag::RecipientList => serde_yml::from_value::<RecipientListStep>(v).map(drop),
            StepTag::ScatterGather => serde_yml::from_value::<ScatterGatherStep>(v).map(drop),
            StepTag::Stop => serde_yml::from_value::<StopStep>(v).map(drop),
            StepTag::StreamCache => serde_yml::from_value::<StreamCacheStep>(v).map(drop),
            StepTag::Throttle => serde_yml::from_value::<ThrottleStep>(v).map(drop),
            StepTag::Transform => serde_yml::from_value::<TransformStep>(v).map(drop),
            StepTag::Script => serde_yml::from_value::<ScriptStep>(v).map(drop),
            StepTag::ConvertBodyTo => serde_yml::from_value::<ConvertBodyToStep>(v).map(drop),
            StepTag::Marshal => serde_yml::from_value::<MarshalStep>(v).map(drop),
            StepTag::Unmarshal => serde_yml::from_value::<UnmarshalStep>(v).map(drop),
            StepTag::Delay => serde_yml::from_value::<DelayStep>(v).map(drop),
            StepTag::DoTry => serde_yml::from_value::<DoTryStep>(v).map(drop),
            StepTag::Loop => serde_yml::from_value::<LoopStep>(v).map(drop),
            StepTag::Validate => serde_yml::from_value::<ValidateStep>(v).map(drop),
            StepTag::Enrich => serde_yml::from_value::<EnrichStep>(v).map(drop),
            StepTag::PollEnrich => serde_yml::from_value::<PollEnrichStep>(v).map(drop),
            StepTag::IdempotentConsumer => {
                serde_yml::from_value::<IdempotentConsumerStep>(v).map(drop)
            }
            StepTag::Cache => serde_yml::from_value::<CacheStep>(v).map(drop),
            StepTag::CacheInvalidate => serde_yml::from_value::<CacheInvalidateStep>(v).map(drop),
            StepTag::CachePeekStale => serde_yml::from_value::<CachePeekStaleStep>(v).map(drop),
            StepTag::CacheClear => serde_yml::from_value::<CacheClearStep>(v).map(drop),
            StepTag::CacheStats => serde_yml::from_value::<CacheStatsStep>(v).map(drop),
            StepTag::ClaimCheck => serde_yml::from_value::<ClaimCheckStep>(v).map(drop),
            StepTag::Sampling => serde_yml::from_value::<SamplingStep>(v).map(drop),
            StepTag::Sort => serde_yml::from_value::<SortStep>(v).map(drop),
            StepTag::Resequence => serde_yml::from_value::<ResequenceStep>(v).map(drop),
            StepTag::Metric => serde_yml::from_value::<MetricStep>(v).map(drop),
        }
    }

    /// Typed wrapper dispatch for the JSON value (owned) — explicit twin of
    /// [`replay_step_tag`], never a shared generic.
    pub(crate) fn replay_step_tag_json(
        tag: StepTag,
        v: serde_json::Value,
    ) -> Result<(), serde_json::Error> {
        match tag {
            StepTag::To => serde_json::from_value::<ToStep>(v).map(drop),
            StepTag::SetHeader => serde_json::from_value::<SetHeaderStep>(v).map(drop),
            StepTag::Throw => serde_json::from_value::<ThrowStep>(v).map(drop),
            StepTag::SetHeaderIfAbsent => serde_json::from_value::<SetHeaderStep>(v).map(drop),
            StepTag::ContentNegotiation => {
                serde_json::from_value::<ContentNegotiationStep>(v).map(drop)
            }
            StepTag::ResponseMarshal => serde_json::from_value::<MarshalStep>(v).map(drop),
            StepTag::RemoveHeader => serde_json::from_value::<RemoveHeaderStep>(v).map(drop),
            StepTag::SetProperty => serde_json::from_value::<SetPropertyStep>(v).map(drop),
            StepTag::SetBody => serde_json::from_value::<SetBodyStep>(v).map(drop),
            StepTag::Bean => serde_json::from_value::<BeanStep>(v).map(drop),
            StepTag::Choice => serde_json::from_value::<ChoiceStep>(v).map(drop),
            StepTag::DynamicRouter => serde_json::from_value::<DynamicRouterStep>(v).map(drop),
            StepTag::Filter => serde_json::from_value::<FilterStep>(v).map(drop),
            StepTag::Function => serde_json::from_value::<FunctionStep>(v).map(drop),
            StepTag::LoadBalance => serde_json::from_value::<LoadBalanceStep>(v).map(drop),
            StepTag::Log => serde_json::from_value::<LogStep>(v).map(drop),
            StepTag::Split => serde_json::from_value::<SplitStep>(v).map(drop),
            StepTag::Aggregate => serde_json::from_value::<AggregateStep>(v).map(drop),
            StepTag::WireTap => serde_json::from_value::<WireTapStep>(v).map(drop),
            StepTag::Multicast => serde_json::from_value::<MulticastStep>(v).map(drop),
            StepTag::Transacted => serde_json::from_value::<TransactedStep>(v).map(drop),
            StepTag::RoutingSlip => serde_json::from_value::<RoutingSlipStep>(v).map(drop),
            StepTag::RecipientList => serde_json::from_value::<RecipientListStep>(v).map(drop),
            StepTag::ScatterGather => serde_json::from_value::<ScatterGatherStep>(v).map(drop),
            StepTag::Stop => serde_json::from_value::<StopStep>(v).map(drop),
            StepTag::StreamCache => serde_json::from_value::<StreamCacheStep>(v).map(drop),
            StepTag::Throttle => serde_json::from_value::<ThrottleStep>(v).map(drop),
            StepTag::Transform => serde_json::from_value::<TransformStep>(v).map(drop),
            StepTag::Script => serde_json::from_value::<ScriptStep>(v).map(drop),
            StepTag::ConvertBodyTo => serde_json::from_value::<ConvertBodyToStep>(v).map(drop),
            StepTag::Marshal => serde_json::from_value::<MarshalStep>(v).map(drop),
            StepTag::Unmarshal => serde_json::from_value::<UnmarshalStep>(v).map(drop),
            StepTag::Delay => serde_json::from_value::<DelayStep>(v).map(drop),
            StepTag::DoTry => serde_json::from_value::<DoTryStep>(v).map(drop),
            StepTag::Loop => serde_json::from_value::<LoopStep>(v).map(drop),
            StepTag::Validate => serde_json::from_value::<ValidateStep>(v).map(drop),
            StepTag::Enrich => serde_json::from_value::<EnrichStep>(v).map(drop),
            StepTag::PollEnrich => serde_json::from_value::<PollEnrichStep>(v).map(drop),
            StepTag::IdempotentConsumer => {
                serde_json::from_value::<IdempotentConsumerStep>(v).map(drop)
            }
            StepTag::Cache => serde_json::from_value::<CacheStep>(v).map(drop),
            StepTag::CacheInvalidate => serde_json::from_value::<CacheInvalidateStep>(v).map(drop),
            StepTag::CachePeekStale => serde_json::from_value::<CachePeekStaleStep>(v).map(drop),
            StepTag::CacheClear => serde_json::from_value::<CacheClearStep>(v).map(drop),
            StepTag::CacheStats => serde_json::from_value::<CacheStatsStep>(v).map(drop),
            StepTag::ClaimCheck => serde_json::from_value::<ClaimCheckStep>(v).map(drop),
            StepTag::Sampling => serde_json::from_value::<SamplingStep>(v).map(drop),
            StepTag::Sort => serde_json::from_value::<SortStep>(v).map(drop),
            StepTag::Resequence => serde_json::from_value::<ResequenceStep>(v).map(drop),
            StepTag::Metric => serde_json::from_value::<MetricStep>(v).map(drop),
        }
    }

    /// Position classification verdict; `String` in `RenderableFail` carries
    /// the raw replay error.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum PositionVerdict {
        RenderableFail(StepTag, String),
        RenderablePass,
        Unverifiable,
    }

    fn is_identifier_like(name: &str) -> bool {
        let mut chars = name.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if name.len() > 64 {
            return false;
        }
        (first.is_ascii_alphabetic() || first == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    }

    /// Fixed-label type vocabulary: raw label → canonical fixed label.
    /// Covers both serde's `Unexpected` display labels and noyalib 0.0.54's
    /// real deserializer labels.
    const TYPE_LABELS: &[(&str, &str)] = &[
        ("string", "string"),
        ("integer", "integer"),
        ("unsigned integer", "integer"),
        ("signed integer (i64)", "integer"),
        ("signed integer", "integer"),
        ("int", "integer"),
        ("float", "floating point number"),
        ("floating point number", "floating point number"),
        ("floating point", "floating point number"),
        ("boolean", "boolean"),
        ("bool", "boolean"),
        ("null", "null"),
        ("unit value", "null"),
        ("unit", "null"),
        ("map", "map"),
        ("mapping", "map"),
        ("sequence", "sequence"),
        ("char", "char"),
        ("character", "char"),
        ("byte array", "bytes"),
        ("bytes", "bytes"),
        ("enum", "enum"),
        ("identifier", "identifier"),
        ("variant name", "variant name"),
        ("unit variant", "unit variant"),
        ("newtype struct", "newtype struct"),
        ("newtype variant", "newtype variant"),
        ("tuple variant", "tuple variant"),
        ("struct variant", "struct variant"),
        ("other", "other"),
    ];

    /// Match the longest known label at the start of `rest`; the character
    /// after it must be a boundary (end, comma, or whitespace). Returns the
    /// fixed label and the remainder.
    fn match_type_label(rest: &str) -> Option<(&'static str, &str)> {
        let mut best: Option<(&str, &'static str, &str)> = None;
        for &(raw, fixed) in TYPE_LABELS {
            let Some(tail) = rest.strip_prefix(raw) else {
                continue;
            };
            let boundary =
                tail.is_empty() || tail.starts_with(',') || tail.starts_with(char::is_whitespace);
            if !boundary {
                continue;
            }
            if best.is_none_or(|(best_raw, _, _)| raw.len() > best_raw.len()) {
                best = Some((raw, fixed, tail));
            }
        }
        best.map(|(_, fixed, tail)| (fixed, tail))
    }

    fn render_field(category: &str, name: &str, provenance: KeyProvenance) -> Option<String> {
        match provenance {
            KeyProvenance::SourceAuthored => {
                if is_identifier_like(name) {
                    Some(format!("{category} `{name}`"))
                } else {
                    None
                }
            }
            KeyProvenance::Substituted => Some(category.to_string()),
        }
    }

    fn split_backtick_name(rest: &str) -> Option<(&str, &str)> {
        let end = rest.find('`')?;
        Some((&rest[..end], &rest[end + 1..]))
    }

    fn render_type_mismatch(rest: &str) -> Option<String> {
        let (expected_fixed, tail) = match_type_label(rest)?;
        let found_rest = tail.strip_prefix(", found ")?;
        let (found_fixed, _tail) = match_type_label(found_rest)?;
        Some(format!(
            "invalid type: {found_fixed}, expected {expected_fixed}"
        ))
    }

    /// Fixed-form, value-free cause renderer. Returns `None` for any input
    /// that does not match an allowlisted grammar (never copies a substring
    /// from the input error).
    pub(crate) fn render_cause(raw_inner: &str, provenance: KeyProvenance) -> Option<String> {
        let trimmed = raw_inner.trim();

        if let Some(rest) = trimmed.strip_prefix("unknown field: ") {
            return render_field("unknown field", rest.trim_end(), provenance);
        }
        if let Some(rest) = trimmed.strip_prefix("unknown field `") {
            let (name, tail) = split_backtick_name(rest)?;
            if !tail.is_empty() && !tail.starts_with(", expected") {
                return None;
            }
            return render_field("unknown field", name, provenance);
        }
        if let Some(rest) = trimmed.strip_prefix("missing field: ") {
            return render_field("missing field", rest.trim_end(), provenance);
        }
        if let Some(rest) = trimmed.strip_prefix("missing field `") {
            let (name, tail) = split_backtick_name(rest)?;
            if !tail.is_empty() {
                return None;
            }
            return render_field("missing field", name, provenance);
        }
        if let Some(rest) = trimmed.strip_prefix("duplicate field `") {
            let (name, tail) = split_backtick_name(rest)?;
            if !tail.is_empty() {
                return None;
            }
            return render_field("duplicate field", name, provenance);
        }
        if let Some(rest) = trimmed.strip_prefix("invalid type: ") {
            let (fixed, _tail) = match_type_label(rest)?;
            return Some(format!("invalid type: {fixed}"));
        }
        if let Some(rest) = trimmed.strip_prefix("type mismatch: expected ") {
            return render_type_mismatch(rest);
        }
        None
    }

    /// Position inventory of every typed step-array path in the route AST
    /// (19 anchored paths over 17 distinct fields).
    #[cfg_attr(not(test), allow(dead_code))]
    const POSITION_INVENTORY: &[&str] = &[
        "routes[].steps",
        "routes[].error_handler.on_exceptions[].steps",
        "routes[].circuit_breaker.fallback",
        "rest[].operations[].steps",
        "routes[].steps[].loop.steps",
        "routes[].steps[].filter.steps",
        "routes[].steps[].choice.when[].steps",
        "routes[].steps[].aggregate.completion_predicate.steps",
        "routes[].steps[].choice.otherwise[]",
        "routes[].steps[].do_try.steps",
        "routes[].steps[].do_try.catch[].steps",
        "routes[].steps[].do_try.finally.steps",
        "routes[].steps[].split.steps",
        "routes[].steps[].multicast.steps",
        "routes[].steps[].transacted.steps",
        "routes[].steps[].idempotent_consumer.steps",
        "routes[].steps[].cache.on_miss",
        "routes[].steps[].throttle.steps",
        "routes[].steps[].load_balance.steps",
    ];

    /// Bounded raw-scan budgets. Exhausting any budget marks the scan lossy
    /// (fail-closed: the suffix is blocked).
    const SCAN_MAX_BYTES: usize = 256 * 1024;
    const SCAN_MAX_DEPTH: usize = 64;
    const SCAN_MAX_SPANS: usize = 4096;
    const WALK_MAX_DEPTH: usize = 64;

    /// Result of the bounded raw scan run before any Value materialization.
    /// `spans` carries `(route_idx, step_idx, byte range)` for every
    /// block-style top-level `routes[i].steps[j]` element in document order.
    #[derive(Debug, Clone)]
    pub(crate) struct RawScan {
        pub(crate) lossy: bool,
        pub(crate) spans: Vec<(usize, usize, std::ops::Range<usize>)>,
    }

    pub(crate) fn scan_raw_document(raw: &str, format: InputFormat) -> RawScan {
        match format {
            InputFormat::Yaml => scan_yaml_raw(raw),
            InputFormat::Json => scan_json_raw(raw),
        }
    }

    // ------------------------------------------------------------------
    // Typed position walker + classifier
    // ------------------------------------------------------------------

    trait DocValue: Clone {
        fn map_entries(&self) -> Option<Vec<(&str, &Self)>>;
        fn seq_items(&self) -> Option<Vec<&Self>>;
        fn replay_tag(&self, tag: StepTag) -> Result<(), String>;
    }

    impl DocValue for serde_json::Value {
        fn map_entries(&self) -> Option<Vec<(&str, &Self)>> {
            self.as_object()
                .map(|map| map.iter().map(|(k, v)| (k.as_str(), v)).collect())
        }

        fn seq_items(&self) -> Option<Vec<&Self>> {
            self.as_array().map(|items| items.iter().collect())
        }

        fn replay_tag(&self, tag: StepTag) -> Result<(), String> {
            replay_step_tag_json(tag, self.clone()).map_err(|e| e.to_string())
        }
    }

    impl DocValue for serde_yml::Value {
        fn map_entries(&self) -> Option<Vec<(&str, &Self)>> {
            self.as_mapping()
                .map(|map| map.iter().map(|(k, v)| (k.as_str(), v)).collect())
        }

        fn seq_items(&self) -> Option<Vec<&Self>> {
            self.as_sequence().map(|items| items.iter().collect())
        }

        fn replay_tag(&self, tag: StepTag) -> Result<(), String> {
            replay_step_tag(tag, self.clone()).map_err(|e| e.to_string())
        }
    }

    #[derive(Debug, Clone)]
    struct WalkEntry {
        #[cfg_attr(not(test), allow(dead_code))]
        path: String,
        verdict: PositionVerdict,
        /// Present only for top-level `routes[i].steps[j]` positions.
        top_level: Option<(usize, usize)>,
    }

    #[derive(Debug, Default)]
    struct WalkReport {
        entries: Vec<WalkEntry>,
        /// Top-level `(route_idx, step_idx)` steps that own at least one
        /// nested step position (non-empty nested step container).
        nested_nonempty: Vec<(usize, usize)>,
    }

    impl WalkReport {
        fn push_container_pass(&mut self, path: String) {
            self.entries.push(WalkEntry {
                path,
                verdict: PositionVerdict::RenderablePass,
                top_level: None,
            });
        }

        fn push_unverifiable(&mut self, path: String) {
            self.entries.push(WalkEntry {
                path,
                verdict: PositionVerdict::Unverifiable,
                top_level: None,
            });
        }

        fn mark_nested(&mut self, ancestor: (usize, usize)) {
            if !self.nested_nonempty.contains(&ancestor) {
                self.nested_nonempty.push(ancestor);
            }
        }
    }

    fn map_get<'a, V>(entries: &[(&str, &'a V)], key: &str) -> Option<&'a V> {
        entries
            .iter()
            .find(|(candidate, _)| *candidate == key)
            .map(|(_, value)| *value)
    }

    fn classify_step_value<V: DocValue>(value: &V) -> PositionVerdict {
        let Some(entries) = value.map_entries() else {
            return PositionVerdict::Unverifiable;
        };
        let mut found: Option<StepTag> = None;
        for (key, _) in &entries {
            let Some((_, tag)) = STEP_TAG_TABLE.iter().find(|(wire, _)| wire == key) else {
                continue;
            };
            if found.is_some() {
                return PositionVerdict::Unverifiable;
            }
            found = Some(*tag);
        }
        let Some(tag) = found else {
            return PositionVerdict::Unverifiable;
        };
        match value.replay_tag(tag) {
            Ok(()) => PositionVerdict::RenderablePass,
            Err(raw) => PositionVerdict::RenderableFail(tag, raw),
        }
    }

    fn walk_step_array<V: DocValue>(
        value: &V,
        path: &str,
        top_route_idx: Option<usize>,
        ancestor_top: Option<(usize, usize)>,
        depth: usize,
        report: &mut WalkReport,
    ) {
        if depth > WALK_MAX_DEPTH {
            report.push_unverifiable(path.to_string());
            return;
        }
        let Some(items) = value.seq_items() else {
            report.push_unverifiable(path.to_string());
            return;
        };
        report.push_container_pass(path.to_string());
        for (idx, item) in items.into_iter().enumerate() {
            let step_path = format!("{path}[{idx}]");
            let top_level = top_route_idx.map(|ri| (ri, idx));
            if top_level.is_none()
                && let Some(ancestor) = ancestor_top
            {
                report.mark_nested(ancestor);
            }
            let verdict = classify_step_value(item);
            report.entries.push(WalkEntry {
                path: step_path.clone(),
                verdict,
                top_level,
            });
            let child_ancestor = top_level.or(ancestor_top);
            walk_step_children(item, &step_path, child_ancestor, depth + 1, report);
        }
    }

    fn walk_predicate_container<V: DocValue>(
        value: &V,
        path: &str,
        ancestor_top: Option<(usize, usize)>,
        depth: usize,
        report: &mut WalkReport,
    ) {
        let Some(entries) = value.map_entries() else {
            report.push_unverifiable(path.to_string());
            return;
        };
        report.push_container_pass(path.to_string());
        if let Some(steps) = map_get(&entries, "steps") {
            walk_step_array(
                steps,
                &format!("{path}.steps"),
                None,
                ancestor_top,
                depth + 1,
                report,
            );
        }
    }

    fn walk_loop_children<V: DocValue>(
        value: &V,
        path: &str,
        ancestor_top: Option<(usize, usize)>,
        depth: usize,
        report: &mut WalkReport,
    ) {
        if let Some(entries) = value.map_entries() {
            report.push_container_pass(path.to_string());
            if let Some(steps) = map_get(&entries, "steps") {
                walk_step_array(
                    steps,
                    &format!("{path}.steps"),
                    None,
                    ancestor_top,
                    depth + 1,
                    report,
                );
            }
        } else if value.seq_items().is_some() {
            // LoopData accepts a scalar count or a mapping; a sequence matches
            // neither typed shape.
            report.push_unverifiable(path.to_string());
        }
    }

    fn walk_cache_children<V: DocValue>(
        value: &V,
        path: &str,
        ancestor_top: Option<(usize, usize)>,
        depth: usize,
        report: &mut WalkReport,
    ) {
        if let Some(entries) = value.map_entries() {
            report.push_container_pass(path.to_string());
            if let Some(on_miss) = map_get(&entries, "on_miss") {
                walk_step_array(
                    on_miss,
                    &format!("{path}.on_miss"),
                    None,
                    ancestor_top,
                    depth + 1,
                    report,
                );
            }
        } else if value.seq_items().is_some() {
            // CacheBody accepts a shorthand string or a mapping; a sequence
            // matches neither typed shape.
            report.push_unverifiable(path.to_string());
        }
    }

    fn walk_choice_children<V: DocValue>(
        value: &V,
        path: &str,
        ancestor_top: Option<(usize, usize)>,
        depth: usize,
        report: &mut WalkReport,
    ) {
        let Some(entries) = value.map_entries() else {
            report.push_unverifiable(path.to_string());
            return;
        };
        report.push_container_pass(path.to_string());
        if let Some(when_value) = map_get(&entries, "when") {
            let when_path = format!("{path}.when");
            match when_value.seq_items() {
                Some(when_items) => {
                    report.push_container_pass(when_path.clone());
                    for (k, when_item) in when_items.into_iter().enumerate() {
                        let item_path = format!("{when_path}[{k}]");
                        if let Some(when_entries) = when_item.map_entries() {
                            report.push_container_pass(item_path.clone());
                            if let Some(steps) = map_get(&when_entries, "steps") {
                                walk_step_array(
                                    steps,
                                    &format!("{item_path}.steps"),
                                    None,
                                    ancestor_top,
                                    depth + 1,
                                    report,
                                );
                            }
                        } else {
                            report.push_unverifiable(item_path);
                        }
                    }
                }
                None => report.push_unverifiable(when_path),
            }
        }
        if let Some(otherwise) = map_get(&entries, "otherwise") {
            walk_step_array(
                otherwise,
                &format!("{path}.otherwise"),
                None,
                ancestor_top,
                depth + 1,
                report,
            );
        }
    }

    fn walk_composite_children<V: DocValue>(
        value: &V,
        path: &str,
        ancestor_top: Option<(usize, usize)>,
        depth: usize,
        report: &mut WalkReport,
    ) {
        let Some(entries) = value.map_entries() else {
            report.push_unverifiable(path.to_string());
            return;
        };
        report.push_container_pass(path.to_string());
        if let Some(steps) = map_get(&entries, "steps") {
            walk_step_array(
                steps,
                &format!("{path}.steps"),
                None,
                ancestor_top,
                depth + 1,
                report,
            );
        }
    }

    fn walk_aggregate_children<V: DocValue>(
        value: &V,
        path: &str,
        ancestor_top: Option<(usize, usize)>,
        depth: usize,
        report: &mut WalkReport,
    ) {
        let Some(entries) = value.map_entries() else {
            report.push_unverifiable(path.to_string());
            return;
        };
        report.push_container_pass(path.to_string());
        if let Some(predicate) = map_get(&entries, "completion_predicate") {
            walk_predicate_container(
                predicate,
                &format!("{path}.completion_predicate"),
                ancestor_top,
                depth + 1,
                report,
            );
        }
    }

    fn walk_do_try_children<V: DocValue>(
        value: &V,
        path: &str,
        ancestor_top: Option<(usize, usize)>,
        depth: usize,
        report: &mut WalkReport,
    ) {
        let Some(entries) = value.map_entries() else {
            report.push_unverifiable(path.to_string());
            return;
        };
        report.push_container_pass(path.to_string());
        if let Some(steps) = map_get(&entries, "steps") {
            walk_step_array(
                steps,
                &format!("{path}.steps"),
                None,
                ancestor_top,
                depth + 1,
                report,
            );
        }
        if let Some(catch_value) = map_get(&entries, "catch") {
            let catch_path = format!("{path}.catch");
            match catch_value.seq_items() {
                Some(catch_items) => {
                    report.push_container_pass(catch_path.clone());
                    for (k, catch_item) in catch_items.into_iter().enumerate() {
                        let item_path = format!("{catch_path}[{k}]");
                        if let Some(catch_entries) = catch_item.map_entries() {
                            report.push_container_pass(item_path.clone());
                            if let Some(steps) = map_get(&catch_entries, "steps") {
                                walk_step_array(
                                    steps,
                                    &format!("{item_path}.steps"),
                                    None,
                                    ancestor_top,
                                    depth + 1,
                                    report,
                                );
                            }
                        } else {
                            report.push_unverifiable(item_path);
                        }
                    }
                }
                None => report.push_unverifiable(catch_path),
            }
        }
        if let Some(finally_value) = map_get(&entries, "finally") {
            let finally_path = format!("{path}.finally");
            if let Some(finally_entries) = finally_value.map_entries() {
                report.push_container_pass(finally_path.clone());
                if let Some(steps) = map_get(&finally_entries, "steps") {
                    walk_step_array(
                        steps,
                        &format!("{finally_path}.steps"),
                        None,
                        ancestor_top,
                        depth + 1,
                        report,
                    );
                }
            } else {
                report.push_unverifiable(finally_path);
            }
        }
    }

    fn walk_step_children<V: DocValue>(
        step: &V,
        step_path: &str,
        ancestor_top: Option<(usize, usize)>,
        depth: usize,
        report: &mut WalkReport,
    ) {
        if depth > WALK_MAX_DEPTH {
            report.push_unverifiable(step_path.to_string());
            return;
        }
        let Some(entries) = step.map_entries() else {
            return;
        };
        if let Some(value) = map_get(&entries, "loop") {
            walk_loop_children(
                value,
                &format!("{step_path}.loop"),
                ancestor_top,
                depth + 1,
                report,
            );
        }
        if let Some(value) = map_get(&entries, "filter") {
            walk_predicate_container(
                value,
                &format!("{step_path}.filter"),
                ancestor_top,
                depth + 1,
                report,
            );
        }
        if let Some(value) = map_get(&entries, "choice") {
            walk_choice_children(
                value,
                &format!("{step_path}.choice"),
                ancestor_top,
                depth + 1,
                report,
            );
        }
        if let Some(value) = map_get(&entries, "aggregate") {
            walk_aggregate_children(
                value,
                &format!("{step_path}.aggregate"),
                ancestor_top,
                depth + 1,
                report,
            );
        }
        if let Some(value) = map_get(&entries, "do_try") {
            walk_do_try_children(
                value,
                &format!("{step_path}.do_try"),
                ancestor_top,
                depth + 1,
                report,
            );
        }
        for key in [
            "split",
            "multicast",
            "transacted",
            "idempotent_consumer",
            "throttle",
            "load_balance",
        ] {
            if let Some(value) = map_get(&entries, key) {
                walk_composite_children(
                    value,
                    &format!("{step_path}.{key}"),
                    ancestor_top,
                    depth + 1,
                    report,
                );
            }
        }
        if let Some(value) = map_get(&entries, "cache") {
            walk_cache_children(
                value,
                &format!("{step_path}.cache"),
                ancestor_top,
                depth + 1,
                report,
            );
        }
    }

    fn walk_route<V: DocValue>(route: &V, route_idx: usize, report: &mut WalkReport) {
        let Some(entries) = route.map_entries() else {
            report.push_unverifiable(format!("routes[{route_idx}]"));
            return;
        };
        report.push_container_pass(format!("routes[{route_idx}]"));
        if let Some(steps) = map_get(&entries, "steps") {
            walk_step_array(
                steps,
                &format!("routes[{route_idx}].steps"),
                Some(route_idx),
                None,
                0,
                report,
            );
        }
        if let Some(error_handler) = map_get(&entries, "error_handler") {
            let handler_path = format!("routes[{route_idx}].error_handler");
            if let Some(handler_entries) = error_handler.map_entries() {
                report.push_container_pass(handler_path.clone());
                if let Some(on_exceptions) = map_get(&handler_entries, "on_exceptions") {
                    let exceptions_path = format!("{handler_path}.on_exceptions");
                    match on_exceptions.seq_items() {
                        Some(items) => {
                            report.push_container_pass(exceptions_path.clone());
                            for (k, item) in items.into_iter().enumerate() {
                                let item_path = format!("{exceptions_path}[{k}]");
                                if let Some(item_entries) = item.map_entries() {
                                    report.push_container_pass(item_path.clone());
                                    if let Some(steps) = map_get(&item_entries, "steps") {
                                        walk_step_array(
                                            steps,
                                            &format!("{item_path}.steps"),
                                            None,
                                            None,
                                            0,
                                            report,
                                        );
                                    }
                                } else {
                                    report.push_unverifiable(item_path);
                                }
                            }
                        }
                        None => report.push_unverifiable(exceptions_path),
                    }
                }
            } else {
                report.push_unverifiable(handler_path);
            }
        }
        if let Some(circuit_breaker) = map_get(&entries, "circuit_breaker") {
            let breaker_path = format!("routes[{route_idx}].circuit_breaker");
            if let Some(breaker_entries) = circuit_breaker.map_entries() {
                report.push_container_pass(breaker_path.clone());
                if let Some(fallback) = map_get(&breaker_entries, "fallback") {
                    walk_step_array(
                        fallback,
                        &format!("{breaker_path}.fallback"),
                        None,
                        None,
                        0,
                        report,
                    );
                }
            } else {
                report.push_unverifiable(breaker_path);
            }
        }
    }

    fn walk_rest<V: DocValue>(block: &V, rest_idx: usize, report: &mut WalkReport) {
        let Some(entries) = block.map_entries() else {
            report.push_unverifiable(format!("rest[{rest_idx}]"));
            return;
        };
        report.push_container_pass(format!("rest[{rest_idx}]"));
        if let Some(operations) = map_get(&entries, "operations") {
            let operations_path = format!("rest[{rest_idx}].operations");
            match operations.seq_items() {
                Some(items) => {
                    report.push_container_pass(operations_path.clone());
                    for (o, item) in items.into_iter().enumerate() {
                        let item_path = format!("{operations_path}[{o}]");
                        if let Some(item_entries) = item.map_entries() {
                            report.push_container_pass(item_path.clone());
                            if let Some(steps) = map_get(&item_entries, "steps") {
                                walk_step_array(
                                    steps,
                                    &format!("{item_path}.steps"),
                                    None,
                                    None,
                                    0,
                                    report,
                                );
                            }
                        } else {
                            report.push_unverifiable(item_path);
                        }
                    }
                }
                None => report.push_unverifiable(operations_path),
            }
        }
    }

    fn walk_document<V: DocValue>(root: &V) -> WalkReport {
        let mut report = WalkReport::default();
        let Some(root_entries) = root.map_entries() else {
            report.push_unverifiable("$".to_string());
            return report;
        };
        if let Some(routes) = map_get(&root_entries, "routes") {
            match routes.seq_items() {
                Some(items) => {
                    report.push_container_pass("routes".to_string());
                    for (route_idx, route) in items.into_iter().enumerate() {
                        walk_route(route, route_idx, &mut report);
                    }
                }
                None => report.push_unverifiable("routes".to_string()),
            }
        }
        if let Some(rest) = map_get(&root_entries, "rest") {
            match rest.seq_items() {
                Some(items) => {
                    report.push_container_pass("rest".to_string());
                    for (rest_idx, block) in items.into_iter().enumerate() {
                        walk_rest(block, rest_idx, &mut report);
                    }
                }
                None => report.push_unverifiable("rest".to_string()),
            }
        }
        report
    }

    /// Walk the parsed document Value and classify every step position and
    /// container across the 19 typed paths. Returns `(path, verdict)` pairs in
    /// document order; empty when the raw text does not parse to a Value.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn classify_step_positions(
        raw_doc: &str,
        format: InputFormat,
    ) -> Vec<(String, PositionVerdict)> {
        match format {
            InputFormat::Yaml => match serde_yml::from_str::<serde_yml::Value>(raw_doc) {
                Ok(doc) => walk_document(&doc)
                    .entries
                    .into_iter()
                    .map(|entry| (entry.path, entry.verdict))
                    .collect(),
                Err(_) => Vec::new(),
            },
            InputFormat::Json => match serde_json::from_str::<serde_json::Value>(raw_doc) {
                Ok(doc) => walk_document(&doc)
                    .entries
                    .into_iter()
                    .map(|entry| (entry.path, entry.verdict))
                    .collect(),
                Err(_) => Vec::new(),
            },
        }
    }

    /// Full attribution pipeline: bounded raw scan, Value parse, walker,
    /// unique top-level candidate check, exact-span lookup, raw-span splice
    /// and native same-format `RouteDslRoutes` replay. Returns the tag and raw
    /// replay error only when every BLOCK rule passes.
    fn attribute_step_error(raw_doc: &str, format: InputFormat) -> Option<(StepTag, String)> {
        let scan = scan_raw_document(raw_doc, format);
        if scan.lossy {
            return None;
        }
        let report = match format {
            InputFormat::Yaml => {
                let doc = serde_yml::from_str::<serde_yml::Value>(raw_doc).ok()?;
                walk_document(&doc)
            }
            InputFormat::Json => {
                let doc = serde_json::from_str::<serde_json::Value>(raw_doc).ok()?;
                walk_document(&doc)
            }
        };
        let mut candidate: Option<(usize, usize, StepTag, String)> = None;
        for entry in &report.entries {
            match &entry.verdict {
                PositionVerdict::Unverifiable => return None,
                PositionVerdict::RenderablePass => {}
                PositionVerdict::RenderableFail(tag, raw_inner) => {
                    let Some((route_idx, step_idx)) = entry.top_level else {
                        // Nested or non-route-array failing position blocks.
                        return None;
                    };
                    if candidate.is_some() {
                        return None;
                    }
                    candidate = Some((route_idx, step_idx, *tag, raw_inner.clone()));
                }
            }
        }
        let (route_idx, step_idx, tag, raw_inner) = candidate?;
        if report.nested_nonempty.contains(&(route_idx, step_idx)) {
            // Candidate carries a non-empty nested step container; no
            // independent evidence path in v1.
            return None;
        }
        let mut span: Option<std::ops::Range<usize>> = None;
        for (r_idx, s_idx, range) in &scan.spans {
            if *r_idx == route_idx && *s_idx == step_idx {
                if span.is_some() {
                    // More than one span would need splicing.
                    return None;
                }
                span = Some(range.clone());
            }
        }
        let range = span?;
        if range.start > range.end || range.end > raw_doc.len() {
            return None;
        }
        if !raw_doc.is_char_boundary(range.start) || !raw_doc.is_char_boundary(range.end) {
            return None;
        }
        let replacement = match format {
            InputFormat::Yaml => "{ \"to\": \"direct:x\" }",
            InputFormat::Json => "{\"to\":\"direct:x\"}",
        };
        let mut spliced =
            String::with_capacity(raw_doc.len() - (range.end - range.start) + replacement.len());
        spliced.push_str(&raw_doc[..range.start]);
        spliced.push_str(replacement);
        spliced.push_str(&raw_doc[range.end..]);
        let replayed = match format {
            InputFormat::Yaml => serde_yml::from_str::<RouteDslRoutes>(&spliced).is_ok(),
            InputFormat::Json => serde_json::from_str::<RouteDslRoutes>(&spliced).is_ok(),
        };
        if !replayed {
            return None;
        }
        Some((tag, raw_inner))
    }

    /// Marker of an already-appended diagnostic suffix. Structural
    /// single-suffix invariant: any message carrying it is returned
    /// byte-identical, so no seam can append a second suffix.
    const STEP_DIAGNOSTIC_SUFFIX_MARKER: &str = " — step key `";

    /// Append a fixed-form diagnostic suffix after the entire original error
    /// when the full pipeline attributes exactly one cause.
    pub(crate) fn augment_untagged_error(
        raw_doc: &str,
        original: &str,
        format: InputFormat,
        provenance: KeyProvenance,
    ) -> String {
        if original.contains(STEP_DIAGNOSTIC_SUFFIX_MARKER) {
            return original.to_string();
        }
        let Some((tag, raw_inner)) = attribute_step_error(raw_doc, format) else {
            return original.to_string();
        };
        let Some(cause) = render_cause(&raw_inner, provenance) else {
            return original.to_string();
        };
        format!(
            "{original} — step key `{}` rejected: {cause}",
            tag.wire_key()
        )
    }

    /// Parser-owned composition guard for the JSON typed-stage untagged-step
    /// error. Accepts ONLY the exact wrapper composition the JSON loader
    /// emits from `serde_json::from_str::<RouteDslRoutes>`, optionally with
    /// the format annotation in front (`JSON DSL error: `, present when the
    /// caller already passed through `annotate_format`):
    ///
    /// `JSON parse error: data did not match any variant of untagged enum
    /// RouteDslStep[ at line N column M]`
    ///
    /// Anchoring at the start (never a bare substring search) keeps echoed
    /// user text (the transacted pre-scan formats unknown keys into the
    /// error) from opening the augmentation path.
    fn is_parser_owned_json_untagged_step_error(message: &str) -> bool {
        if message.contains(STEP_DIAGNOSTIC_SUFFIX_MARKER) {
            return false;
        }
        let message = message.strip_prefix("JSON DSL error: ").unwrap_or(message);
        let Some(rest) = message.strip_prefix("JSON parse error: ") else {
            return false;
        };
        let Some(tail) =
            rest.strip_prefix("data did not match any variant of untagged enum RouteDslStep")
        else {
            return false;
        };
        tail.is_empty() || tail.starts_with(" at line ")
    }

    /// Non-probe JSON adapter: augment a typed-stage untagged-step error with
    /// the diagnostic suffix when the error is the parser-owned JSON
    /// composition; every other error is returned unchanged. Callers attach
    /// this at the public entry points / substitution call sites, never
    /// inside the shared parse fns (which serve several provenance classes).
    pub(crate) fn augment_json_parse_error(
        err: CamelError,
        raw: &str,
        provenance: KeyProvenance,
    ) -> CamelError {
        match err {
            CamelError::RouteError(message) => {
                if is_parser_owned_json_untagged_step_error(&message) {
                    let augmented =
                        augment_untagged_error(raw, &message, InputFormat::Json, provenance);
                    CamelError::RouteError(augmented)
                } else {
                    CamelError::RouteError(message)
                }
            }
            other => other,
        }
    }

    // ------------------------------------------------------------------
    // JSON raw scanner (bounded, duplicate-key fail-closed)
    // ------------------------------------------------------------------

    #[derive(Clone, Copy)]
    enum JsonCtx {
        Root,
        RoutesArray,
        RouteObject(usize),
        StepsArray(usize),
        Other,
    }

    fn scan_json_raw(raw: &str) -> RawScan {
        if raw.len() > SCAN_MAX_BYTES {
            return RawScan {
                lossy: true,
                spans: Vec::new(),
            };
        }
        let mut scanner = JsonRawScanner {
            raw,
            pos: 0,
            spans: Vec::new(),
        };
        let ok = scanner.run().is_ok();
        RawScan {
            lossy: !ok,
            spans: scanner.spans,
        }
    }

    struct JsonRawScanner<'a> {
        raw: &'a str,
        pos: usize,
        spans: Vec<(usize, usize, std::ops::Range<usize>)>,
    }

    impl<'a> JsonRawScanner<'a> {
        fn skip_ws(&mut self) {
            let bytes = self.raw.as_bytes();
            while let Some(&b) = bytes.get(self.pos) {
                if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }

        fn run(&mut self) -> Result<(), ()> {
            self.skip_ws();
            self.parse_value(JsonCtx::Root, 0)?;
            self.skip_ws();
            if self.pos != self.raw.len() {
                return Err(());
            }
            Ok(())
        }

        fn parse_value(&mut self, ctx: JsonCtx, depth: usize) -> Result<(), ()> {
            if depth > SCAN_MAX_DEPTH {
                return Err(());
            }
            self.skip_ws();
            let Some(&b) = self.raw.as_bytes().get(self.pos) else {
                return Err(());
            };
            match b {
                b'{' => self.parse_object(ctx, depth),
                b'[' => self.parse_array(ctx, depth),
                b'"' => {
                    let (_value, next) = decode_json_string(self.raw, self.pos)?;
                    self.pos = next;
                    Ok(())
                }
                b't' => self.expect_literal("true"),
                b'f' => self.expect_literal("false"),
                b'n' => self.expect_literal("null"),
                b'-' | b'0'..=b'9' => self.parse_number(),
                _ => Err(()),
            }
        }

        fn expect_literal(&mut self, literal: &str) -> Result<(), ()> {
            let bytes = self.raw.as_bytes();
            let tail = &bytes[self.pos..];
            if !tail.starts_with(literal.as_bytes()) {
                return Err(());
            }
            let end = self.pos + literal.len();
            if let Some(&next) = bytes.get(end)
                && !matches!(next, b' ' | b'\t' | b'\n' | b'\r' | b',' | b']' | b'}')
            {
                return Err(());
            }
            self.pos = end;
            Ok(())
        }

        fn parse_number(&mut self) -> Result<(), ()> {
            let bytes = self.raw.as_bytes();
            let mut i = self.pos;
            if bytes.get(i) == Some(&b'-') {
                i += 1;
            }
            match bytes.get(i) {
                Some(b'0') => i += 1,
                Some(b'1'..=b'9') => {
                    i += 1;
                    while matches!(bytes.get(i), Some(b'0'..=b'9')) {
                        i += 1;
                    }
                }
                _ => return Err(()),
            }
            if bytes.get(i) == Some(&b'.') {
                i += 1;
                let digits_start = i;
                while matches!(bytes.get(i), Some(b'0'..=b'9')) {
                    i += 1;
                }
                if i == digits_start {
                    return Err(());
                }
            }
            if matches!(bytes.get(i), Some(b'e') | Some(b'E')) {
                i += 1;
                if matches!(bytes.get(i), Some(b'+') | Some(b'-')) {
                    i += 1;
                }
                let digits_start = i;
                while matches!(bytes.get(i), Some(b'0'..=b'9')) {
                    i += 1;
                }
                if i == digits_start {
                    return Err(());
                }
            }
            if let Some(&next) = bytes.get(i)
                && !matches!(next, b' ' | b'\t' | b'\n' | b'\r' | b',' | b']' | b'}')
            {
                return Err(());
            }
            self.pos = i;
            Ok(())
        }

        fn parse_object(&mut self, ctx: JsonCtx, depth: usize) -> Result<(), ()> {
            self.pos += 1; // `{`
            let mut keys: HashSet<String> = HashSet::new();
            self.skip_ws();
            if self.raw.as_bytes().get(self.pos) == Some(&b'}') {
                self.pos += 1;
                return Ok(());
            }
            loop {
                self.skip_ws();
                if self.raw.as_bytes().get(self.pos) != Some(&b'"') {
                    return Err(());
                }
                let (key, next) = decode_json_string(self.raw, self.pos)?;
                if !keys.insert(key.clone()) {
                    // Raw or decoded-equivalent duplicate key: fail-closed.
                    return Err(());
                }
                self.pos = next;
                self.skip_ws();
                if self.raw.as_bytes().get(self.pos) != Some(&b':') {
                    return Err(());
                }
                self.pos += 1;
                let child_ctx = match (ctx, key.as_str()) {
                    (JsonCtx::Root, "routes") => JsonCtx::RoutesArray,
                    (JsonCtx::RouteObject(route_idx), "steps") => JsonCtx::StepsArray(route_idx),
                    _ => JsonCtx::Other,
                };
                self.parse_value(child_ctx, depth + 1)?;
                self.skip_ws();
                match self.raw.as_bytes().get(self.pos) {
                    Some(&b',') => self.pos += 1,
                    Some(&b'}') => {
                        self.pos += 1;
                        break;
                    }
                    _ => return Err(()),
                }
            }
            Ok(())
        }

        fn parse_array(&mut self, ctx: JsonCtx, depth: usize) -> Result<(), ()> {
            self.pos += 1; // `[`
            self.skip_ws();
            if self.raw.as_bytes().get(self.pos) == Some(&b']') {
                self.pos += 1;
                return Ok(());
            }
            let mut idx = 0usize;
            loop {
                self.skip_ws();
                let start = self.pos;
                let child_ctx = match ctx {
                    JsonCtx::RoutesArray => JsonCtx::RouteObject(idx),
                    JsonCtx::StepsArray(route_idx) => {
                        let _ = route_idx;
                        JsonCtx::Other
                    }
                    _ => JsonCtx::Other,
                };
                self.parse_value(child_ctx, depth + 1)?;
                let end = self.pos;
                if let JsonCtx::StepsArray(route_idx) = ctx {
                    self.spans.push((route_idx, idx, start..end));
                    if self.spans.len() > SCAN_MAX_SPANS {
                        return Err(());
                    }
                }
                idx += 1;
                self.skip_ws();
                match self.raw.as_bytes().get(self.pos) {
                    Some(&b',') => self.pos += 1,
                    Some(&b']') => {
                        self.pos += 1;
                        break;
                    }
                    _ => return Err(()),
                }
            }
            Ok(())
        }
    }

    fn parse_json_hex4(bytes: &[u8], start: usize) -> Result<u16, ()> {
        let mut value = 0u16;
        for offset in 0..4 {
            let &b = bytes.get(start + offset).ok_or(())?;
            let digit = match b {
                b'0'..=b'9' => (b - b'0') as u16,
                b'a'..=b'f' => (b - b'a' + 10) as u16,
                b'A'..=b'F' => (b - b'A' + 10) as u16,
                _ => return Err(()),
            };
            value = (value << 4) | digit;
        }
        Ok(value)
    }

    fn decode_json_string(raw: &str, start: usize) -> Result<(String, usize), ()> {
        let bytes = raw.as_bytes();
        if bytes.get(start) != Some(&b'"') {
            return Err(());
        }
        let mut i = start + 1;
        let mut out = String::new();
        while i < bytes.len() {
            let b = bytes[i];
            match b {
                b'"' => return Ok((out, i + 1)),
                b'\\' => {
                    i += 1;
                    let Some(&esc) = bytes.get(i) else {
                        return Err(());
                    };
                    match esc {
                        b'"' => {
                            out.push('"');
                            i += 1;
                        }
                        b'\\' => {
                            out.push('\\');
                            i += 1;
                        }
                        b'/' => {
                            out.push('/');
                            i += 1;
                        }
                        b'b' => {
                            out.push('\u{0008}');
                            i += 1;
                        }
                        b'f' => {
                            out.push('\u{000C}');
                            i += 1;
                        }
                        b'n' => {
                            out.push('\n');
                            i += 1;
                        }
                        b'r' => {
                            out.push('\r');
                            i += 1;
                        }
                        b't' => {
                            out.push('\t');
                            i += 1;
                        }
                        b'u' => {
                            i += 1;
                            let hi = parse_json_hex4(bytes, i)?;
                            i += 4;
                            let codepoint = if (0xD800..=0xDBFF).contains(&hi) {
                                if bytes.get(i) != Some(&b'\\') || bytes.get(i + 1) != Some(&b'u') {
                                    return Err(());
                                }
                                i += 2;
                                let lo = parse_json_hex4(bytes, i)?;
                                i += 4;
                                if !(0xDC00..=0xDFFF).contains(&lo) {
                                    return Err(());
                                }
                                0x10000 + (((hi as u32 - 0xD800) << 10) | (lo as u32 - 0xDC00))
                            } else if (0xDC00..=0xDFFF).contains(&hi) {
                                return Err(());
                            } else {
                                hi as u32
                            };
                            let ch = char::from_u32(codepoint).ok_or(())?;
                            out.push(ch);
                        }
                        _ => return Err(()),
                    }
                }
                b if b < 0x20 => return Err(()),
                b if b < 0x80 => {
                    out.push(b as char);
                    i += 1;
                }
                _ => {
                    let ch = raw[i..].chars().next().ok_or(())?;
                    out.push(ch);
                    i += ch.len_utf8();
                }
            }
        }
        Err(())
    }

    // ------------------------------------------------------------------
    // YAML raw scanner (bounded block scanner + flow scanner, fail-closed)
    // ------------------------------------------------------------------

    #[derive(Clone, Copy)]
    struct YamlLine {
        start: usize,
        end: usize,
    }

    #[derive(Clone, Copy)]
    struct YamlCur {
        content_start: usize,
        end: usize,
        indent: usize,
        base_indent: usize,
        pending: bool,
    }

    #[derive(Clone, Copy)]
    enum YamlTarget {
        Root,
        RoutesList,
        RouteMap(usize),
        StepsList(usize),
        Other,
    }

    #[derive(Clone, Copy)]
    enum YamlMapCtx {
        Root,
        Route(usize),
        Other,
    }

    #[derive(Clone, Copy)]
    enum YamlSeqCtx {
        RoutesList,
        StepsList(usize),
        Other,
    }

    fn scan_yaml_raw(raw: &str) -> RawScan {
        if raw.len() > SCAN_MAX_BYTES {
            return RawScan {
                lossy: true,
                spans: Vec::new(),
            };
        }
        let mut lines = Vec::new();
        let mut line_start = 0usize;
        let bytes = raw.as_bytes();
        for (idx, &b) in bytes.iter().enumerate() {
            if b == b'\n' {
                let mut end = idx;
                if end > line_start && bytes[end - 1] == b'\r' {
                    end -= 1;
                }
                lines.push(YamlLine {
                    start: line_start,
                    end,
                });
                line_start = idx + 1;
            }
        }
        if line_start < bytes.len() {
            lines.push(YamlLine {
                start: line_start,
                end: bytes.len(),
            });
        }
        let mut scanner = YamlRawScanner {
            raw,
            lines,
            idx: 0,
            pending: None,
            spans: Vec::new(),
            depth: 0,
            last_end: 0,
        };
        let ok = scanner.parse_root().is_ok() && matches!(scanner.peek_significant(), Ok(None));
        RawScan {
            lossy: !ok,
            spans: scanner.spans,
        }
    }

    struct YamlRawScanner<'a> {
        raw: &'a str,
        lines: Vec<YamlLine>,
        idx: usize,
        pending: Option<YamlCur>,
        spans: Vec<(usize, usize, std::ops::Range<usize>)>,
        depth: usize,
        last_end: usize,
    }

    impl<'a> YamlRawScanner<'a> {
        fn slice(&self, start: usize, end: usize) -> &'a str {
            &self.raw[start..end]
        }

        fn peek_significant(&mut self) -> Result<Option<YamlCur>, ()> {
            if let Some(pending) = self.pending {
                return Ok(Some(pending));
            }
            loop {
                if self.idx >= self.lines.len() {
                    return Ok(None);
                }
                let line = self.lines[self.idx];
                let content = self.slice(line.start, line.end);
                let mut spaces = 0usize;
                for &b in content.as_bytes() {
                    match b {
                        b' ' => spaces += 1,
                        b'\t' => return Err(()),
                        _ => break,
                    }
                }
                let rest = &content[spaces..];
                let trimmed = rest.trim_end();
                if trimmed.is_empty()
                    || trimmed.starts_with('#')
                    || (spaces == 0 && (trimmed == "---" || trimmed == "..."))
                {
                    self.idx += 1;
                    continue;
                }
                return Ok(Some(YamlCur {
                    content_start: line.start + spaces,
                    end: line.end,
                    indent: spaces,
                    base_indent: spaces,
                    pending: false,
                }));
            }
        }

        fn consume_line(&mut self, cur: YamlCur) {
            if cur.pending {
                self.pending = None;
            } else {
                self.idx += 1;
            }
            self.last_end = cur.end;
        }

        fn parse_root(&mut self) -> Result<(), ()> {
            let Some(cur) = self.peek_significant()? else {
                return Ok(());
            };
            self.parse_block_at(cur, YamlTarget::Root)
        }

        fn parse_block_at(&mut self, cur: YamlCur, target: YamlTarget) -> Result<(), ()> {
            let text = self.slice(cur.content_start, cur.end);
            if is_dash_indicator(text) {
                let seq_ctx = match target {
                    YamlTarget::RoutesList => YamlSeqCtx::RoutesList,
                    YamlTarget::StepsList(route_idx) => YamlSeqCtx::StepsList(route_idx),
                    _ => YamlSeqCtx::Other,
                };
                return self.parse_sequence(cur.indent, seq_ctx);
            }
            if text.starts_with('{') || text.starts_with('[') {
                self.consume_line(cur);
                return self.parse_inline_value(
                    cur.content_start,
                    cur.end,
                    cur.base_indent,
                    target,
                );
            }
            if find_mapping_colon(text).is_some() {
                let map_ctx = match target {
                    YamlTarget::Root => YamlMapCtx::Root,
                    YamlTarget::RouteMap(route_idx) => YamlMapCtx::Route(route_idx),
                    _ => YamlMapCtx::Other,
                };
                return self.parse_mapping(cur.indent, map_ctx);
            }
            self.consume_line(cur);
            self.parse_inline_value(cur.content_start, cur.end, cur.base_indent, target)
        }

        fn enter_depth(&mut self) -> Result<(), ()> {
            if self.depth >= SCAN_MAX_DEPTH {
                return Err(());
            }
            self.depth += 1;
            Ok(())
        }

        fn parse_sequence(&mut self, indent: usize, seq_ctx: YamlSeqCtx) -> Result<(), ()> {
            self.enter_depth()?;
            let result = self.parse_sequence_inner(indent, seq_ctx);
            self.depth -= 1;
            result
        }

        fn parse_sequence_inner(&mut self, indent: usize, seq_ctx: YamlSeqCtx) -> Result<(), ()> {
            let mut item_idx = 0usize;
            while let Some(cur) = self.peek_significant()? {
                if cur.indent < indent {
                    break;
                }
                if cur.indent > indent {
                    return Err(());
                }
                let text = self.slice(cur.content_start, cur.end);
                if !is_dash_indicator(text) {
                    break;
                }
                let bytes = self.raw.as_bytes();
                let mut pos = cur.content_start + 1;
                while pos < cur.end && matches!(bytes[pos], b' ' | b'\t') {
                    pos += 1;
                }
                let rest = self.slice(pos, cur.end);
                let trimmed_rest = rest.trim_start();
                let rest_empty_or_comment =
                    trimmed_rest.trim_end().is_empty() || trimmed_rest.starts_with('#');

                let step_span_start = match seq_ctx {
                    YamlSeqCtx::StepsList(route_idx) => {
                        if rest_empty_or_comment {
                            // Dash-only step node: cannot pin a span safely.
                            return Err(());
                        }
                        let first = rest.trim_start();
                        if first.starts_with('{') || first.starts_with('[') {
                            None // flow-style step node records no span
                        } else {
                            Some((route_idx, item_idx, pos))
                        }
                    }
                    _ => None,
                };

                self.consume_line(cur);
                if !rest_empty_or_comment {
                    let line_start = cur.content_start - cur.indent;
                    self.pending = Some(YamlCur {
                        content_start: pos,
                        end: cur.end,
                        indent: pos - line_start,
                        base_indent: indent,
                        pending: true,
                    });
                }

                let item_target = match seq_ctx {
                    YamlSeqCtx::RoutesList => YamlTarget::RouteMap(item_idx),
                    _ => YamlTarget::Other,
                };
                if let Some(pending) = self.pending {
                    self.parse_block_at(pending, item_target)?;
                } else if let Some(next) = self.peek_significant()?
                    && next.indent > indent
                {
                    self.parse_block_at(next, item_target)?;
                }
                if let Some((route_idx, step_idx, start)) = step_span_start {
                    if self.spans.len() >= SCAN_MAX_SPANS {
                        return Err(());
                    }
                    if self.last_end < start {
                        return Err(());
                    }
                    self.spans.push((route_idx, step_idx, start..self.last_end));
                }
                item_idx += 1;
            }
            Ok(())
        }

        fn parse_mapping(&mut self, indent: usize, ctx: YamlMapCtx) -> Result<(), ()> {
            self.enter_depth()?;
            let result = self.parse_mapping_inner(indent, ctx);
            self.depth -= 1;
            result
        }

        fn parse_mapping_inner(&mut self, indent: usize, ctx: YamlMapCtx) -> Result<(), ()> {
            let mut keys: HashSet<String> = HashSet::new();
            while let Some(cur) = self.peek_significant()? {
                if cur.indent < indent {
                    break;
                }
                if cur.indent > indent {
                    return Err(());
                }
                let text = self.slice(cur.content_start, cur.end);
                if is_dash_indicator(text) {
                    break;
                }
                if text.starts_with('{') || text.starts_with('[') {
                    return Err(());
                }
                let Some(colon) = find_mapping_colon(text) else {
                    return Err(());
                };
                let key_raw = text[..colon].trim_end();
                let key = decode_yaml_key(key_raw)?;
                if !keys.insert(key.clone()) {
                    return Err(());
                }
                let child_target = match (ctx, key.as_str()) {
                    (YamlMapCtx::Root, "routes") => YamlTarget::RoutesList,
                    (YamlMapCtx::Route(route_idx), "steps") => YamlTarget::StepsList(route_idx),
                    _ => YamlTarget::Other,
                };
                let bytes = self.raw.as_bytes();
                let mut vpos = cur.content_start + colon + 1;
                while vpos < cur.end && matches!(bytes[vpos], b' ' | b'\t') {
                    vpos += 1;
                }
                let rhs = self.slice(vpos, cur.end);
                let stripped = strip_yaml_comment(rhs).trim_end();
                self.consume_line(cur);
                if stripped.is_empty() {
                    if let Some(next) = self.peek_significant()? {
                        let next_text = self.slice(next.content_start, next.end);
                        if next.indent > indent
                            || (next.indent == indent && is_dash_indicator(next_text))
                        {
                            self.parse_block_at(next, child_target)?;
                        }
                    }
                    continue;
                }
                self.parse_inline_value(vpos, cur.end, indent, child_target)?;
            }
            Ok(())
        }

        fn parse_inline_value(
            &mut self,
            vpos: usize,
            line_end: usize,
            base_indent: usize,
            _child_target: YamlTarget,
        ) -> Result<(), ()> {
            let rhs = self.slice(vpos, line_end);
            let stripped = strip_yaml_comment(rhs).trim_end();
            if stripped.is_empty() {
                return Ok(());
            }
            let node_end = vpos + stripped.len();
            self.last_end = node_end;
            let first = stripped.as_bytes()[0];
            if first == b'|' || first == b'>' {
                for &b in &stripped.as_bytes()[1..] {
                    if !matches!(b, b'+' | b'-' | b'1'..=b'9' | b' ' | b'\t') {
                        return Err(());
                    }
                }
                return self.skip_block_scalar(base_indent);
            }
            if first == b'{' || first == b'[' {
                let mut flow = YamlFlowScanner::new(stripped);
                flow.parse_value_top()?;
                if flow.pos != stripped.len() {
                    return Err(());
                }
                return Ok(());
            }
            if first == b'\'' || first == b'"' {
                let used = if first == b'\'' {
                    decode_yaml_single_quoted(stripped)?.1
                } else {
                    decode_yaml_double_quoted(stripped)?.1
                };
                if !stripped[used..].trim().is_empty() {
                    return Err(());
                }
                return Ok(());
            }
            if matches!(first, b'&' | b'*' | b'!' | b'@' | b'`') {
                return Err(());
            }
            Ok(())
        }

        fn skip_block_scalar(&mut self, base_indent: usize) -> Result<(), ()> {
            loop {
                if self.idx >= self.lines.len() {
                    break;
                }
                let line = self.lines[self.idx];
                let content = self.slice(line.start, line.end);
                if content.trim().is_empty() {
                    self.idx += 1;
                    continue;
                }
                let spaces = content.bytes().take_while(|b| *b == b' ').count();
                if spaces > base_indent {
                    self.idx += 1;
                    self.last_end = line.end;
                } else {
                    break;
                }
            }
            Ok(())
        }
    }

    fn is_dash_indicator(text: &str) -> bool {
        let bytes = text.as_bytes();
        bytes.first() == Some(&b'-')
            && (bytes.len() == 1 || matches!(bytes.get(1), Some(b' ') | Some(b'\t')))
    }

    fn find_mapping_colon(text: &str) -> Option<usize> {
        let bytes = text.as_bytes();
        let mut i = 0usize;
        let mut quote: Option<u8> = None;
        let mut flow_depth = 0i32;
        while i < bytes.len() {
            let b = bytes[i];
            match quote {
                Some(b'\'') => {
                    if b == b'\'' {
                        if bytes.get(i + 1) == Some(&b'\'') {
                            i += 2;
                            continue;
                        }
                        quote = None;
                    }
                    i += 1;
                }
                Some(b'"') => {
                    if b == b'\\' {
                        i += 2;
                        continue;
                    }
                    if b == b'"' {
                        quote = None;
                    }
                    i += 1;
                }
                _ => match b {
                    b'\'' => {
                        quote = Some(b'\'');
                        i += 1;
                    }
                    b'"' => {
                        quote = Some(b'"');
                        i += 1;
                    }
                    b'[' | b'{' => {
                        flow_depth += 1;
                        i += 1;
                    }
                    b']' | b'}' => {
                        flow_depth -= 1;
                        i += 1;
                    }
                    b':' if flow_depth == 0 => {
                        let next = bytes.get(i + 1);
                        if next.is_none() || matches!(next, Some(b' ') | Some(b'\t')) {
                            return Some(i);
                        }
                        i += 1;
                    }
                    _ => i += 1,
                },
            }
        }
        None
    }

    fn strip_yaml_comment(text: &str) -> &str {
        let bytes = text.as_bytes();
        let mut i = 0usize;
        let mut quote: Option<u8> = None;
        while i < bytes.len() {
            let b = bytes[i];
            match quote {
                Some(b'\'') => {
                    if b == b'\'' {
                        if bytes.get(i + 1) == Some(&b'\'') {
                            i += 2;
                            continue;
                        }
                        quote = None;
                    }
                    i += 1;
                }
                Some(b'"') => {
                    if b == b'\\' {
                        i += 2;
                        continue;
                    }
                    if b == b'"' {
                        quote = None;
                    }
                    i += 1;
                }
                _ => match b {
                    b'\'' => {
                        quote = Some(b'\'');
                        i += 1;
                    }
                    b'"' => {
                        quote = Some(b'"');
                        i += 1;
                    }
                    b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => {
                        return &text[..i];
                    }
                    _ => i += 1,
                },
            }
        }
        text
    }

    fn decode_yaml_single_quoted(text: &str) -> Result<(String, usize), ()> {
        let bytes = text.as_bytes();
        if bytes.first() != Some(&b'\'') {
            return Err(());
        }
        let mut i = 1usize;
        let mut out = String::new();
        while i < bytes.len() {
            if bytes[i] == b'\'' {
                if bytes.get(i + 1) == Some(&b'\'') {
                    out.push('\'');
                    i += 2;
                    continue;
                }
                return Ok((out, i + 1));
            }
            let ch = text[i..].chars().next().ok_or(())?;
            out.push(ch);
            i += ch.len_utf8();
        }
        Err(())
    }

    fn decode_yaml_double_quoted(text: &str) -> Result<(String, usize), ()> {
        let bytes = text.as_bytes();
        if bytes.first() != Some(&b'"') {
            return Err(());
        }
        let mut i = 1usize;
        let mut out = String::new();
        while i < bytes.len() {
            let b = bytes[i];
            match b {
                b'"' => return Ok((out, i + 1)),
                b'\\' => {
                    i += 1;
                    let Some(&esc) = bytes.get(i) else {
                        return Err(());
                    };
                    match esc {
                        b'0' => {
                            out.push('\0');
                            i += 1;
                        }
                        b'a' => {
                            out.push('\u{0007}');
                            i += 1;
                        }
                        b'b' => {
                            out.push('\u{0008}');
                            i += 1;
                        }
                        b't' => {
                            out.push('\t');
                            i += 1;
                        }
                        b'n' => {
                            out.push('\n');
                            i += 1;
                        }
                        b'v' => {
                            out.push('\u{000B}');
                            i += 1;
                        }
                        b'f' => {
                            out.push('\u{000C}');
                            i += 1;
                        }
                        b'r' => {
                            out.push('\r');
                            i += 1;
                        }
                        b'e' => {
                            out.push('\u{001B}');
                            i += 1;
                        }
                        b' ' => {
                            out.push(' ');
                            i += 1;
                        }
                        b'"' => {
                            out.push('"');
                            i += 1;
                        }
                        b'/' => {
                            out.push('/');
                            i += 1;
                        }
                        b'\\' => {
                            out.push('\\');
                            i += 1;
                        }
                        b'N' => {
                            out.push('\u{0085}');
                            i += 1;
                        }
                        b'_' => {
                            out.push('\u{00A0}');
                            i += 1;
                        }
                        b'L' => {
                            out.push('\u{2028}');
                            i += 1;
                        }
                        b'P' => {
                            out.push('\u{2029}');
                            i += 1;
                        }
                        b'x' => {
                            let cp = parse_yaml_hex(bytes, i + 1, 2)?;
                            out.push(char::from_u32(cp).ok_or(())?);
                            i += 3;
                        }
                        b'u' => {
                            let cp = parse_yaml_hex(bytes, i + 1, 4)?;
                            out.push(char::from_u32(cp).ok_or(())?);
                            i += 5;
                        }
                        b'U' => {
                            let cp = parse_yaml_hex(bytes, i + 1, 8)?;
                            out.push(char::from_u32(cp).ok_or(())?);
                            i += 9;
                        }
                        _ => return Err(()),
                    }
                }
                b if b < 0x20 => return Err(()),
                b if b < 0x80 => {
                    out.push(b as char);
                    i += 1;
                }
                _ => {
                    let ch = text[i..].chars().next().ok_or(())?;
                    out.push(ch);
                    i += ch.len_utf8();
                }
            }
        }
        Err(())
    }

    fn parse_yaml_hex(bytes: &[u8], start: usize, digits: usize) -> Result<u32, ()> {
        let mut value = 0u32;
        for offset in 0..digits {
            let &b = bytes.get(start + offset).ok_or(())?;
            let digit = match b {
                b'0'..=b'9' => (b - b'0') as u32,
                b'a'..=b'f' => (b - b'a' + 10) as u32,
                b'A'..=b'F' => (b - b'A' + 10) as u32,
                _ => return Err(()),
            };
            value = (value << 4) | digit;
        }
        Ok(value)
    }

    fn is_yaml_number(text: &str) -> bool {
        let unsigned = text
            .strip_prefix('+')
            .or_else(|| text.strip_prefix('-'))
            .unwrap_or(text);
        if unsigned.is_empty() {
            return false;
        }
        if unsigned.parse::<u64>().is_ok() || unsigned.parse::<i64>().is_ok() {
            return true;
        }
        if unsigned.chars().any(|c| c.is_ascii_digit()) && unsigned.parse::<f64>().is_ok() {
            return true;
        }
        let lower = unsigned.to_ascii_lowercase();
        matches!(lower.as_str(), ".inf" | ".nan")
            || lower.starts_with("0x")
            || lower.starts_with("0o")
            || lower.starts_with("0b")
    }

    fn is_non_string_plain_key(text: &str) -> bool {
        matches!(
            text,
            "null"
                | "Null"
                | "NULL"
                | "~"
                | "true"
                | "True"
                | "TRUE"
                | "false"
                | "False"
                | "FALSE"
                | "yes"
                | "Yes"
                | "YES"
                | "no"
                | "No"
                | "NO"
                | "on"
                | "On"
                | "ON"
                | "off"
                | "Off"
                | "OFF"
        ) || is_yaml_number(text)
    }

    fn decode_yaml_key(raw: &str) -> Result<String, ()> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err(());
        }
        if raw == "?" || raw.starts_with("? ") {
            return Err(());
        }
        if raw.starts_with('[') || raw.starts_with('{') {
            return Err(());
        }
        if raw == "<<" {
            return Err(());
        }
        if matches!(raw.as_bytes()[0], b'&' | b'*' | b'!') {
            return Err(());
        }
        if raw.starts_with('\'') {
            let (decoded, used) = decode_yaml_single_quoted(raw)?;
            if used != raw.len() {
                return Err(());
            }
            Ok(decoded)
        } else if raw.starts_with('"') {
            let (decoded, used) = decode_yaml_double_quoted(raw)?;
            if used != raw.len() {
                return Err(());
            }
            Ok(decoded)
        } else {
            if is_non_string_plain_key(raw) {
                return Err(());
            }
            Ok(raw.to_string())
        }
    }

    struct YamlFlowScanner<'a> {
        text: &'a str,
        pos: usize,
        depth: usize,
    }

    impl<'a> YamlFlowScanner<'a> {
        fn new(text: &'a str) -> Self {
            Self {
                text,
                pos: 0,
                depth: 0,
            }
        }

        fn bytes(&self) -> &'a [u8] {
            self.text.as_bytes()
        }

        fn skip_ws(&mut self) {
            let bytes = self.bytes();
            while let Some(&b) = bytes.get(self.pos) {
                if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }

        fn parse_value_top(&mut self) -> Result<(), ()> {
            self.parse_value()?;
            self.skip_ws();
            Ok(())
        }

        fn parse_value(&mut self) -> Result<(), ()> {
            if self.depth >= SCAN_MAX_DEPTH {
                return Err(());
            }
            self.depth += 1;
            let result = self.parse_value_inner();
            self.depth -= 1;
            result
        }

        fn parse_value_inner(&mut self) -> Result<(), ()> {
            self.skip_ws();
            let Some(&b) = self.bytes().get(self.pos) else {
                return Err(());
            };
            match b {
                b'[' => self.parse_sequence(),
                b'{' => self.parse_mapping(),
                b'\'' => {
                    let (_decoded, used) = decode_yaml_single_quoted(&self.text[self.pos..])?;
                    self.pos += used;
                    Ok(())
                }
                b'"' => {
                    let (_decoded, used) = decode_yaml_double_quoted(&self.text[self.pos..])?;
                    self.pos += used;
                    Ok(())
                }
                b'&' | b'*' | b'!' | b',' | b']' | b'}' => Err(()),
                _ => self.parse_plain_scalar(),
            }
        }

        fn parse_plain_scalar(&mut self) -> Result<(), ()> {
            let bytes = self.bytes();
            let start = self.pos;
            while self.pos < bytes.len() {
                match bytes[self.pos] {
                    b',' | b']' | b'}' => break,
                    _ => self.pos += 1,
                }
            }
            let text = self.text[start..self.pos].trim();
            if text.is_empty() {
                return Err(());
            }
            if matches!(text.as_bytes()[0], b'&' | b'*' | b'!' | b'@' | b'`') {
                return Err(());
            }
            Ok(())
        }

        fn parse_sequence(&mut self) -> Result<(), ()> {
            self.pos += 1; // `[`
            self.skip_ws();
            if self.bytes().get(self.pos) == Some(&b']') {
                self.pos += 1;
                return Ok(());
            }
            loop {
                self.skip_ws();
                if self.bytes().get(self.pos) == Some(&b']') {
                    self.pos += 1;
                    return Ok(());
                }
                self.parse_value()?;
                self.skip_ws();
                match self.bytes().get(self.pos) {
                    Some(&b',') => self.pos += 1,
                    Some(&b']') => {
                        self.pos += 1;
                        return Ok(());
                    }
                    _ => return Err(()),
                }
            }
        }

        fn parse_mapping(&mut self) -> Result<(), ()> {
            self.pos += 1; // `{`
            let mut keys: HashSet<String> = HashSet::new();
            self.skip_ws();
            if self.bytes().get(self.pos) == Some(&b'}') {
                self.pos += 1;
                return Ok(());
            }
            loop {
                self.skip_ws();
                if self.bytes().get(self.pos) == Some(&b'}') {
                    self.pos += 1;
                    return Ok(());
                }
                let key = self.parse_flow_key()?;
                if !keys.insert(key) {
                    return Err(());
                }
                self.skip_ws();
                if self.bytes().get(self.pos) != Some(&b':') {
                    return Err(());
                }
                self.pos += 1;
                self.skip_ws();
                if !matches!(self.bytes().get(self.pos), Some(b',') | Some(b'}') | None) {
                    self.parse_value()?;
                }
                self.skip_ws();
                match self.bytes().get(self.pos) {
                    Some(&b',') => self.pos += 1,
                    Some(&b'}') => {
                        self.pos += 1;
                        return Ok(());
                    }
                    _ => return Err(()),
                }
            }
        }

        fn parse_flow_key(&mut self) -> Result<String, ()> {
            self.skip_ws();
            let Some(&b) = self.bytes().get(self.pos) else {
                return Err(());
            };
            match b {
                b'\'' => {
                    let (decoded, used) = decode_yaml_single_quoted(&self.text[self.pos..])?;
                    self.pos += used;
                    Ok(decoded)
                }
                b'"' => {
                    let (decoded, used) = decode_yaml_double_quoted(&self.text[self.pos..])?;
                    self.pos += used;
                    Ok(decoded)
                }
                b'&' | b'*' | b'!' | b'?' | b'[' | b'{' => Err(()),
                _ => {
                    let bytes = self.bytes();
                    let start = self.pos;
                    while self.pos < bytes.len() {
                        match bytes[self.pos] {
                            b':' | b',' | b'}' => break,
                            _ => self.pos += 1,
                        }
                    }
                    let raw = self.text[start..self.pos].trim();
                    if raw.is_empty() {
                        return Err(());
                    }
                    decode_yaml_key(raw)
                }
            }
        }
    }

    #[cfg(test)]
    mod diagnostics_tests {
        use super::*;
        use noyalib::compat::serde_yaml as serde_yml;

        fn all_tags() -> Vec<StepTag> {
            vec![
                StepTag::To,
                StepTag::SetHeader,
                StepTag::Throw,
                StepTag::SetHeaderIfAbsent,
                StepTag::ContentNegotiation,
                StepTag::ResponseMarshal,
                StepTag::RemoveHeader,
                StepTag::SetProperty,
                StepTag::SetBody,
                StepTag::Bean,
                StepTag::Choice,
                StepTag::DynamicRouter,
                StepTag::Filter,
                StepTag::Function,
                StepTag::LoadBalance,
                StepTag::Log,
                StepTag::Split,
                StepTag::Aggregate,
                StepTag::WireTap,
                StepTag::Multicast,
                StepTag::Transacted,
                StepTag::RoutingSlip,
                StepTag::RecipientList,
                StepTag::ScatterGather,
                StepTag::Stop,
                StepTag::StreamCache,
                StepTag::Throttle,
                StepTag::Transform,
                StepTag::Script,
                StepTag::ConvertBodyTo,
                StepTag::Marshal,
                StepTag::Unmarshal,
                StepTag::Delay,
                StepTag::DoTry,
                StepTag::Loop,
                StepTag::Validate,
                StepTag::Enrich,
                StepTag::PollEnrich,
                StepTag::IdempotentConsumer,
                StepTag::Cache,
                StepTag::CacheInvalidate,
                StepTag::CachePeekStale,
                StepTag::CacheClear,
                StepTag::CacheStats,
                StepTag::ClaimCheck,
                StepTag::Sampling,
                StepTag::Sort,
                StepTag::Resequence,
                StepTag::Metric,
            ]
        }

        #[test]
        fn tag_table_covers_authorable_variants() {
            let tags = all_tags();
            assert_eq!(tags.len(), 49, "RouteDslStep enum has 49 variants");
            let skip_arms: Vec<StepTag> =
                tags.iter().copied().filter(|t| t.is_skip_arm()).collect();
            assert_eq!(
                skip_arms,
                vec![
                    StepTag::SetHeaderIfAbsent,
                    StepTag::ContentNegotiation,
                    StepTag::ResponseMarshal,
                ],
                "exactly 3 skip_deserializing arms"
            );
            assert_eq!(
                STEP_TAG_TABLE.len(),
                46,
                "STEP_TAG_TABLE has 46 authorable entries"
            );
            for tag in &tags {
                if tag.is_skip_arm() {
                    continue;
                }
                let key = tag.wire_key();
                let matches: Vec<&(&str, StepTag)> =
                    STEP_TAG_TABLE.iter().filter(|(k, _)| *k == key).collect();
                assert_eq!(matches.len(), 1, "wire key {key} present once");
                assert_eq!(matches[0].1, *tag, "wire key {key} maps to {tag:?}");
            }
            for tag in &skip_arms {
                assert!(
                    !STEP_TAG_TABLE.iter().any(|(_, t)| t == tag),
                    "skip arm {tag:?} is not a table value"
                );
            }
            assert!(
                !STEP_TAG_TABLE.iter().any(|(k, _)| *k == "consumes"),
                "skip-arm-only wire key `consumes` is not a table entry"
            );
            assert!(
                STEP_TAG_TABLE
                    .iter()
                    .any(|(k, t)| *k == "loop" && *t == StepTag::Loop),
                "renamed `loop` key present"
            );
        }

        #[test]
        fn tag_table_keys_unique() {
            let mut keys: Vec<&str> = STEP_TAG_TABLE.iter().map(|(k, _)| *k).collect();
            keys.sort_unstable();
            let before = keys.len();
            keys.dedup();
            assert_eq!(before, keys.len(), "duplicate wire key in STEP_TAG_TABLE");
        }

        #[test]
        fn replay_step_tag_dispatch_is_typed() {
            let valid: serde_yml::Value =
                serde_yml::from_str("to: direct:x\n").expect("valid yaml value");
            assert!(
                replay_step_tag(StepTag::To, valid.clone()).is_ok(),
                "valid `to` mapping deserializes under StepTag::To"
            );
            assert!(
                replay_step_tag(StepTag::Script, valid).is_err(),
                "the same Value under StepTag::Script errors — typed dispatch"
            );

            let valid_json: serde_json::Value = serde_json::json!({"to": "direct:x"});
            assert!(replay_step_tag_json(StepTag::To, valid_json.clone()).is_ok());
            assert!(replay_step_tag_json(StepTag::Script, valid_json).is_err());
        }

        #[test]
        fn render_cause_source_authored_names_field() {
            let p = KeyProvenance::SourceAuthored;
            assert_eq!(
                render_cause("unknown field: lang", p),
                Some("unknown field `lang`".to_string())
            );
            assert_eq!(
                render_cause(
                    "unknown field `lang`, expected one of `language`, `source`",
                    p
                ),
                Some("unknown field `lang`".to_string())
            );
            assert_eq!(
                render_cause("missing field `max_requests`", p),
                Some("missing field `max_requests`".to_string())
            );
            assert_eq!(
                render_cause("missing field: max_requests", p),
                Some("missing field `max_requests`".to_string())
            );
            assert_eq!(
                render_cause("duplicate field `max_requests`", p),
                Some("duplicate field `max_requests`".to_string())
            );
        }

        #[test]
        fn render_cause_substituted_name_free() {
            let p = KeyProvenance::Substituted;
            assert_eq!(
                render_cause("unknown field: lang", p),
                Some("unknown field".to_string())
            );
            assert_eq!(
                render_cause("unknown field `lang`, expected one of `language`", p),
                Some("unknown field".to_string())
            );
            assert_eq!(
                render_cause("missing field `max_requests`", p),
                Some("missing field".to_string())
            );
            assert_eq!(
                render_cause("missing field: max_requests", p),
                Some("missing field".to_string())
            );
            assert_eq!(
                render_cause("duplicate field `max_requests`", p),
                Some("duplicate field".to_string())
            );
        }

        #[test]
        fn render_cause_type_labels_exhaustive() {
            let p = KeyProvenance::SourceAuthored;
            assert_eq!(
                render_cause("invalid type: string \"x\"", p),
                Some("invalid type: string".to_string())
            );
            assert_eq!(
                render_cause("invalid type: integer 42", p),
                Some("invalid type: integer".to_string())
            );
            assert_eq!(
                render_cause("invalid type: floating point `1.5`", p),
                Some("invalid type: floating point number".to_string())
            );
            assert_eq!(
                render_cause("invalid type: boolean `true`", p),
                Some("invalid type: boolean".to_string())
            );
            assert_eq!(
                render_cause("invalid type: map, expected a string", p),
                Some("invalid type: map".to_string())
            );
            assert_eq!(
                render_cause("invalid type: sequence, expected a string", p),
                Some("invalid type: sequence".to_string())
            );
            assert_eq!(
                render_cause("invalid type: char 'x'", p),
                Some("invalid type: char".to_string())
            );
            assert_eq!(
                render_cause("invalid type: unit value, expected string", p),
                Some("invalid type: null".to_string())
            );
            assert_eq!(
                render_cause("invalid type: bytes", p),
                Some("invalid type: bytes".to_string())
            );
            assert_eq!(
                render_cause("invalid type: important", p),
                None,
                "only a boundary-delimited known label matches"
            );
            assert_eq!(render_cause("invalid type: wibble", p), None);
        }

        #[test]
        fn render_cause_strips_values() {
            let p = KeyProvenance::SourceAuthored;
            let inputs = [
                "invalid type: string \"sentinel-str-776\", expected u64",
                "invalid type: integer 4111111111111111, expected a string",
                "unknown field: sentinel-str-776",
                "missing field `4111111111111111`",
                "type mismatch: expected unsigned integer, found string \"sentinel-str-776\"",
            ];
            for input in inputs {
                if let Some(out) = render_cause(input, p) {
                    assert!(!out.contains("sentinel"), "leaked value: {out}");
                    assert!(!out.contains("4111111111111111"), "leaked value: {out}");
                }
            }
            let sub = KeyProvenance::Substituted;
            for input in inputs {
                if let Some(out) = render_cause(input, sub) {
                    assert!(!out.contains("sentinel"), "leaked value: {out}");
                    assert!(!out.contains("4111111111111111"), "leaked value: {out}");
                }
            }
        }

        #[test]
        fn render_cause_rejects_non_identifier_names() {
            let p = KeyProvenance::SourceAuthored;
            assert_eq!(render_cause("unknown field: has space", p), None);
            assert_eq!(render_cause("unknown field: a>b", p), None);
            assert_eq!(render_cause("missing field: a`b", p), None);
            assert_eq!(render_cause("unknown field: 123abc", p), None);
            let long = format!("unknown field: {}", "a".repeat(128));
            assert_eq!(render_cause(&long, p), None);
            // Substituted stays name-free for the same inputs.
            assert_eq!(
                render_cause("unknown field: has space", KeyProvenance::Substituted),
                Some("unknown field".to_string())
            );
        }

        #[test]
        fn render_cause_drops_unrecognized() {
            let p = KeyProvenance::SourceAuthored;
            assert_eq!(
                render_cause(
                    "data did not match any variant of untagged enum RouteDslStep",
                    p
                ),
                None
            );
            assert_eq!(render_cause("some free-form serde prose", p), None);
            assert_eq!(render_cause("", p), None);
            assert_eq!(
                render_cause("unknown field `lang` plus trailing garbage", p),
                None
            );
            assert_eq!(render_cause("invalid type: unknown-label 42", p), None);
        }

        #[test]
        fn render_cause_noyalib_forms() {
            let p = KeyProvenance::SourceAuthored;
            let empty: serde_yml::Value = serde_yml::from_str("throttle: {}\n").unwrap();
            let err = replay_step_tag(StepTag::Throttle, empty).unwrap_err();
            let raw = err.to_string();
            assert!(
                raw.contains("missing field: max_requests"),
                "real noyalib error pinned, got: {raw}"
            );
            assert_eq!(
                render_cause(&raw, p),
                Some("missing field `max_requests`".to_string())
            );
            assert_eq!(
                render_cause(&raw, KeyProvenance::Substituted),
                Some("missing field".to_string())
            );

            assert_eq!(
                render_cause("missing field `max_requests`", p),
                Some("missing field `max_requests`".to_string())
            );

            let mismatch = "type mismatch: expected unsigned integer, found string";
            assert_eq!(
                render_cause(mismatch, p),
                Some("invalid type: string, expected integer".to_string())
            );
            let bad_found = "type mismatch: expected unsigned integer, found wibble";
            assert_eq!(render_cause(bad_found, p), None);
            let bad_expected = "type mismatch: expected wibble, found string";
            assert_eq!(render_cause(bad_expected, p), None);
        }

        #[test]
        fn render_cause_noyalib_type_labels() {
            let p = KeyProvenance::SourceAuthored;
            assert_eq!(
                render_cause("invalid type: mapping, expected a string", p),
                Some("invalid type: map".to_string())
            );
            assert_eq!(
                render_cause("invalid type: unsigned integer 42", p),
                Some("invalid type: integer".to_string())
            );
            assert_eq!(
                render_cause("invalid type: float 1.5", p),
                Some("invalid type: floating point number".to_string())
            );
            assert_eq!(
                render_cause("invalid type: signed integer (i64)", p),
                Some("invalid type: integer".to_string())
            );
            assert_eq!(
                render_cause("invalid type: int", p),
                Some("invalid type: integer".to_string())
            );
            assert_eq!(
                render_cause("invalid type: bool", p),
                Some("invalid type: boolean".to_string())
            );
            assert_eq!(
                render_cause("invalid type: boolean `false`", p),
                Some("invalid type: boolean".to_string())
            );
            assert_eq!(
                render_cause("invalid type: null", p),
                Some("invalid type: null".to_string())
            );
            assert_eq!(
                render_cause("invalid type: char", p),
                Some("invalid type: char".to_string())
            );
            assert_eq!(
                render_cause("invalid type: enum", p),
                Some("invalid type: enum".to_string())
            );
            assert_eq!(
                render_cause("invalid type: identifier", p),
                Some("invalid type: identifier".to_string())
            );
            assert_eq!(
                render_cause("invalid type: variant name", p),
                Some("invalid type: variant name".to_string())
            );
            assert_eq!(
                render_cause("invalid type: bytes", p),
                Some("invalid type: bytes".to_string())
            );
            assert_eq!(render_cause("invalid type: mystery", p), None);
        }

        #[test]
        fn render_cause_throttle_missing_field_pin() {
            let empty: serde_yml::Value = serde_yml::from_str("throttle: {}\n").unwrap();
            let raw = replay_step_tag(StepTag::Throttle, empty)
                .unwrap_err()
                .to_string();
            assert!(raw.contains("missing field: max_requests"), "got: {raw}");
            assert_eq!(
                render_cause(&raw, KeyProvenance::SourceAuthored),
                Some("missing field `max_requests`".to_string())
            );
            assert_eq!(
                render_cause(&raw, KeyProvenance::Substituted),
                Some("missing field".to_string())
            );
        }

        fn verdict_at(entries: &[(String, PositionVerdict)], path: &str) -> PositionVerdict {
            entries
                .iter()
                .find(|(candidate, _)| candidate == path)
                .map(|(_, verdict)| verdict.clone())
                .unwrap_or_else(|| {
                    panic!(
                        "missing path {path}; have {:?}",
                        entries.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>()
                    )
                })
        }

        #[test]
        fn inventory_paths_count_19_and_match_design() {
            let expected = [
                "routes[].steps",
                "routes[].error_handler.on_exceptions[].steps",
                "routes[].circuit_breaker.fallback",
                "rest[].operations[].steps",
                "routes[].steps[].loop.steps",
                "routes[].steps[].filter.steps",
                "routes[].steps[].choice.when[].steps",
                "routes[].steps[].aggregate.completion_predicate.steps",
                "routes[].steps[].choice.otherwise[]",
                "routes[].steps[].do_try.steps",
                "routes[].steps[].do_try.catch[].steps",
                "routes[].steps[].do_try.finally.steps",
                "routes[].steps[].split.steps",
                "routes[].steps[].multicast.steps",
                "routes[].steps[].transacted.steps",
                "routes[].steps[].idempotent_consumer.steps",
                "routes[].steps[].cache.on_miss",
                "routes[].steps[].throttle.steps",
                "routes[].steps[].load_balance.steps",
            ];
            assert_eq!(expected.len(), 19);
            assert_eq!(POSITION_INVENTORY, &expected);
        }

        #[test]
        fn classifier_verdicts() {
            let fail_doc =
                r#"{"routes":[{"id":"r","from":"direct:a","steps":[{"script":{"lang":"rhai"}}]}]}"#;
            let entries = classify_step_positions(fail_doc, InputFormat::Json);
            match verdict_at(&entries, "routes[0].steps[0]") {
                PositionVerdict::RenderableFail(tag, raw) => {
                    assert_eq!(tag, StepTag::Script);
                    assert!(raw.contains("unknown field"), "raw: {raw}");
                }
                other => panic!("expected RenderableFail, got {other:?}"),
            }

            let pass_doc =
                r#"{"routes":[{"id":"r","from":"direct:a","steps":[{"to":"direct:a"}]}]}"#;
            assert_eq!(
                verdict_at(
                    &classify_step_positions(pass_doc, InputFormat::Json),
                    "routes[0].steps[0]"
                ),
                PositionVerdict::RenderablePass
            );

            let unverifiable_cases = [
                // scalar step
                r#"{"routes":[{"id":"r","from":"direct:a","steps":[42]}]}"#,
                // unknown-key step
                r#"{"routes":[{"id":"r","from":"direct:a","steps":[{"step_typo":{"x":1}}]}]}"#,
                // two-table-key step
                r#"{"routes":[{"id":"r","from":"direct:a","steps":[{"to":"direct:a","script":{}}]}]}"#,
                // skip-arm-only key step
                r#"{"routes":[{"id":"r","from":"direct:a","steps":[{"consumes":"application/json"}]}]}"#,
                // positional-sequence step
                r#"{"routes":[{"id":"r","from":"direct:a","steps":[["direct:a"]]}]}"#,
            ];
            for doc in unverifiable_cases {
                assert_eq!(
                    verdict_at(
                        &classify_step_positions(doc, InputFormat::Json),
                        "routes[0].steps[0]"
                    ),
                    PositionVerdict::Unverifiable,
                    "doc: {doc}"
                );
            }
        }

        #[test]
        fn duplicate_scan_fail_closed_and_decoded() {
            let yaml_dup_steps = "routes:\n  - id: r\n    from: direct:a\n    steps:\n      - to: direct:b\n    steps:\n      - to: direct:c\n";
            assert!(
                scan_raw_document(yaml_dup_steps, InputFormat::Yaml).lossy,
                "duplicate YAML mapping key is lossy"
            );
            assert!(
                scan_raw_document(r#"{"routes":[{"id":"a","id":"b"}]}"#, InputFormat::Json).lossy,
                "duplicate JSON key is lossy"
            );
            assert!(
                scan_raw_document(
                    r#"{"routes":[{"id":"a","\u0069d":"b"}]}"#,
                    InputFormat::Json
                )
                .lossy,
                "decoded-key JSON duplicate is lossy"
            );
            let yaml_decoded_dup = "routes:\n  - id: a\n    \"\\u0069d\": b\n";
            assert!(
                scan_raw_document(yaml_decoded_dup, InputFormat::Yaml).lossy,
                "decoded-key YAML duplicate is lossy"
            );

            let anchor = "routes:\n  - id: &id r\n    from: direct:a\n";
            assert!(
                scan_raw_document(anchor, InputFormat::Yaml).lossy,
                "YAML anchor is lossy"
            );
            let alias = "routes:\n  - id: r\n    from: *base\n";
            assert!(
                scan_raw_document(alias, InputFormat::Yaml).lossy,
                "YAML alias is lossy"
            );
            let merge = "routes:\n  - id: r\n    from: direct:a\n    <<: {sequential: false}\n";
            assert!(
                scan_raw_document(merge, InputFormat::Yaml).lossy,
                "YAML merge key is lossy"
            );
            let explicit_tag = "routes:\n  - id: !!str r\n    from: direct:a\n";
            assert!(
                scan_raw_document(explicit_tag, InputFormat::Yaml).lossy,
                "explicit tag is lossy"
            );

            let depth = SCAN_MAX_DEPTH + 2;
            let deep_json = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
            assert!(
                scan_raw_document(&deep_json, InputFormat::Json).lossy,
                "exhausted JSON depth budget is lossy"
            );
            let mut deep_yaml = String::new();
            for i in 0..(SCAN_MAX_DEPTH + 2) {
                deep_yaml.push_str(&"  ".repeat(i));
                deep_yaml.push_str("k:\n");
            }
            assert!(
                scan_raw_document(&deep_yaml, InputFormat::Yaml).lossy,
                "exhausted YAML depth budget is lossy"
            );

            // A root mapping followed by a dedented-below-root significant
            // line must not be silently treated as fully consumed.
            let trailing_dedent = "  routes: []\nx: 1\n";
            assert!(
                scan_raw_document(trailing_dedent, InputFormat::Yaml).lossy,
                "unconsumed dedented significant line is lossy"
            );

            let clean_yaml =
                "routes:\n  - id: r\n    from: direct:a\n    steps:\n      - to: direct:b\n";
            assert!(!scan_raw_document(clean_yaml, InputFormat::Yaml).lossy);
            let clean_json =
                r#"{"routes":[{"id":"r","from":"direct:a","steps":[{"to":"direct:b"}]}]}"#;
            assert!(!scan_raw_document(clean_json, InputFormat::Json).lossy);
        }

        #[test]
        fn splice_spans_exact_yaml_and_json() {
            let yaml = "routes:\n  - id: r1\n    from: direct:a\n    steps:\n      - to: direct:a\n      - script:\n          lang: rhai\n  - id: r2\n    from: direct:b\n    steps:\n      - to: direct:x\n";
            let scan = scan_raw_document(yaml, InputFormat::Yaml);
            assert!(!scan.lossy, "fixture must scan cleanly");
            assert_eq!(scan.spans.len(), 3);
            let pairs: Vec<(usize, usize)> = scan
                .spans
                .iter()
                .map(|(route_idx, step_idx, _)| (*route_idx, *step_idx))
                .collect();
            assert_eq!(pairs, vec![(0, 0), (0, 1), (1, 0)]);
            assert_eq!(scan.spans[0].2, 57..69);
            assert_eq!(scan.spans[1].2, 78..106);
            assert_eq!(scan.spans[2].2, 156..168);
            assert_eq!(&yaml[57..69], "to: direct:a");
            assert_eq!(&yaml[78..106], "script:\n          lang: rhai");
            assert_eq!(&yaml[156..168], "to: direct:x");
            let candidate = scan.spans[1].2.clone();
            let spliced = format!(
                "{}{}{}",
                &yaml[..candidate.start],
                "{ \"to\": \"direct:x\" }",
                &yaml[candidate.end..]
            );
            assert!(
                serde_yml::from_str::<RouteDslRoutes>(&spliced).is_ok(),
                "spliced YAML must replay natively: {spliced}"
            );

            let json = r#"{"routes":[{"id":"r1","from":"direct:a","steps":[{"to":"direct:a"},{"script":{"lang":"rhai"}}]},{"id":"r2","from":"direct:b","steps":[{"to":"direct:x"}]}]}"#;
            let scan = scan_raw_document(json, InputFormat::Json);
            assert!(!scan.lossy, "fixture must scan cleanly");
            assert_eq!(scan.spans.len(), 3);
            let pairs: Vec<(usize, usize)> = scan
                .spans
                .iter()
                .map(|(route_idx, step_idx, _)| (*route_idx, *step_idx))
                .collect();
            assert_eq!(pairs, vec![(0, 0), (0, 1), (1, 0)]);
            assert_eq!(scan.spans[0].2, 49..66);
            assert_eq!(scan.spans[1].2, 67..93);
            assert_eq!(scan.spans[2].2, 134..151);
            assert_eq!(&json[49..66], r#"{"to":"direct:a"}"#);
            assert_eq!(&json[67..93], r#"{"script":{"lang":"rhai"}}"#);
            assert_eq!(&json[134..151], r#"{"to":"direct:x"}"#);
            let candidate = scan.spans[1].2.clone();
            let spliced = format!(
                "{}{}{}",
                &json[..candidate.start],
                "{\"to\":\"direct:x\"}",
                &json[candidate.end..]
            );
            assert!(
                serde_json::from_str::<RouteDslRoutes>(&spliced).is_ok(),
                "spliced JSON must replay natively: {spliced}"
            );
        }

        #[test]
        fn flow_yaml_passthrough() {
            let original = "YAML parse error: routes[0].steps: data did not match any variant of untagged enum RouteDslStep at line 4 column 7";
            let flow_steps =
                "routes:\n  - id: r\n    from: direct:a\n    steps: [{script: {lang: rhai}}]\n";
            let scan = scan_raw_document(flow_steps, InputFormat::Yaml);
            assert!(!scan.lossy);
            assert!(scan.spans.is_empty(), "flow steps record no span");
            assert_eq!(
                augment_untagged_error(
                    flow_steps,
                    original,
                    InputFormat::Yaml,
                    KeyProvenance::SourceAuthored
                ),
                original
            );

            let flow_step_node = "routes:\n  - id: r\n    from: direct:a\n    steps:\n      - {script: {lang: rhai}}\n";
            let scan = scan_raw_document(flow_step_node, InputFormat::Yaml);
            assert!(!scan.lossy);
            assert!(scan.spans.is_empty(), "flow step node records no span");
            assert_eq!(
                augment_untagged_error(
                    flow_step_node,
                    original,
                    InputFormat::Yaml,
                    KeyProvenance::SourceAuthored
                ),
                original
            );

            let flow_candidate = "routes:\n  - id: r\n    from: direct:a\n    steps:\n      - {to: \"direct:a\", set_body: 1}\n";
            let scan = scan_raw_document(flow_candidate, InputFormat::Yaml);
            assert!(scan.spans.is_empty());
            assert_eq!(
                augment_untagged_error(
                    flow_candidate,
                    original,
                    InputFormat::Yaml,
                    KeyProvenance::SourceAuthored
                ),
                original
            );
        }

        #[test]
        fn candidate_with_nested_steps_blocked() {
            let doc = "routes:\n  - id: r\n    from: direct:a\n    steps:\n      - filter:\n          bogus: true\n          steps:\n            - to: direct:inner\n";
            let original = "YAML parse error: routes[0].steps: data did not match any variant of untagged enum RouteDslStep at line 6 column 7";
            assert!(
                attribute_step_error(doc, InputFormat::Yaml).is_none(),
                "candidate with nested steps is blocked"
            );
            let out = augment_untagged_error(
                doc,
                original,
                InputFormat::Yaml,
                KeyProvenance::SourceAuthored,
            );
            assert_eq!(out, original);
        }

        #[test]
        fn all_pass_replay_blocks() {
            let doc = "routes:\n  - id: r\n    from: direct:a\n    sequential: \"not-a-bool\"\n    steps:\n      - to: direct:x\n";
            let original = "YAML parse error: routes[0].sequential: invalid type: string \"not-a-bool\", expected a boolean at line 4 column 17";
            let entries = classify_step_positions(doc, InputFormat::Yaml);
            assert_eq!(
                verdict_at(&entries, "routes[0].steps[0]"),
                PositionVerdict::RenderablePass
            );
            assert!(
                attribute_step_error(doc, InputFormat::Yaml).is_none(),
                "all-pass walk without a candidate is blocked"
            );
            assert_eq!(
                augment_untagged_error(
                    doc,
                    original,
                    InputFormat::Yaml,
                    KeyProvenance::SourceAuthored
                ),
                original
            );
        }

        #[test]
        fn unverifiable_container_blocks() {
            let doc = r#"{"routes":[["direct:a"],{"id":"r2","from":"direct:b","steps":[{"script":{"lang":"rhai"}}]}]}"#;
            let original = "JSON parse error: data did not match any variant of untagged enum RouteDslStep at line 1 column 90";
            let entries = classify_step_positions(doc, InputFormat::Json);
            assert_eq!(
                verdict_at(&entries, "routes[0]"),
                PositionVerdict::Unverifiable
            );
            match verdict_at(&entries, "routes[1].steps[0]") {
                PositionVerdict::RenderableFail(StepTag::Script, _) => {}
                other => panic!("expected RenderableFail(Script), got {other:?}"),
            }
            assert!(
                attribute_step_error(doc, InputFormat::Json).is_none(),
                "unverifiable positional route blocks attribution"
            );
            assert_eq!(
                augment_untagged_error(
                    doc,
                    original,
                    InputFormat::Json,
                    KeyProvenance::SourceAuthored
                ),
                original
            );
        }

        #[test]
        fn spliced_replay_gates_suffix() {
            let doc = "routes:\n  - id: r1\n    from: direct:a\n    steps:\n      - script:\n          lang: rhai\n  - id: r2\n    from: direct:b\n    steps:\n      - to: direct:x\n";
            let (tag, raw) = attribute_step_error(doc, InputFormat::Yaml)
                .expect("attribution succeeds when the spliced replay parses");
            assert_eq!(tag, StepTag::Script);
            assert!(raw.contains("unknown field"), "raw: {raw}");
            let original = "YAML parse error: routes[0].steps: data did not match any variant of untagged enum RouteDslStep at line 6 column 9";
            assert_eq!(
                augment_untagged_error(
                    doc,
                    original,
                    InputFormat::Yaml,
                    KeyProvenance::SourceAuthored
                ),
                format!("{original} — step key `script` rejected: unknown field `lang`")
            );

            let doc_unknown = "routes:\n  - id: r1\n    from: direct:a\n    steps:\n      - script:\n          lang: rhai\n  - id: r2\n    from: direct:b\n    bogus: true\n    steps:\n      - to: direct:x\n";
            assert!(
                attribute_step_error(doc_unknown, InputFormat::Yaml).is_none(),
                "spliced replay fails on a route-level unknown field"
            );
            assert_eq!(
                augment_untagged_error(
                    doc_unknown,
                    original,
                    InputFormat::Yaml,
                    KeyProvenance::SourceAuthored
                ),
                original
            );
        }

        #[test]
        fn augment_returns_original_when_no_cause() {
            let doc = "routes:\n  - id: r\n    from: direct:a\n    steps: []\n";
            let original = "YAML parse error: routes[0].steps: data did not match any variant of untagged enum RouteDslStep at line 4 column 5";
            let out = augment_untagged_error(
                doc,
                original,
                InputFormat::Yaml,
                KeyProvenance::SourceAuthored,
            );
            assert_eq!(out, original);
        }

        #[test]
        fn augment_never_appends_a_second_suffix() {
            let marker = STEP_DIAGNOSTIC_SUFFIX_MARKER;
            // YAML choke point: augment_untagged_error returns an already
            // augmented message byte-identical.
            let yaml_doc = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - script:\n          lang: rhai\n";
            let yaml_original = "YAML parse error: routes[0].steps: data did not match any variant of untagged enum RouteDslStep at line 5 column 7";
            let once_yaml = augment_untagged_error(
                yaml_doc,
                yaml_original,
                InputFormat::Yaml,
                KeyProvenance::SourceAuthored,
            );
            assert_eq!(once_yaml.matches(marker).count(), 1);
            let twice_yaml = augment_untagged_error(
                yaml_doc,
                &once_yaml,
                InputFormat::Yaml,
                KeyProvenance::SourceAuthored,
            );
            assert_eq!(twice_yaml, once_yaml);
            assert_eq!(twice_yaml.matches(marker).count(), 1);

            // JSON adapter guard: a re-entered augmented error is returned
            // unchanged (the guard itself refuses before attribution).
            let json_doc = r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"script":{"lang":"rhai"}}]}]}"#;
            let json_original = "JSON DSL error: JSON parse error: data did not match any variant of untagged enum RouteDslStep at line 1 column 80";
            let once_json = augment_json_parse_error(
                CamelError::RouteError(json_original.to_string()),
                json_doc,
                KeyProvenance::SourceAuthored,
            );
            let once_msg = match &once_json {
                CamelError::RouteError(message) => message.clone(),
                _ => panic!("expected RouteError after first augmentation"),
            };
            assert_eq!(once_msg.matches(marker).count(), 1);
            assert!(!is_parser_owned_json_untagged_step_error(&once_msg));
            let twice_json =
                augment_json_parse_error(once_json, json_doc, KeyProvenance::SourceAuthored);
            let CamelError::RouteError(twice_msg) = twice_json else {
                panic!("expected RouteError after second augmentation");
            };
            assert_eq!(twice_msg, once_msg);
            assert_eq!(twice_msg.matches(marker).count(), 1);
        }
    }
}
