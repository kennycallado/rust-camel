//! Declarative mock test document: model, parsing, and validation.
//!
//! A `*.test.yaml` sidecar declares one executable test: a route source
//! (`routeFiles` or `routeFilesFromRoot` reference OR inline `routes`,
//! exactly one), optional `direct:` inputs (each optionally carrying an
//! `expectReply` block that asserts against the producer's reply
//! exchange), non-empty `expects` keyed by `mock:` URIs (relaxed to
//! optional when at least one input declares `expectReply` or the document
//! declares an optional `expectFailure` failure expectation), an optional
//! `settle` (`0 < settle <= 5s`; settle timeout in completion mode,
//! quiet-window override in stability mode), an optional `intercepts`
//! block (real endpoint URIs mapped to mock endpoints), and an optional
//! `beans` block (declarative stub beans). Unknown fields are
//! rejected (`deny_unknown_fields`); input bodies are restricted to string,
//! object, and array forms — null, boolean, and number scalars are document
//! errors.
//!
//! Spec: openspec/changes/mock-declarative-testkit (design D1).

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::time::Duration;

use camel_api::Body;
use camel_component_mock::BodyMatcher;
use camel_component_mock::HeaderMatcher;
use camel_core::intercept::{InterceptAction, InterceptRule, InterceptRules};
use noyalib::compat::serde_yaml;
use regex::Regex;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer};

/// Expects keys are `mock:` URIs; validation strips the scheme so downstream
/// code addresses mock endpoints by bare name (`mock:result` -> `result`).
const MOCK_SCHEME_PREFIX: &str = "mock:";
/// Inputs deliver synchronously through `direct:` endpoints only (v1).
const DIRECT_SCHEME_PREFIX: &str = "direct:";
/// Sentinel prefix the body deserializer embeds in serde errors; the token
/// after it is the compact JSON rendering of the rejected scalar.
const BODY_SCALAR_SENTINEL: &str = "unsupported body scalar: ";
/// Sentinel prefix the matcher deserializers embed in serde errors; the text
/// after it is the rendered [`TestDocError::InvalidMatcher`] message (any
/// trailing serde location suffix is stripped during classification).
const MATCHER_SENTINEL: &str = "invalid matcher: ";
/// Sentinel prefix the `expectFailure` deserializer embeds for structural
/// errors (non-mapping payload, unknown keys, null `message`); the text after
/// it is the rendered [`TestDocError::InvalidExpectFailure`] message (any
/// trailing serde location suffix is stripped during classification).
const EXPECT_FAILURE_SENTINEL: &str = "invalid expectFailure: ";
/// Upper bound for `settle` (timeout in completion mode, quiet-window override in stability mode).
const SETTLE_MAX: Duration = Duration::from_secs(5);
/// Registry kinds `repositories:` accepts; displayed order in error messages.
pub(crate) const SUPPORTED_REGISTRY_KINDS: [&str; 3] = ["cache", "idempotent", "claimCheck"];

/// Parsed `*.test.yaml` document. `expects` keys are normalized to bare mock
/// endpoint names during [`parse_test_document`] validation.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TestDocument {
    /// Route files to load, relative to the document's directory.
    pub route_files: Option<Vec<String>>,
    /// Route files to load, resolved against the nearest ancestor
    /// `Camel.toml` directory (the project root).
    pub route_files_from_root: Option<Vec<String>>,
    /// Inline route definitions (same schema as route files).
    pub routes: Option<serde_yaml::Value>,
    /// Optional inputs; omitted means the routes must self-start (timer).
    #[serde(default)]
    pub inputs: Vec<TestInput>,
    /// Mandatory expectations, keyed by `mock:` URI before normalization.
    #[serde(default)]
    pub expects: BTreeMap<String, ExpectSet>,
    /// Optional arrival-order assertion: `mock:` refs in expected
    /// arrival order, normalized to bare endpoint names during
    /// [`parse_test_document`] validation (duplicates allowed).
    pub sequence: Option<Vec<String>>,
    /// Optional failure expectation assertion: the run must end in an
    /// eligible route failure surfaced through `direct:` input delivery.
    /// Declared as an empty mapping (match any eligible failure) or a
    /// mapping with an optional `message` matcher. Mutually exclusive with
    /// `expects`, `sequence`, and input `expectReply`; the verdict is
    /// decided at delivery time.
    #[serde(default, deserialize_with = "deserialize_expect_failure")]
    pub expect_failure: Option<ExpectFailureDoc>,
    /// Raw `settle` string (humantime format, e.g. `"500ms"`).
    pub settle: Option<String>,
    /// Parsed settle window, populated during validation.
    #[serde(skip)]
    pub settle_parsed: Option<Duration>,
    /// Declarative intercept map keyed by source URI.
    pub intercepts: Option<BTreeMap<String, InterceptActionDoc>>,
    /// Parsed intercept rules, populated during validation.
    #[serde(skip)]
    intercept_rules_parsed: Option<InterceptRules>,
    /// Declarative stub beans keyed by bean name.
    pub beans: Option<BTreeMap<String, BeanDeclDoc>>,
    /// Declarative repository stubs keyed by registry kind.
    pub repositories: Option<RepositoriesDoc>,
    /// Fixture values consulted by every unit-tier interpolation seam
    /// (route files, inline routes, identifier fields) before inline
    /// `${env:NAME:-default}` defaults; never the ambient environment;
    /// values are never themselves interpolated.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

impl TestDocument {
    /// Parsed `settle` window, if the document declares a valid one.
    pub fn settle_duration(&self) -> Option<Duration> {
        self.settle_parsed
    }

    /// Parsed intercept rules, if the document declares any.
    pub fn intercept_rules(&self) -> Option<InterceptRules> {
        self.intercept_rules_parsed.clone()
    }

    /// Declared stub beans, if the document declares any. Validation ran
    /// eagerly in [`parse_test_document`], so the accessor is infallible.
    pub fn bean_decls(&self) -> Option<&BTreeMap<String, BeanDeclDoc>> {
        self.beans.as_ref()
    }

    /// Declared repository stubs, if the document declares any. Validation
    /// ran eagerly in [`parse_test_document`], so the accessor is infallible.
    pub fn repository_stubs(&self) -> Option<&RepositoriesDoc> {
        self.repositories.as_ref()
    }
}

/// Declarative stub bean: a built-in in-process processor registered before
/// routes load. `methods` omitted means the stub accepts every method the
/// routes invoke on it (resolved by the runner); `config` is kind-specific.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BeanDeclDoc {
    /// Stub behavior kind.
    pub kind: BeanKindDoc,
    /// Explicit method allowlist; omitted means wildcard.
    pub methods: Option<Vec<String>>,
    /// Kind-specific configuration (`setBody` requires `body`; `fail`
    /// accepts only `message`; `echo` accepts none).
    pub config: Option<BTreeMap<String, String>>,
}

/// Supported stub bean kinds.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum BeanKindDoc {
    /// Pass the exchange through untouched.
    Echo,
    /// Replace the input body with the configured `body` string.
    SetBody,
    /// Fail with the configured `message` (or `fail bean <name>`).
    Fail,
}

/// Declarative repository stubs: three optional maps — `cache`,
/// `idempotent`, `claimCheck` — each mapping a repository name to the stub
/// target. The only valid target in v1 is the literal `memory`; anything
/// else is a document error (validated in [`parse_test_document`]).
///
/// Unknown registry kinds are collected into `extra` via
/// `#[serde(flatten)]` instead of being rejected by `deny_unknown_fields`:
/// the noyalib serde_yaml shim's `unknown_field` error discards serde's
/// `_expected` list, so a `deny_unknown_fields` message cannot name the
/// supported kinds. Validation rejects a non-empty `extra` with a message
/// that lists them.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RepositoriesDoc {
    /// Cache repository stubs keyed by repository name.
    pub cache: Option<BTreeMap<String, String>>,
    /// Idempotent repository stubs keyed by repository name.
    pub idempotent: Option<BTreeMap<String, String>>,
    /// Claim-check repository stubs keyed by repository name.
    pub claim_check: Option<BTreeMap<String, String>>,
    /// Unknown registry kinds, captured rather than rejected by serde.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

impl RepositoriesDoc {
    /// Label/name pairs for every declared repository stub, in registry-kind
    /// order (`cache` → `idempotent` → `claimCheck`), then map iteration
    /// order. Single source of truth for registry label strings and warning
    /// formatting; validation order in [`validate_repositories`] follows the
    /// same [`SUPPORTED_REGISTRY_KINDS`] sequence.
    pub(crate) fn stub_pairs(&self) -> Vec<(&'static str, &str)> {
        let mut out = Vec::new();
        if let Some(cache) = &self.cache {
            for name in cache.keys() {
                out.push((SUPPORTED_REGISTRY_KINDS[0], name.as_str()));
            }
        }
        if let Some(idempotent) = &self.idempotent {
            for name in idempotent.keys() {
                out.push((SUPPORTED_REGISTRY_KINDS[1], name.as_str()));
            }
        }
        if let Some(claim_check) = &self.claim_check {
            for name in claim_check.keys() {
                out.push((SUPPORTED_REGISTRY_KINDS[2], name.as_str()));
            }
        }
        out
    }
}

/// Declarative intercept action: exactly one of `skipTo` / `divertCopyTo`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InterceptActionDoc {
    /// Skip the original send and redirect to the target `mock:` URI.
    pub skip_to: Option<String>,
    /// Copy the exchange to the target `mock:` URI while the real send continues.
    pub divert_copy_to: Option<String>,
}

impl InterceptActionDoc {
    /// Converts to the core intercept action by key presence.
    ///
    /// [`parse_test_document`] admits exactly one of `skipTo` /
    /// `divertCopyTo` and rejects `both`/`neither` with
    /// [`TestDocError::InterceptActionKeys`], so parsed documents only
    /// exercise the first two arms; the mapping stays total (skipTo
    /// wins; neither degrades to an empty target) with no panic and no
    /// log.
    pub(crate) fn to_core_action(&self) -> InterceptAction {
        match (&self.skip_to, &self.divert_copy_to) {
            (Some(uri), _) => InterceptAction::SkipTo { uri: uri.clone() },
            (None, Some(uri)) => InterceptAction::DivertCopyTo { uri: uri.clone() },
            (None, None) => InterceptAction::DivertCopyTo { uri: String::new() },
        }
    }
}

/// Expected reply assertion for one input delivery: matcher-based against the
/// reply exchange the `direct:` producer returns. At least one of `body` /
/// `headers` must be present (validated in [`parse_test_document`]).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ExpectReply {
    /// Reply body under the dual grammar: bare scalars, arrays, and
    /// non-matcher objects are literal `equals`; a single-recognized-key
    /// object is that matcher.
    #[serde(default, deserialize_with = "deserialize_reply_body")]
    pub body: Option<BodyMatcher>,
    /// Expected reply headers (dual grammar: literal JSON values stay
    /// `equals`; a sole-key `equals`/`regex`/`exists` map is that matcher).
    #[serde(default, deserialize_with = "deserialize_reply_headers")]
    pub headers: Option<HashMap<String, HeaderMatcher>>,
}

/// Failure expectation assertion for one unit-tier document: the run must
/// end in an eligible route failure surfaced through `direct:` input
/// delivery. Declared as an empty mapping (match any eligible failure) or a
/// mapping with an optional `message` matcher under the strict body-entry
/// grammar; the verdict is decided at delivery time.
#[derive(Debug)]
pub struct ExpectFailureDoc {
    /// Expected rendered route-failure text; absent matches any eligible
    /// failure.
    pub message: Option<BodyMatcher>,
}

/// One input delivery to a `direct:` endpoint.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TestInput {
    /// Target endpoint URI; must start with `direct:`.
    pub to: String,
    /// Body restricted to string (`Text`) or object/array (`Json`) forms.
    #[serde(default, deserialize_with = "deserialize_option_input_body")]
    pub body: Option<InputBody>,
    /// Optional headers attached to the input message.
    pub headers: Option<HashMap<String, serde_json::Value>>,
    /// Optional reply assertion checked against the exchange the producer
    /// returns; absent means the reply is captured but not asserted.
    pub expect_reply: Option<ExpectReply>,
}

/// Accepted input body forms. Construction only via the deserializer match —
/// null/boolean/number scalars are rejected there with the sentinel error.
#[derive(Debug)]
pub enum InputBody {
    /// YAML string body.
    Text(String),
    /// YAML object or array body, carried as JSON.
    Json(serde_json::Value),
}

/// Expectations for one mock endpoint.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ExpectSet {
    /// Exact received count; mutually exclusive with `minCount` and
    /// `maxCount`.
    pub count: Option<usize>,
    /// Minimum received count; mutually exclusive with `count`. Paired with
    /// `maxCount` it forms an inclusive range.
    pub min_count: Option<usize>,
    /// Maximum received count; mutually exclusive with `count`. Paired with
    /// `minCount` it forms an inclusive range.
    pub max_count: Option<usize>,
    /// Ordered expected bodies under the strict matcher grammar (bare
    /// strings are exact `equals`).
    #[serde(default, deserialize_with = "deserialize_bodies")]
    pub bodies: Option<Vec<BodyMatcher>>,
    /// Expected headers under the dual grammar (literal values stay
    /// `equals`; a sole-key `equals`/`regex`/`exists` map is that matcher).
    #[serde(default, deserialize_with = "deserialize_expect_headers")]
    pub headers: Option<HashMap<String, HeaderMatcher>>,
}

/// Maps a deserialized JSON value to [`InputBody`], rejecting scalars with a
/// message whose `unsupported body scalar: ` prefix is the classification
/// protocol used by [`parse_test_document`].
fn input_body_from_value(value: serde_json::Value) -> Result<Option<InputBody>, String> {
    match &value {
        serde_json::Value::String(s) => Ok(Some(InputBody::Text(s.clone()))),
        serde_json::Value::Object(_) | serde_json::Value::Array(_) => {
            Ok(Some(InputBody::Json(value)))
        }
        scalar => Err(format!("{BODY_SCALAR_SENTINEL}{scalar}")),
    }
}

/// Field-level deserializer for `expectFailure`. Deserializes a plain
/// `serde_json::Value` (NOT `Option<Value>`): a missing field never reaches
/// this helper (`#[serde(default)]` supplies `None`), while an explicit
/// `expectFailure: null` arrives as `Value::Null` and is rejected. The
/// payload must be a mapping whose only accepted key is `message`; `message`
/// uses the strict body-entry grammar and an explicit null is rejected.
/// Structural errors carry [`EXPECT_FAILURE_SENTINEL`] so
/// [`classify_yaml_error`] reconstructs [`TestDocError::InvalidExpectFailure`];
/// `message` grammar errors carry [`MATCHER_SENTINEL`] and reconstruct
/// [`TestDocError::InvalidMatcher`].
fn deserialize_expect_failure<'de, D>(deserializer: D) -> Result<Option<ExpectFailureDoc>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    let serde_json::Value::Object(map) = value else {
        return Err(D::Error::custom(format!(
            "{EXPECT_FAILURE_SENTINEL}must be an empty mapping or an object with an optional \
             `message` field"
        )));
    };
    let unknown = map
        .keys()
        .filter(|key| key.as_str() != "message")
        .map(|key| format!("`{key}`"))
        .collect::<Vec<_>>();
    if !unknown.is_empty() {
        return Err(D::Error::custom(format!(
            "{EXPECT_FAILURE_SENTINEL}unknown key(s) {}; expected `message`",
            unknown.join(", ")
        )));
    }
    let message = match map.get("message") {
        None => None,
        Some(serde_json::Value::Null) => {
            return Err(D::Error::custom(format!(
                "{EXPECT_FAILURE_SENTINEL}`message` takes a matcher; null is not a matcher"
            )));
        }
        Some(raw) => Some(
            parse_body_entry(raw, "expectFailure.message")
                .map_err(|e| D::Error::custom(format!("{MATCHER_SENTINEL}{e}")))?,
        ),
    };
    Ok(Some(ExpectFailureDoc { message }))
}

/// Field-level deserializer for the optional `body` field. Deserializes a
/// plain `serde_json::Value` (NOT `Option<Value>`): a missing field never
/// reaches this helper (`#[serde(default)]` supplies `None`), while an
/// explicit `body: null` arrives as `Value::Null` and is rejected — serde's
/// default `Option` handling would otherwise treat explicit null identically
/// to a missing field.
fn deserialize_option_input_body<'de, D>(deserializer: D) -> Result<Option<InputBody>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    input_body_from_value(value).map_err(D::Error::custom)
}

// ---------------------------------------------------------------------------
// Matcher grammar (mock-matchers Task 2.1)
// ---------------------------------------------------------------------------

/// Recognized body matcher keys.
fn is_body_matcher_key(key: &str) -> bool {
    matches!(
        key,
        "equals"
            | "regex"
            | "contains"
            | "startsWith"
            | "endsWith"
            | "exists"
            | "jsonSubset"
            | "jsonSchema"
    )
}

// Base directory the in-flight parse resolves `jsonSchema` paths against.
// Set at the start of [`parse_test_document_at`] and cleared by a Drop guard
// (panic-safe: a panic inside `from_str` cannot leave a stale base on the
// thread); serde field deserializers cannot take context parameters.
thread_local! {
    static SCHEMA_BASE: std::cell::RefCell<std::path::PathBuf> =
        const { std::cell::RefCell::new(std::path::PathBuf::new()) };
}

/// The base directory for `jsonSchema` path resolution of the in-flight parse
/// (empty → CWD-relative, as `PathBuf::new().join` yields the relative path —
/// the inline-text-parse semantics).
fn schema_base() -> std::path::PathBuf {
    SCHEMA_BASE.with(|base| base.borrow().clone())
}

/// Clears [`SCHEMA_BASE`] when the parse call ends, by panic or return.
struct SchemaBaseGuard;
impl Drop for SchemaBaseGuard {
    fn drop(&mut self) {
        SCHEMA_BASE.with(|base| base.borrow_mut().clear());
    }
}

/// Reserved key rejected with the same message in every grammar position.
fn predicate_error(field: &str) -> TestDocError {
    TestDocError::InvalidMatcher(format!("{field}: predicate matchers are not supported"))
}

/// Map a JSON value to a [`Body`] using the input-body rule: strings are
/// text, every other JSON form (object, array, number, boolean, null) is
/// carried as JSON.
fn body_from_json(value: &serde_json::Value) -> Body {
    match value {
        serde_json::Value::String(s) => Body::Text(s.clone()),
        other => Body::Json(other.clone()),
    }
}

/// Build the body matcher for one recognized matcher key and its payload.
/// `equals` maps its payload through the input-body value-to-Body mapping;
/// `regex`/`contains`/`startsWith`/`endsWith` require a string payload
/// (regex patterns compile-verified at parse time); `exists` requires a null
/// payload; `jsonSubset` requires an object.
fn body_matcher_from_map(
    key: &str,
    payload: &serde_json::Value,
    field: &str,
) -> Result<BodyMatcher, TestDocError> {
    match key {
        "equals" => Ok(BodyMatcher::Equals(body_from_json(payload))),
        "regex" | "contains" | "startsWith" | "endsWith" => {
            let Some(pattern) = payload.as_str() else {
                return Err(TestDocError::InvalidMatcher(format!(
                    "{field}: `{key}` requires a string payload"
                )));
            };
            if key == "regex"
                && let Err(e) = Regex::new(pattern)
            {
                return Err(TestDocError::InvalidMatcher(format!(
                    "{field}: invalid regex in `{key}` `{pattern}`: {e}"
                )));
            }
            Ok(match key {
                "regex" => BodyMatcher::Regex(pattern.to_string()),
                "contains" => BodyMatcher::Contains(pattern.to_string()),
                "startsWith" => BodyMatcher::StartsWith(pattern.to_string()),
                _ => BodyMatcher::EndsWith(pattern.to_string()),
            })
        }
        "exists" => {
            if payload.is_null() {
                Ok(BodyMatcher::Exists)
            } else {
                Err(TestDocError::InvalidMatcher(format!(
                    "{field}: `exists` takes no argument"
                )))
            }
        }
        "jsonSubset" => match payload {
            serde_json::Value::Object(map) => Ok(BodyMatcher::JsonSubset(
                serde_json::Value::Object(map.clone()),
            )),
            _ => Err(TestDocError::InvalidMatcher(format!(
                "{field}: `jsonSubset` must be an object"
            ))),
        },
        "jsonSchema" => {
            let Some(map) = payload.as_object() else {
                return Err(TestDocError::InvalidMatcher(format!(
                    "{field}: `jsonSchema` must be an object with a `path`"
                )));
            };
            let path_str = match map.get("path") {
                Some(serde_json::Value::String(path)) if !path.is_empty() => path.as_str(),
                _ => {
                    return Err(TestDocError::InvalidMatcher(format!(
                        "{field}: `jsonSchema` requires a non-empty `path`"
                    )));
                }
            };
            for member in map.keys() {
                if member != "path" && member != "type" {
                    return Err(TestDocError::InvalidMatcher(format!(
                        "{field}: unknown `jsonSchema` field `{member}`; \
                         expected `path` and optional `type`"
                    )));
                }
            }
            let syntax = match map.get("type") {
                None => camel_json_schema::SchemaSyntax::Auto,
                Some(serde_json::Value::String(kind)) => match kind.as_str() {
                    "json" => camel_json_schema::SchemaSyntax::Json,
                    "yaml" => camel_json_schema::SchemaSyntax::Yaml,
                    other => {
                        return Err(TestDocError::InvalidMatcher(format!(
                            "{field}: `jsonSchema` `type` `{other}` for `{path_str}` is not \
                             supported; supported types: json, yaml"
                        )));
                    }
                },
                Some(_) => {
                    return Err(TestDocError::InvalidMatcher(format!(
                        "{field}: `jsonSchema` `type` must be `json` or `yaml`"
                    )));
                }
            };
            if std::path::Path::new(path_str).is_absolute() {
                return Err(TestDocError::InvalidMatcher(format!(
                    "{field}: `jsonSchema` path `{path_str}` must be relative to the test \
                     document's directory"
                )));
            }
            let resolved = schema_base().join(path_str);
            let display = resolved.display().to_string();
            BodyMatcher::json_schema_file(resolved, syntax).map_err(|e| {
                TestDocError::InvalidMatcher(format!(
                    "{field}: `jsonSchema` failed to load `{display}`: {e}"
                ))
            })
        }
        _ => Err(TestDocError::InvalidMatcher(format!(
            "{field}: unknown matcher key `{key}`"
        ))),
    }
}

/// Shape error for a strict body entry that is neither a bare string nor a
/// single-recognized-key matcher map; names the offending keys when present.
fn body_entry_shape_error(
    map: &serde_json::Map<String, serde_json::Value>,
    field: &str,
) -> TestDocError {
    let mut keys = map.iter();
    let detail = match (map.len(), keys.next()) {
        (0, None) => "a matcher map must have exactly one key (empty map)".to_string(),
        (1, Some((key, _))) => format!("unknown matcher key `{key}`"),
        _ => format!(
            "a matcher map must have exactly one key (got {})",
            map.keys()
                .map(|key| format!("`{key}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    TestDocError::InvalidMatcher(format!(
        "{field} entries must be strings or matcher maps: {detail}"
    ))
}

/// Strict grammar for `expects.bodies` entries: a bare string is an exact
/// `equals`; a map with exactly one recognized body matcher key is that
/// matcher; any other scalar, a bare array, or a map with zero, multiple, or
/// unrecognized keys is a document error.
fn parse_body_entry(value: &serde_json::Value, field: &str) -> Result<BodyMatcher, TestDocError> {
    match value {
        serde_json::Value::String(s) => Ok(BodyMatcher::Equals(Body::Text(s.clone()))),
        serde_json::Value::Object(map) => {
            let mut keys = map.iter();
            let sole = if map.len() == 1 { keys.next() } else { None };
            if let Some((key, payload)) = sole {
                if key == "predicate" {
                    return Err(predicate_error(field));
                }
                if is_body_matcher_key(key) {
                    return body_matcher_from_map(key, payload, field);
                }
            }
            Err(body_entry_shape_error(map, field))
        }
        _ => Err(TestDocError::InvalidMatcher(format!(
            "{field} entries must be strings or matcher maps: bare scalars and \
             arrays are not body expectations"
        ))),
    }
}

/// Dual grammar for header values (`expects.headers` and
/// `expectReply.headers`): a map whose sole key is a recognized header
/// matcher key (`equals`, `regex`, `exists`) is that matcher; any other
/// value — scalar, array, multi-key or non-matcher object — is a literal
/// `equals` compared structurally. A sole `jsonSubset` or `predicate` key is
/// a document error.
fn parse_header_value(
    value: &serde_json::Value,
    field: &str,
) -> Result<HeaderMatcher, TestDocError> {
    let serde_json::Value::Object(map) = value else {
        return Ok(HeaderMatcher::Equals(value.clone()));
    };
    let mut keys = map.iter();
    let sole = if map.len() == 1 { keys.next() } else { None };
    if let Some((key, payload)) = sole {
        match key.as_str() {
            "equals" => Ok(HeaderMatcher::Equals(payload.clone())),
            "regex" => {
                let Some(pattern) = payload.as_str() else {
                    return Err(TestDocError::InvalidMatcher(format!(
                        "{field}: `regex` requires a string payload"
                    )));
                };
                Regex::new(pattern).map_err(|e| {
                    TestDocError::InvalidMatcher(format!(
                        "{field}: invalid regex in `regex` `{pattern}`: {e}"
                    ))
                })?;
                Ok(HeaderMatcher::Regex(pattern.to_string()))
            }
            "exists" => {
                if payload.is_null() {
                    Ok(HeaderMatcher::Exists)
                } else {
                    Err(TestDocError::InvalidMatcher(format!(
                        "{field}: `exists` takes no argument"
                    )))
                }
            }
            "jsonSubset" => Err(TestDocError::InvalidMatcher(format!(
                "{field}: `jsonSubset` applies to bodies only"
            ))),
            "jsonSchema" => Err(TestDocError::InvalidMatcher(format!(
                "{field}: `jsonSchema` applies to bodies only"
            ))),
            "predicate" => Err(predicate_error(field)),
            _ => Ok(HeaderMatcher::Equals(value.clone())),
        }
    } else {
        Ok(HeaderMatcher::Equals(value.clone()))
    }
}

/// Dual grammar for `expectReply.body`: every bare scalar (string, number,
/// boolean, null) and every array is a literal `equals` value; a JSON object
/// with exactly one recognized body matcher key is that matcher; a sole
/// `predicate` key is a document error; any other JSON object is a literal
/// `equals` value (structural equality).
fn parse_reply_body(value: &serde_json::Value, field: &str) -> Result<BodyMatcher, TestDocError> {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys = map.iter();
            let sole = if map.len() == 1 { keys.next() } else { None };
            if let Some((key, payload)) = sole {
                if key == "predicate" {
                    return Err(predicate_error(field));
                }
                if is_body_matcher_key(key) {
                    return body_matcher_from_map(key, payload, field);
                }
            }
            Ok(BodyMatcher::Equals(Body::Json(value.clone())))
        }
        serde_json::Value::String(s) => Ok(BodyMatcher::Equals(Body::Text(s.clone()))),
        scalar_or_array => Ok(BodyMatcher::Equals(Body::Json(scalar_or_array.clone()))),
    }
}

/// Field-level deserializer for `expects.bodies` (strict grammar). Errors
/// carry the matcher sentinel so [`classify_yaml_error`] reconstructs
/// [`TestDocError::InvalidMatcher`].
fn deserialize_bodies<'de, D>(deserializer: D) -> Result<Option<Vec<BodyMatcher>>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<Vec<serde_json::Value>>::deserialize(deserializer)?;
    let Some(entries) = raw else {
        return Ok(None);
    };
    let mut matchers = Vec::with_capacity(entries.len());
    for entry in &entries {
        let matcher = parse_body_entry(entry, "bodies")
            .map_err(|e| D::Error::custom(format!("{MATCHER_SENTINEL}{e}")))?;
        matchers.push(matcher);
    }
    Ok(Some(matchers))
}

/// Shared map-value deserializer for the two header positions; `field_prefix`
/// distinguishes `headers` from `expectReply.headers` in error messages.
fn deserialize_header_map<'de, D>(
    deserializer: D,
    field_prefix: &str,
) -> Result<Option<HashMap<String, HeaderMatcher>>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<HashMap<String, serde_json::Value>>::deserialize(deserializer)?;
    let Some(headers) = raw else {
        return Ok(None);
    };
    let mut matchers = HashMap::with_capacity(headers.len());
    for (key, value) in &headers {
        let field = format!("{field_prefix}[{key}]");
        let matcher = parse_header_value(value, &field)
            .map_err(|e| D::Error::custom(format!("{MATCHER_SENTINEL}{e}")))?;
        matchers.insert(key.clone(), matcher);
    }
    Ok(Some(matchers))
}

/// Field-level deserializer for `expects.headers` values (dual grammar).
fn deserialize_expect_headers<'de, D>(
    deserializer: D,
) -> Result<Option<HashMap<String, HeaderMatcher>>, D::Error>
where
    D: Deserializer<'de>,
{
    deserialize_header_map(deserializer, "headers")
}

/// Field-level deserializer for `expectReply.headers` values (dual grammar).
fn deserialize_reply_headers<'de, D>(
    deserializer: D,
) -> Result<Option<HashMap<String, HeaderMatcher>>, D::Error>
where
    D: Deserializer<'de>,
{
    deserialize_header_map(deserializer, "expectReply.headers")
}

/// Field-level deserializer for `expectReply.body` (dual grammar).
/// Deserializes a plain `serde_json::Value` (NOT `Option<Value>`): a missing
/// field never reaches this helper, while an explicit `body: null` is the
/// literal `equals null` matcher.
fn deserialize_reply_body<'de, D>(deserializer: D) -> Result<Option<BodyMatcher>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    parse_reply_body(&value, "expectReply.body")
        .map(Some)
        .map_err(|e| D::Error::custom(format!("{MATCHER_SENTINEL}{e}")))
}

/// [`parse_test_document`] with an explicit document directory: the base every
/// relative `jsonSchema` path resolves against. The runner path
/// (`parse_document`) always passes the document's parent directory; nothing
/// reads the ambient CWD implicitly.
///
/// # Errors
///
/// Same as [`parse_test_document`].
pub fn parse_test_document_at(
    text: &str,
    doc_dir: &std::path::Path,
) -> Result<TestDocument, TestDocError> {
    SCHEMA_BASE.with(|base| *base.borrow_mut() = doc_dir.to_path_buf());
    let _guard = SchemaBaseGuard;
    parse_test_document(text)
}

/// Parses and validates a `*.test.yaml` document. Relative `jsonSchema` paths
/// resolve against the document directory set by [`parse_test_document_at`];
/// inline-text parses use `.` (the process CWD). Validation order:
/// (a0) identifier fields interpolate `${env:...}` through the document
/// `env:` fixture closure first, then inline defaults (parity
/// with route sources; see the mock-testkit spec requirement) — exactly:
/// (1) `repositories` map keys in every registry map (`cache`,
/// `idempotent`, `claimCheck`); (2) `beans` map keys; (3) `intercepts`
/// map keys (source URIs) and their action target values (`skipTo`,
/// `divertCopyTo`); (4) `mock:` references — `expects` map keys and
/// `sequence` entries; (5) `inputs[].to` values; (a) exactly
/// one route source (`routeFiles`, `routeFilesFromRoot`, or
/// `routes`); (b) non-empty `expects` (escaped when at least one input
/// declares `expectReply` or the document declares `expectFailure`);
/// (b.5) `expectFailure` conflicts: mutually exclusive with non-empty
/// `expects`, with `sequence`, and with input `expectReply`, and requires
/// at least one input; (c) every `expects` key uses the
/// `mock:` scheme (then the map is rebuilt with bare endpoint names);
/// (d) `count`/`minCount`/`maxCount` combination rules (`count` excludes
/// both, a declared range must satisfy `minCount <= maxCount`); (e)
/// `sequence:` holds at least two entries, each a `mock:` URI with a
/// non-empty endpoint path (then normalized to bare names, duplicates
/// allowed); (f) `settle` range; (g) every input targets `direct:`;
/// (h) intercepts validate and build rules; (i) `beans:` declarations
/// validate (names, methods, per-kind config); (j) `repositories:`
/// declarations validate (registry kinds, stub targets, blank names,
/// built-in `memory` name).
pub fn parse_test_document(text: &str) -> Result<TestDocument, TestDocError> {
    let mut doc = serde_yaml::from_str::<TestDocument>(text)
        .map_err(|e| classify_yaml_error(&e.to_string()))?;

    // (a0) Identifier fields interpolate `${env:...}` through the
    // document `env:` fixture closure first, then inline defaults (parity
    // with route sources; see the mock-testkit spec requirement).
    interpolate_identifier_fields(&mut doc)?;

    // (a) Exactly one route source: collect the declared keys and require
    // the count to be one — zero or several is a conflict.
    let mut present: Vec<&'static str> = Vec::new();
    if doc.route_files.is_some() {
        present.push("routeFiles");
    }
    if doc.route_files_from_root.is_some() {
        present.push("routeFilesFromRoot");
    }
    if doc.routes.is_some() {
        present.push("routes");
    }
    if present.len() != 1 {
        return Err(TestDocError::RouteSourceConflict { present });
    }
    // (b) `expects` is mandatory and non-empty, unless at least one input
    // declares `expectReply` (a reply-only document) or the document
    // declares `expectFailure` (the failure expectation owns the verdict).
    let any_expect_reply = doc.inputs.iter().any(|i| i.expect_reply.is_some());
    let expect_failure = doc.expect_failure.is_some();
    if doc.expects.is_empty() && !any_expect_reply && !expect_failure {
        return Err(TestDocError::ExpectsEmpty);
    }
    // (b.5) `expectFailure` is a replacement for the positive expectations,
    // not an addition: it is mutually exclusive with non-empty `expects`,
    // `sequence`, and input-level `expectReply`, and requires at least one
    // input (nothing can fail without a delivery).
    if expect_failure {
        if !doc.expects.is_empty() {
            return Err(TestDocError::InvalidExpectFailure(
                "expectFailure and expects are mutually exclusive; a document declaring \
                 expectFailure must not declare expects"
                    .to_string(),
            ));
        }
        if doc.sequence.is_some() {
            return Err(TestDocError::InvalidExpectFailure(
                "expectFailure and sequence are mutually exclusive".to_string(),
            ));
        }
        if any_expect_reply {
            return Err(TestDocError::InvalidExpectFailure(
                "expectFailure and expectReply are mutually exclusive; remove the input reply \
                 expectations"
                    .to_string(),
            ));
        }
        if doc.inputs.is_empty() {
            return Err(TestDocError::InvalidExpectFailure(
                "expectFailure requires at least one input; nothing can fail without a delivery"
                    .to_string(),
            ));
        }
    }
    // (c) Every key must be a `mock:` URI.
    for key in doc.expects.keys() {
        if !key.starts_with(MOCK_SCHEME_PREFIX) {
            return Err(TestDocError::ExpectKeyMissingScheme { key: key.clone() });
        }
    }
    // Normalize to bare endpoint names, rejecting the count-combination
    // rules (d): `count` excludes both `minCount` and `maxCount`, and a
    // declared range must be non-empty (`minCount <= maxCount`).
    let raw_expects = std::mem::take(&mut doc.expects);
    for (key, set) in raw_expects {
        let bare = key[MOCK_SCHEME_PREFIX.len()..].to_string();
        if set.count.is_some() && set.min_count.is_some() {
            return Err(TestDocError::CountAndMinCount(bare));
        }
        if set.count.is_some() && set.max_count.is_some() {
            return Err(TestDocError::CountAndMaxCount(bare));
        }
        if let (Some(min), Some(max)) = (set.min_count, set.max_count)
            && min > max
        {
            return Err(TestDocError::MinCountAboveMaxCount {
                endpoint: bare,
                min,
                max,
            });
        }
        doc.expects.insert(bare, set);
    }
    // (e) `sequence`: at least two entries (a single-entry sequence is a
    // count assertion in disguise), each a `mock:` URI with a non-empty
    // endpoint path; normalize to bare names exactly as expects keys
    // (duplicates allowed — the same endpoint may appear for consecutive
    // arrivals).
    if let Some(sequence) = doc.sequence.take() {
        if sequence.len() < 2 {
            return Err(TestDocError::SequenceTooShort);
        }
        let mut normalized = Vec::with_capacity(sequence.len());
        for entry in sequence {
            let Some(bare) = entry.strip_prefix(MOCK_SCHEME_PREFIX) else {
                return Err(TestDocError::SequenceBadRef { entry });
            };
            if bare.is_empty() {
                return Err(TestDocError::SequenceBadRef { entry });
            }
            normalized.push(bare.to_string());
        }
        doc.sequence = Some(normalized);
    }
    // (f) `settle`: humantime string with 0 < settle <= 5s.
    if let Some(raw) = doc.settle.clone() {
        let parsed = humantime::parse_duration(&raw)
            .map_err(|_| TestDocError::SettleOutOfRange(raw.clone()))?;
        if parsed.is_zero() || parsed > SETTLE_MAX {
            return Err(TestDocError::SettleOutOfRange(raw));
        }
        doc.settle_parsed = Some(parsed);
    }
    // (g) Inputs deliver through `direct:` endpoints only; each `expectReply`
    // must declare at least one of `body` / `headers`.
    for input in &doc.inputs {
        if !input.to.starts_with(DIRECT_SCHEME_PREFIX) {
            return Err(TestDocError::UnsupportedInputScheme {
                target: input.to.clone(),
            });
        }
        if let Some(reply) = input.expect_reply.as_ref()
            && reply.body.is_none()
            && reply.headers.is_none()
        {
            return Err(TestDocError::InvalidReply(
                "expectReply must declare body or headers".to_string(),
            ));
        }
    }
    // Intercepts: validate and build InterceptRules (BTreeMap order).
    if let Some(intercepts) = doc.intercepts.as_ref() {
        let mut rules: Vec<InterceptRule> = Vec::new();
        for (source, action) in intercepts {
            if source.is_empty() {
                return Err(TestDocError::InterceptEmptySource);
            }
            if source.starts_with(MOCK_SCHEME_PREFIX) {
                return Err(TestDocError::InterceptMockSource {
                    key: source.clone(),
                });
            }
            let both = action.skip_to.is_some() && action.divert_copy_to.is_some();
            let neither = action.skip_to.is_none() && action.divert_copy_to.is_none();
            if both || neither {
                return Err(TestDocError::InterceptActionKeys {
                    key: source.clone(),
                    problem: if both { "both" } else { "neither" },
                });
            }
            let rule_action = action.to_core_action();
            let target = match &rule_action {
                InterceptAction::SkipTo { uri } | InterceptAction::DivertCopyTo { uri } => {
                    uri.as_str()
                }
            };
            if target == "mock:" || target.starts_with("mock:?") {
                return Err(TestDocError::InterceptEmptyTargetPath {
                    key: source.clone(),
                });
            }
            rules.push(InterceptRule {
                uri: source.clone(),
                action: rule_action,
            });
        }
        match InterceptRules::new(rules) {
            Ok(parsed) => doc.intercept_rules_parsed = Some(parsed),
            Err(e) => {
                let msg = match e {
                    camel_api::CamelError::Config(inner) => inner,
                    other => other.to_string(),
                };
                return Err(TestDocError::InterceptInvalid(msg));
            }
        }
    }
    // Beans: validate declarations (BTreeMap order).
    if let Some(beans) = doc.beans.as_ref() {
        for (name, decl) in beans {
            if name.trim().is_empty() {
                return Err(TestDocError::InvalidBeans(
                    "bean names must be non-blank".to_string(),
                ));
            }
            if decl.methods == Some(vec![]) {
                return Err(TestDocError::InvalidBeans(format!(
                    "bean {name}: methods must be non-empty or omitted"
                )));
            }
            if let Some(methods) = decl.methods.as_ref() {
                for entry in methods {
                    if entry.trim().is_empty() {
                        return Err(TestDocError::InvalidBeans(format!(
                            "bean {name}: method names must be non-blank"
                        )));
                    }
                }
            }
            match decl.kind {
                BeanKindDoc::Echo => {
                    if let Some(config) = decl.config.as_ref()
                        && let Some(key) = config.keys().next()
                    {
                        return Err(TestDocError::InvalidBeans(format!(
                            "bean {name}: config key {key} is not valid for kind echo"
                        )));
                    }
                }
                BeanKindDoc::SetBody => {
                    let Some(config) = decl.config.as_ref().filter(|c| c.contains_key("body"))
                    else {
                        return Err(TestDocError::InvalidBeans(format!(
                            "bean {name}: kind setBody requires config key body"
                        )));
                    };
                    for key in config.keys() {
                        if key != "body" {
                            return Err(TestDocError::InvalidBeans(format!(
                                "bean {name}: config key {key} is not valid for kind setBody"
                            )));
                        }
                    }
                }
                BeanKindDoc::Fail => {
                    if let Some(config) = decl.config.as_ref() {
                        for key in config.keys() {
                            if key != "message" {
                                return Err(TestDocError::InvalidBeans(format!(
                                    "bean {name}: config key {key} is not valid for kind fail"
                                )));
                            }
                        }
                    }
                }
            }
        }
    }
    // Repositories: validate stub declarations (BTreeMap order).
    validate_repositories(&doc)?;
    Ok(doc)
}

/// Validates the `repositories:` stub declarations. For each declared
/// registry map and each (`name`, `target`) pair: the target must be the
/// literal `memory`; the name must be non-blank after trimming; and the
/// name must not be the built-in `memory` (registration would collide with
/// the built-in repository). Unknown registry kinds land in `extra` and are
/// rejected first with a message listing the supported kinds.
fn validate_repositories(doc: &TestDocument) -> Result<(), TestDocError> {
    let Some(repos) = doc.repositories.as_ref() else {
        return Ok(());
    };
    // Unknown registry kinds arrive in `extra` (see `RepositoriesDoc`). The
    // noyalib serde_yaml shim cannot produce the supported-kinds list from a
    // `deny_unknown_fields` error (it discards serde's `_expected`), so the
    // rejection is a validation error with an explicit message.
    if !repos.extra.is_empty() {
        let kinds = repos
            .extra
            .keys()
            .map(|kind| format!("`{kind}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let noun = if repos.extra.len() == 1 {
            "unknown registry kind"
        } else {
            "unknown registry kinds"
        };
        return Err(TestDocError::InvalidRepositories(format!(
            "{noun} {kinds}; supported kinds: {}",
            SUPPORTED_REGISTRY_KINDS.join(", ")
        )));
    }
    for (registry, map) in [
        (SUPPORTED_REGISTRY_KINDS[0], &repos.cache),
        (SUPPORTED_REGISTRY_KINDS[1], &repos.idempotent),
        (SUPPORTED_REGISTRY_KINDS[2], &repos.claim_check),
    ] {
        let Some(map) = map.as_ref() else {
            continue;
        };
        for (name, target) in map {
            if name.trim().is_empty() {
                return Err(TestDocError::InvalidRepositories(
                    "repository names must be non-blank".to_string(),
                ));
            }
            if name == "memory" {
                return Err(TestDocError::InvalidRepositories(format!(
                    "repository {name}: `memory` is a built-in repository name and cannot be stubbed"
                )));
            }
            if target != "memory" {
                return Err(TestDocError::InvalidRepositories(format!(
                    "repository {registry} `{name}`: unsupported stub target `{target}`; \
                     only `memory` is supported"
                )));
            }
        }
    }
    Ok(())
}

#[path = "document_error.rs"]
mod document_error;
#[path = "document_interpolate.rs"]
mod document_interpolate;
#[path = "document_parse.rs"]
mod document_parse;

pub use document_error::TestDocError;
pub(crate) use document_parse::{ParsedDocument, parse_document};

use document_interpolate::interpolate_identifier_fields;
use document_parse::classify_yaml_error;
