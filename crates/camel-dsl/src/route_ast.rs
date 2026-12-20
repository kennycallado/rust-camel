// serde_yml migrated to noyalib (compat-serde-yaml shim) — closes RUSTSEC-2025-0068.
// Module alias preserves call-site paths byte-for-byte.
use noyalib::compat::serde_yaml as serde_yml;

use std::collections::BTreeMap;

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
