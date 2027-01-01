//! YAML route definition parser.

// serde_yml migrated to noyalib (compat-serde-yaml shim) — closes RUSTSEC-2025-0068.
// Module alias preserves call-site paths byte-for-byte.
use noyalib::compat::serde_yaml as serde_yml;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::Path;
use std::path::PathBuf;

use tracing::{debug, error, info};

use camel_api::error_handler::ExceptionDisposition;
use camel_api::{
    CamelError, CanonicalLossReport, CanonicalRouteSpec, EndpointUri, EndpointUriError,
    StreamSplitConfig, StreamSplitFormat, TraceAttributeValue,
};
use camel_core::route::RouteDefinition;

use crate::compile::{
    compile_declarative_route, compile_declarative_route_to_canonical,
    compile_declarative_route_with_stream_cache_threshold,
};
use crate::contract::{DeclarativeStepKind, assert_contract_coverage};
use crate::input_format::{InputFormat, annotate_format};
use crate::model::{
    AggregateStepDef, AggregateStrategyDef, BeanStepDef, BodyTypeDef, CacheClearStepDef,
    CacheInvalidateStepDef, CachePeekStaleStepDef, CacheStatsStepDef, CacheStepDef, ChoiceStepDef,
    ClaimCheckStepDef, ContentNegotiationStepDef, DataFormatDef, DeclarativeCircuitBreaker,
    DeclarativeConcurrency, DeclarativeErrorHandler, DeclarativeOnException,
    DeclarativeRedeliveryPolicy, DeclarativeRoute, DeclarativeSecurityPolicy, DeclarativeStep,
    DelayStepDef, DoTryCatchClauseDef, DoTryFinallyDef, DynamicRouterStepDef, EnrichStepDef,
    IdempotentConsumerStepDef, LanguageExpressionDef, LoadBalanceStepDef, LoadBalanceStrategyDef,
    LogLevelDef, LogStepDef, LoopStepDef, MulticastAggregationDef, MulticastStepDef,
    RecipientListStepDef, RemoveHeaderStepDef, ResequenceModeDef, ResequenceStepDef,
    RoutingSlipStepDef, SamplingStepDef, ScriptStepDef, SecurityCompileContext, SetBodyStepDef,
    SetHeaderStepDef, SetPropertyStepDef, SortStepDef, SplitAggregationDef, SplitExpressionDef,
    SplitStepDef, StreamCacheStepDef, ThrottleStepDef, ThrottleStrategyDef, ThrowStepDef,
    ToStepDef, TransactedStepDef, ValidateStepDef, ValueSourceDef, WhenStepDef, WireTapStepDef,
};
use crate::route_ast::diagnostics::KeyProvenance;
pub use crate::route_ast::{
    AggregateData, AggregateStep, BeanStep, BeanStepData, CacheBody, CacheClearBody,
    CacheClearStep, CacheConfig, CacheInvalidateBody, CacheInvalidateStep, CachePeekStaleBody,
    CachePeekStaleStep, CacheStatsBody, CacheStatsStep, CacheStep, ChoiceData, ChoiceStep,
    ClaimCheckBody, ClaimCheckStep, DelayBody, DelayStep, DynamicRouterData, DynamicRouterStep,
    EnrichBody, EnrichConfig, EnrichStep, FilterStep, FunctionStep, IdempotentConsumerBody,
    IdempotentConsumerStep, LoadBalanceData, LoadBalanceStep, LogConfig, LogMessageData,
    LogMessageExpr, LogStep, MarshalStep, MulticastData, MulticastStep, PollEnrichStep,
    PredicateBlock, RecipientListData, RecipientListStep, RemoveHeaderData, RemoveHeaderStep,
    ResequenceBatchYaml, ResequenceData, ResequenceStep, ResequenceStreamYaml, RouteDslRest,
    RouteDslRoute, RouteDslRoutes, RouteDslStep, RoutingSlipData, RoutingSlipStep, SamplingBody,
    SamplingConfig, SamplingStep, ScatterGatherData, ScatterGatherStep, ScriptData, ScriptStep,
    SetBodyConfig, SetBodyData, SetBodyStep, SetHeaderData, SetHeaderStep, SetPropertyData,
    SetPropertyStep, SortBody, SortStep, SplitData, SplitExpressionConfig, SplitExpressionYaml,
    SplitStep, StopStep, StreamCacheBody, StreamCacheConfig, StreamCacheStep,
    StreamCapacityPolicyYaml, StreamGapPolicyYaml, ThrottleData, ThrottleStep, ThrowData,
    ThrowStep, ToStep, TransactedStep, TransformStep, UnmarshalStep, ValidateStep, WireTapStep,
};
use crate::route_ast::{DoTryStep, LoopData, LoopStep, LoopWhileExpr};

const YAML_IMPLEMENTED_MANDATORY_STEPS: [DeclarativeStepKind; 42] = [
    DeclarativeStepKind::To,
    DeclarativeStepKind::Log,
    DeclarativeStepKind::SetHeader,
    DeclarativeStepKind::Throw,
    DeclarativeStepKind::SetProperty,
    DeclarativeStepKind::SetBody,
    DeclarativeStepKind::Filter,
    DeclarativeStepKind::Function,
    DeclarativeStepKind::Choice,
    DeclarativeStepKind::Split,
    DeclarativeStepKind::Aggregate,
    DeclarativeStepKind::WireTap,
    DeclarativeStepKind::Multicast,
    DeclarativeStepKind::Stop,
    DeclarativeStepKind::Script,
    DeclarativeStepKind::StreamCache,
    DeclarativeStepKind::Validate,
    DeclarativeStepKind::ConvertBodyTo,
    DeclarativeStepKind::Marshal,
    DeclarativeStepKind::Unmarshal,
    DeclarativeStepKind::Bean,
    DeclarativeStepKind::DynamicRouter,
    DeclarativeStepKind::LoadBalance,
    DeclarativeStepKind::RoutingSlip,
    DeclarativeStepKind::Throttle,
    DeclarativeStepKind::RecipientList,
    DeclarativeStepKind::Delay,
    DeclarativeStepKind::Loop,
    DeclarativeStepKind::Enrich,
    DeclarativeStepKind::PollEnrich,
    DeclarativeStepKind::DoTry,
    DeclarativeStepKind::IdempotentConsumer,
    DeclarativeStepKind::Cache,
    DeclarativeStepKind::CacheInvalidate,
    DeclarativeStepKind::CachePeekStale,
    DeclarativeStepKind::CacheClear,
    DeclarativeStepKind::CacheStats,
    DeclarativeStepKind::ClaimCheck,
    DeclarativeStepKind::Sampling,
    DeclarativeStepKind::Sort,
    DeclarativeStepKind::Resequence,
    DeclarativeStepKind::RemoveHeader,
];

const _: () = assert_contract_coverage(&YAML_IMPLEMENTED_MANDATORY_STEPS);

pub fn parse_yaml_to_declarative(yaml: &str) -> Result<Vec<DeclarativeRoute>, CamelError> {
    annotate_format(
        InputFormat::Yaml,
        parse_yaml_to_declarative_inner(
            yaml,
            &ScriptLoadContext::new(None),
            KeyProvenance::SourceAuthored,
        ),
    )
}

/// Staged error for the route-document parse chain: the `serde_yml::from_str`
/// stage versus the document-shape stage that follows (REST/MCP expansion,
/// duplicate-ID checks, declarative conversion). The split makes logging
/// scope dispatchable by type, not message: the logging wrapper
/// ([`parse_yaml_to_declarative_inner`]) logs ONLY the `FromStr` stage — the
/// shape stage has never logged — while the quiet probe paths
/// ([`parse_yaml_for_probe`]) log nothing.
#[derive(Debug)]
pub(crate) enum DeserializeStageError {
    /// The `serde_yml::from_str` stage failed.
    FromStr(serde_yml::Error),
    /// The document-shape stage (expansion, duplicate IDs, conversion) failed.
    Shape(CamelError),
}

/// Map a staged parse error into the `CamelError` surface the parse entry
/// points return. Shared by the logging wrapper and the quiet probe path so
/// the two cannot drift in error wording.
fn stage_error_to_camel_error(e: DeserializeStageError) -> CamelError {
    match e {
        DeserializeStageError::FromStr(err) => {
            CamelError::RouteError(format!("YAML parse error: {err}"))
        }
        DeserializeStageError::Shape(err) => err,
    }
}

/// Canonical sentence of the untagged `RouteDslStep` rejection.
const UNTAGGED_STEP_SENTENCE: &str = "data did not match any variant of untagged enum RouteDslStep";

/// Strip the optional parser-owned `routes[N].steps[M]?: ` path prefix.
/// Only the exact path grammar the typed stage composes is accepted: any
/// other location (`rest[0]...`, a bare field path, or echoed text) fails
/// the guard.
fn strip_parser_owned_step_path(rest: &str) -> Option<&str> {
    let rest = rest.strip_prefix("routes[")?;
    let close = rest.find(']')?;
    if close == 0 || !rest[..close].bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let rest = rest[close + 1..].strip_prefix(".steps")?;
    let rest = match rest.strip_prefix('[') {
        Some(after) => {
            let close = after.find(']')?;
            if close == 0 || !after[..close].bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            &after[close + 1..]
        }
        None => rest,
    };
    rest.strip_prefix(": ")
}

/// Parser-owned composition guard for the typed untagged-step error.
///
/// Accepts ONLY the exact error compositions this crate emits for the
/// `RouteDslRoutes` typed stage, with an optional format annotation
/// (`YAML DSL error: `, present on saved probe-path errors):
///
/// `YAML parse error: [routes[N].steps[M]?: ]data did not match any variant
/// of untagged enum RouteDslStep[ at line N column M]`
///
/// Anchoring at the start (never a bare substring search) keeps echoed
/// user text from opening the augmentation path.
fn is_parser_owned_untagged_step_error(msg: &str) -> bool {
    let msg = msg.strip_prefix("YAML DSL error: ").unwrap_or(msg);
    let Some(rest) = msg.strip_prefix("YAML parse error: ") else {
        return false;
    };
    let rest = if rest.starts_with(UNTAGGED_STEP_SENTENCE) {
        rest
    } else {
        match strip_parser_owned_step_path(rest) {
            Some(after_path) => after_path,
            None => return false,
        }
    };
    match rest.strip_prefix(UNTAGGED_STEP_SENTENCE) {
        Some(tail) => tail.is_empty() || tail.starts_with(" at line "),
        None => false,
    }
}

/// Augment a saved first-pass error with the step diagnostic suffix when it
/// is one of the parser-owned untagged-step compositions. Non-route and
/// non-eligible errors are returned untouched.
fn augment_saved_yaml_error(error: CamelError, raw_doc: &str) -> CamelError {
    match error {
        CamelError::RouteError(message) => {
            if is_parser_owned_untagged_step_error(&message) {
                let augmented = crate::route_ast::diagnostics::augment_untagged_error(
                    raw_doc,
                    &message,
                    InputFormat::Yaml,
                    KeyProvenance::Substituted,
                );
                CamelError::RouteError(augmented)
            } else {
                CamelError::RouteError(message)
            }
        }
        other => other,
    }
}

/// Deserialize + shape-check a route document (expansion, duplicate IDs,
/// declarative conversion). Logging-free: callers decide logging scope by
/// stage via [`DeserializeStageError`].
pub(crate) fn deserialize_route_doc(
    yaml: &str,
    script_ctx: &ScriptLoadContext,
) -> Result<Vec<DeclarativeRoute>, DeserializeStageError> {
    // Unknown keys inside `transacted:` blocks must be named, which the
    // untagged `RouteDslStep` enum cannot do — hence the raw pre-scan BEFORE
    // typed conversion.
    crate::route_ast::reject_unknown_transacted_keys(yaml)
        .map_err(|msg| DeserializeStageError::Shape(CamelError::RouteError(msg)))?;
    let mut dsl: RouteDslRoutes =
        serde_yml::from_str(yaml).map_err(DeserializeStageError::FromStr)?;
    debug!(route_count = %dsl.routes.len(), rest_count = %dsl.rest.len(), "yaml routes parsed successfully");

    // Expand REST blocks into RouteDslRoute entries. Shared with the JSON
    // parser (review I2) — the helper performs cross-block validation
    // (duplicate method+path tuples, ambiguous templates per spec §6.3/§7.2).
    let prior_count = dsl.routes.len();
    crate::rest::expand_rest_into(&mut dsl.routes, &dsl.rest)
        .map_err(DeserializeStageError::Shape)?;
    crate::mcp::expand_mcp_into(&mut dsl.routes, &dsl.mcp).map_err(DeserializeStageError::Shape)?;
    if prior_count != dsl.routes.len() {
        debug!(
            routes_before = prior_count,
            rest_blocks = dsl.rest.len(),
            routes_after = dsl.routes.len(),
            "rest blocks expanded into route entries"
        );
    }

    // Check for duplicate route IDs across all routes (including REST-expanded).
    crate::rest::check_duplicate_route_ids(&dsl.routes).map_err(DeserializeStageError::Shape)?;

    dsl.routes
        .into_iter()
        .map(|route| route_dsl_to_declarative_route(route, script_ctx))
        .collect::<Result<Vec<_>, _>>()
        .map_err(DeserializeStageError::Shape)
}

fn parse_yaml_to_declarative_inner(
    yaml: &str,
    script_ctx: &ScriptLoadContext,
    provenance: KeyProvenance,
) -> Result<Vec<DeclarativeRoute>, CamelError> {
    match deserialize_route_doc(yaml, script_ctx) {
        Ok(routes) => Ok(routes),
        Err(DeserializeStageError::FromStr(e)) => {
            let formatted = format!("YAML parse error: {e}");
            let augmented = if is_parser_owned_untagged_step_error(&formatted) {
                crate::route_ast::diagnostics::augment_untagged_error(
                    yaml,
                    &formatted,
                    InputFormat::Yaml,
                    provenance,
                )
            } else {
                formatted.clone()
            };
            // When no suffix applies the log field stays the bare serde
            // error, byte-identical to the pre-diagnostics behavior.
            let (log_error, message) = if augmented == formatted {
                (e.to_string(), formatted)
            } else {
                (augmented.clone(), augmented)
            };
            // log-policy: system-broken
            error!(error = %log_error, "yaml parse failed");
            Err(CamelError::RouteError(message))
        }
        // The shape stage logs nothing (pre-split behavior preserved
        // byte-identically).
        Err(DeserializeStageError::Shape(e)) => Err(e),
    }
}

/// Extract `rest:` blocks from YAML **without** lowering them to `http:` routes.
///
/// Used by the OpenAPI generator (Phase 3) which needs the original AST,
/// not the lowered route definitions. **Input is unvalidated** — callers
/// should run `lower_all_rest_to_routes` to validate before generation
/// (catches duplicate operation IDs, ambiguous templates, etc.).
pub fn extract_rest_blocks(yaml: &str) -> Result<Vec<RouteDslRest>, CamelError> {
    let dsl: RouteDslRoutes = serde_yml::from_str(yaml).map_err(|e| {
        // log-policy: system-broken
        error!(error = %e, "yaml parse failed");
        CamelError::RouteError(format!("YAML parse error: {e}"))
    })?;
    Ok(dsl.rest)
}

/// Quiet twin of [`extract_rest_blocks`] for the typed probe: same
/// deserialize + error wording, ZERO logging. Speculative probe attempts are
/// expected failures; the caller replays the final failure through the
/// logging [`extract_rest_blocks`] exactly once.
fn extract_rest_blocks_for_probe(yaml: &str) -> Result<Vec<RouteDslRest>, CamelError> {
    let dsl: RouteDslRoutes = serde_yml::from_str(yaml)
        .map_err(|e| CamelError::RouteError(format!("YAML parse error: {e}")))?;
    Ok(dsl.rest)
}

/// JSON twin of [`extract_rest_blocks_for_probe`]: quiet deserialize with the
/// JSON arm's error wording prefix (the file-path annotation belongs to the
/// caller's first-pass error).
fn extract_rest_blocks_json_for_probe(json: &str) -> Result<Vec<RouteDslRest>, CamelError> {
    let dsl: RouteDslRoutes = serde_json::from_str(json)
        .map_err(|e| CamelError::RouteError(format!("JSON parse error: {e}")))?;
    Ok(dsl.rest)
}

pub fn parse_yaml(yaml: &str) -> Result<Vec<RouteDefinition>, CamelError> {
    parse_yaml_with_provenance(
        yaml,
        &ScriptLoadContext::new(None),
        KeyProvenance::SourceAuthored,
    )
}

/// Provenance-aware logging parse used by the env seam's final-failure
/// replay (interpolated text → `Substituted`). The public [`parse_yaml`]
/// delegates with `SourceAuthored`.
pub(crate) fn parse_yaml_with_provenance(
    yaml: &str,
    script_ctx: &ScriptLoadContext,
    provenance: KeyProvenance,
) -> Result<Vec<RouteDefinition>, CamelError> {
    annotate_format(
        InputFormat::Yaml,
        parse_yaml_inner(yaml, script_ctx, provenance),
    )
}

fn parse_yaml_inner(
    yaml: &str,
    script_ctx: &ScriptLoadContext,
    provenance: KeyProvenance,
) -> Result<Vec<RouteDefinition>, CamelError> {
    parse_yaml_to_declarative_inner(yaml, script_ctx, provenance)?
        .into_iter()
        .map(compile_declarative_route)
        .collect()
}

/// Declarative → `RouteDefinition` lowering stage (`compile_declarative_route`
/// per route), logging-free. Pure companion of the staged deserialize chain —
/// the quiet probe paths compose it so wrappers cannot drift.
pub(crate) fn lower_declarative_to_routes(
    routes: Vec<DeclarativeRoute>,
) -> Result<Vec<RouteDefinition>, CamelError> {
    routes.into_iter().map(compile_declarative_route).collect()
}

/// Quiet probe parse: deserialize + lower + YAML format annotation — the
/// public [`parse_yaml`] contract (probe results flow to the same callers) —
/// with ZERO failure-path logging: speculative probe attempts are expected
/// failures and must not emit `error!`/`warn!`. The CALLER replays the final
/// failure through the logging parser exactly once.
pub(crate) fn parse_yaml_for_probe(
    yaml: &str,
    script_ctx: &ScriptLoadContext,
) -> Result<Vec<RouteDefinition>, CamelError> {
    let result = deserialize_route_doc(yaml, script_ctx)
        .map_err(stage_error_to_camel_error)
        .and_then(lower_declarative_to_routes);
    annotate_format(InputFormat::Yaml, result)
}

pub fn parse_yaml_with_threshold(
    yaml: &str,
    stream_cache_threshold: usize,
) -> Result<Vec<RouteDefinition>, CamelError> {
    annotate_format(
        InputFormat::Yaml,
        parse_yaml_with_threshold_inner(
            yaml,
            stream_cache_threshold,
            &ScriptLoadContext::new(None),
            KeyProvenance::SourceAuthored,
        ),
    )
}

fn parse_yaml_with_threshold_inner(
    yaml: &str,
    stream_cache_threshold: usize,
    script_ctx: &ScriptLoadContext,
    provenance: KeyProvenance,
) -> Result<Vec<RouteDefinition>, CamelError> {
    parse_yaml_with_threshold_and_security_inner(
        yaml,
        stream_cache_threshold,
        SecurityCompileContext::default(),
        script_ctx,
        provenance,
    )
}

pub fn parse_yaml_with_threshold_and_security(
    yaml: &str,
    stream_cache_threshold: usize,
    security_ctx: SecurityCompileContext,
) -> Result<Vec<RouteDefinition>, CamelError> {
    parse_yaml_with_threshold_and_security_with_script_ctx(
        yaml,
        stream_cache_threshold,
        security_ctx,
        &ScriptLoadContext::new(None),
    )
}

/// Context-aware twin of [`parse_yaml_with_threshold_and_security`] for
/// discovery, which owns the [`ScriptLoadContext`] whose recorded scripts it
/// folds into the document source hash. The public wrapper parses with CWD
/// semantics.
pub(crate) fn parse_yaml_with_threshold_and_security_with_script_ctx(
    yaml: &str,
    stream_cache_threshold: usize,
    security_ctx: SecurityCompileContext,
    script_ctx: &ScriptLoadContext,
) -> Result<Vec<RouteDefinition>, CamelError> {
    parse_yaml_with_threshold_and_security_with_provenance(
        yaml,
        stream_cache_threshold,
        security_ctx,
        script_ctx,
        KeyProvenance::SourceAuthored,
    )
}

/// Provenance-aware context twin used by discovery's logging replay (its
/// input is interpolated, so the cause renders name-free: `Substituted`).
pub(crate) fn parse_yaml_with_threshold_and_security_with_provenance(
    yaml: &str,
    stream_cache_threshold: usize,
    security_ctx: SecurityCompileContext,
    script_ctx: &ScriptLoadContext,
    provenance: KeyProvenance,
) -> Result<Vec<RouteDefinition>, CamelError> {
    annotate_format(
        InputFormat::Yaml,
        parse_yaml_with_threshold_and_security_inner(
            yaml,
            stream_cache_threshold,
            security_ctx,
            script_ctx,
            provenance,
        ),
    )
}

fn parse_yaml_with_threshold_and_security_inner(
    yaml: &str,
    stream_cache_threshold: usize,
    security_ctx: SecurityCompileContext,
    script_ctx: &ScriptLoadContext,
    provenance: KeyProvenance,
) -> Result<Vec<RouteDefinition>, CamelError> {
    parse_yaml_to_declarative_inner(yaml, script_ctx, provenance)?
        .into_iter()
        .map(|route| {
            compile_declarative_route_with_stream_cache_threshold(
                route,
                stream_cache_threshold,
                security_ctx.clone(),
            )
        })
        .collect()
}

/// Quiet twin of [`parse_yaml_with_threshold_and_security`]: the same staged
/// deserialize + threshold/security-aware lowering, sharing ONLY
/// [`deserialize_route_doc`] with the logging parser, and emitting no
/// failure-path logs. It exists for the loader-layer typed probe
/// (`env_int_probe`), whose speculative attempts are expected failures. It
/// must NOT use [`lower_declarative_to_routes`], which carries no
/// threshold/security semantics.
pub(crate) fn parse_yaml_with_threshold_and_security_quiet(
    yaml: &str,
    stream_cache_threshold: usize,
    security_ctx: SecurityCompileContext,
    script_ctx: &ScriptLoadContext,
) -> Result<Vec<RouteDefinition>, CamelError> {
    let routes = deserialize_route_doc(yaml, script_ctx).map_err(stage_error_to_camel_error)?;
    routes
        .into_iter()
        .map(|route| {
            compile_declarative_route_with_stream_cache_threshold(
                route,
                stream_cache_threshold,
                security_ctx.clone(),
            )
        })
        .collect()
}

pub fn parse_yaml_to_canonical(
    yaml: &str,
    allow_loss: bool,
) -> Result<Vec<(CanonicalRouteSpec, Option<CanonicalLossReport>)>, CamelError> {
    annotate_format(
        InputFormat::Yaml,
        parse_yaml_to_canonical_inner(yaml, allow_loss, &ScriptLoadContext::new(None)),
    )
}

fn parse_yaml_to_canonical_inner(
    yaml: &str,
    allow_loss: bool,
    script_ctx: &ScriptLoadContext,
) -> Result<Vec<(CanonicalRouteSpec, Option<CanonicalLossReport>)>, CamelError> {
    let routes = parse_yaml_to_declarative_inner(yaml, script_ctx, KeyProvenance::SourceAuthored)?;
    for route in &routes {
        if route.security_policy.is_some() {
            return Err(CamelError::RouteError(
                "routes with security_policy cannot use the canonical/hot-reload path (not yet supported)".into(),
            ));
        }
    }
    routes
        .into_iter()
        .map(|r| compile_declarative_route_to_canonical(r, allow_loss))
        .collect()
}

/// Whether `s` contains any character outside the YAML 1.2 c-printable set.
///
/// Prohibited classes: C0 controls minus TAB/LF/CR (U+0000..=U+0008, U+000B,
/// U+000C, U+000E..=U+001F), DEL (U+007F), C1 controls minus NEL (U+0080..=
/// U+0084, U+0086..=U+009F), and the noncharacters U+FFFE/U+FFFF. Everything
/// else — including TAB, LF, CR, and NEL (U+0085) — is printable and returns
/// `false`. Escaped forms (e.g. `\u007f` as six ASCII bytes) do not trip the
/// classifier.
pub fn yaml_stream_has_non_printable(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(c,
            '\u{0}'..='\u{8}'
            | '\u{b}' | '\u{c}'
            | '\u{e}'..='\u{1f}'
            | '\u{7f}'
            | '\u{80}'..='\u{84}'
            | '\u{86}'..='\u{9f}'
            | '\u{fffe}' | '\u{ffff}'
        )
    })
}

/// Resolve the `literal`/`header`/`property` alternative-source keys of a
/// permission `resource`/`action` field (rc-gddb2 decision: reject on
/// ambiguity).
///
/// Exactly one key may be set. Multi-key authoring is ambiguous intent on a
/// security surface, so it errors loudly — matching the sibling value-source
/// resolvers in this file (`parse_value_source`, `parse_predicate_block`)
/// and the security_policy form selection, which also reject multi-source
/// authoring instead of applying an implicit precedence.
fn yaml_source_to_value_source(
    field: &'static str,
    yaml: crate::route_ast::RouteDslPermissionValueSource,
) -> Result<camel_auth::PermissionValueSource, CamelError> {
    let found: Vec<&str> = [
        yaml.literal.as_ref().map(|_| "literal"),
        yaml.header.as_ref().map(|_| "header"),
        yaml.property.as_ref().map(|_| "property"),
    ]
    .into_iter()
    .flatten()
    .collect();

    if found.len() != 1 {
        let found = if found.is_empty() {
            "none set".to_string()
        } else {
            found.join(", ")
        };
        return Err(CamelError::RouteError(format!(
            "security_policy permission {field} must specify exactly one of: literal, header, or property (set: {found})"
        )));
    }

    match (yaml.literal, yaml.header, yaml.property) {
        (Some(s), None, None) => Ok(camel_auth::PermissionValueSource::Literal(s)),
        (None, Some(h), None) => Ok(camel_auth::PermissionValueSource::Header(h)),
        (None, None, Some(p)) => Ok(camel_auth::PermissionValueSource::Property(p)),
        // Unreachable: exactly-one count enforced above.
        _ => unreachable!("exactly-one source count enforced above"),
    }
}

/// Whether `name` is a valid HTTP field token per RFC 9110 §5.6.2 `tchar`:
/// alphanumerics plus `!#$%&'*+-.^_`|~`, at least one char, no whitespace,
/// no colons, no separators.
pub(crate) fn valid_header_token(name: &str) -> bool {
    !name.is_empty()
        && name.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    '!' | '#'
                        | '$'
                        | '%'
                        | '&'
                        | '\''
                        | '*'
                        | '+'
                        | '-'
                        | '.'
                        | '^'
                        | '_'
                        | '`'
                        | '|'
                        | '~'
                )
        })
}

/// Parse and validate a route's raw `trace` block.
///
/// Shape failures name the route id and document path: non-map `trace`,
/// non-string map keys, unknown top-level keys, non-map `attributes`,
/// non-string attribute keys, and non-scalar attribute values. Duplicate raw
/// keys follow the loader's last-wins semantics (top-level keys and attribute
/// entries overwrite earlier values), and the resulting effective map is
/// validated through [`camel_api::validate_trace_attributes`] (count cap,
/// reserved keys before grammar, expression marker before length).
/// An absent block, an empty block, or an empty `attributes` map normalizes
/// to `None` ("no declaration").
fn parse_trace_block(
    route_id: &str,
    raw: Option<crate::route_ast::RouteDslRawValue>,
) -> Result<Option<BTreeMap<String, TraceAttributeValue>>, CamelError> {
    use crate::route_ast::RouteDslRawValue;

    let Some(raw) = raw else {
        return Ok(None);
    };
    let RouteDslRawValue::Map(entries) = raw else {
        return Err(CamelError::RouteError(format!(
            "route `{route_id}`: `trace` must be a map at `trace`"
        )));
    };
    let mut attributes_raw: Option<&RouteDslRawValue> = None;
    for (key, value) in &entries {
        let RouteDslRawValue::String(key) = key else {
            return Err(CamelError::RouteError(format!(
                "route `{route_id}`: `trace` map keys must be strings at `trace`"
            )));
        };
        if key != "attributes" {
            return Err(CamelError::RouteError(format!(
                "route `{route_id}`: unknown field `{key}` at `trace.{key}` (only `attributes` is accepted)"
            )));
        }
        attributes_raw = Some(value);
    }
    let Some(attributes_raw) = attributes_raw else {
        return Ok(None);
    };
    let RouteDslRawValue::Map(attribute_entries) = attributes_raw else {
        return Err(CamelError::RouteError(format!(
            "route `{route_id}`: `trace.attributes` must be a map at `trace.attributes`"
        )));
    };
    let mut effective: BTreeMap<String, &RouteDslRawValue> = BTreeMap::new();
    for (key, value) in attribute_entries {
        let RouteDslRawValue::String(key) = key else {
            return Err(CamelError::RouteError(format!(
                "route `{route_id}`: `trace.attributes` map keys must be strings at `trace.attributes`"
            )));
        };
        effective.insert(key.clone(), value);
    }
    if effective.is_empty() {
        return Ok(None);
    }
    let mut map = BTreeMap::new();
    for (key, value) in effective {
        let converted = match value {
            RouteDslRawValue::String(s) => TraceAttributeValue::String(s.clone()),
            RouteDslRawValue::Bool(b) => TraceAttributeValue::Bool(*b),
            RouteDslRawValue::Number(n) => TraceAttributeValue::Number(n.clone()),
            RouteDslRawValue::Null
            | RouteDslRawValue::NonFiniteNumber(_)
            | RouteDslRawValue::Seq(_)
            | RouteDslRawValue::Map(_) => {
                return Err(CamelError::RouteError(format!(
                    "route `{route_id}`: `trace.attributes.{key}` must be a scalar string, bool, or number at `trace.attributes.{key}`"
                )));
            }
        };
        map.insert(key, converted);
    }
    camel_api::validate_trace_attributes(route_id, &map).map_err(CamelError::TraceAttribute)?;
    Ok(Some(map))
}

pub(crate) fn route_dsl_to_declarative_route(
    route: RouteDslRoute,
    script_ctx: &ScriptLoadContext,
) -> Result<DeclarativeRoute, CamelError> {
    if route.id.is_empty() {
        return Err(CamelError::RouteError(
            "route 'id' must not be empty".into(),
        ));
    }

    if route.sequential && route.concurrent.is_some() {
        return Err(CamelError::RouteError(format!(
            "route '{}': cannot set both 'sequential' and 'concurrent'",
            route.id
        )));
    }

    let concurrency = if route.sequential {
        Some(DeclarativeConcurrency::Sequential)
    } else {
        route
            .concurrent
            .map(|max| DeclarativeConcurrency::Concurrent {
                max: if max == 0 { None } else { Some(max) },
            })
    };

    let error_handler = route
        .error_handler
        .map(|eh| -> Result<DeclarativeErrorHandler, CamelError> {
            let on_exceptions = eh
                .on_exceptions
                .map(|clauses| {
                    clauses
                        .into_iter()
                        .map(|clause| {
                            let steps = clause
                                .steps
                                .into_iter()
                                .map(|step| route_step_to_declarative_step(step, script_ctx))
                                .collect::<Result<Vec<_>, _>>()?;
                            Ok::<_, CamelError>(DeclarativeOnException {
                                code: clause.code,
                                kind: clause.kind,
                                message_contains: clause.message_contains,
                                status_range: clause.status_range,
                                retry: clause.retry.map(|retry| DeclarativeRedeliveryPolicy {
                                    max_attempts: retry.max_attempts,
                                    initial_delay_ms: retry.initial_delay_ms,
                                    multiplier: retry.multiplier,
                                    max_delay_ms: retry.max_delay_ms,
                                    jitter_factor: retry.jitter_factor,
                                }),
                                steps,
                                handled: clause.handled,
                                continued: clause.continued,
                                handled_by: clause.handled_by,
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()?;
            Ok(DeclarativeErrorHandler {
                dead_letter_channel: eh.dead_letter_channel,
                retry: eh.retry.map(|retry| DeclarativeRedeliveryPolicy {
                    max_attempts: retry.max_attempts,
                    initial_delay_ms: retry.initial_delay_ms,
                    multiplier: retry.multiplier,
                    max_delay_ms: retry.max_delay_ms,
                    jitter_factor: retry.jitter_factor,
                }),
                on_exceptions,
                use_original_message: eh.use_original_message,
            })
        })
        .transpose()?;

    let circuit_breaker = route
        .circuit_breaker
        .map(|cb| {
            if cb.failure_threshold == 0 {
                return Err(CamelError::RouteError(
                    "circuit_breaker: failure_threshold must be > 0".into(),
                ));
            }
            let fallback = cb
                .fallback
                .into_iter()
                .map(|step| route_step_to_declarative_step(step, script_ctx))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(DeclarativeCircuitBreaker {
                failure_threshold: cb.failure_threshold,
                open_duration_ms: cb.open_duration_ms,
                fallback,
            })
        })
        .transpose()?;

    let security_policy = route
        .security_policy
        .map(|sp| {
            let forms = [
                sp.roles.is_some(),
                sp.scopes.is_some(),
                sp.r#ref.is_some(),
                sp.wasm.is_some(),
                sp.permission.is_some(),
            ]
            .iter()
            .filter(|&&f| f)
            .count();
            if forms == 0 {
                return Err(CamelError::RouteError(
                    "security_policy must specify exactly one of: roles, scopes, ref, wasm, permission".into(),
                ));
            }
            if forms > 1 {
                return Err(CamelError::RouteError(
                    "security_policy must specify exactly one of: roles, scopes, ref, wasm, permission (multiple forms found)".into(),
                ));
            }
            if let Some(sources) = &sp.credential_sources {
                if sources.is_empty() {
                    return Err(CamelError::RouteError(
                        "security_policy credential_sources must not be empty".into(),
                    ));
                }
                for source in sources {
                    match source {
                        crate::route_ast::CredentialSourceDsl::AuthorizationHeader => {}
                        crate::route_ast::CredentialSourceDsl::QueryParam { param } => {
                            if param.trim().is_empty() {
                                return Err(CamelError::RouteError(
                                    "security_policy credential_sources query_param 'param' must not be empty".into(),
                                ));
                            }
                        }
                        crate::route_ast::CredentialSourceDsl::Cookie { name } => {
                            if name.trim().is_empty() {
                                return Err(CamelError::RouteError(
                                    "security_policy credential_sources cookie 'name' must not be empty".into(),
                                ));
                            }
                        }
                        crate::route_ast::CredentialSourceDsl::Header { name } => {
                            if !valid_header_token(name) {
                                return Err(CamelError::RouteError(format!(
                                    "security_policy credential_sources header 'name' is not a valid HTTP header name: {name:?}"
                                )));
                            }
                        }
                    }
                }
                if sp.roles.is_none() && sp.scopes.is_none() {
                    return Err(CamelError::RouteError(
                        "security_policy credential_sources is only valid with the roles or scopes form".into(),
                    ));
                }
            }
            if let Some(provider) = &sp.provider {
                if provider.trim().is_empty() {
                    return Err(CamelError::RouteError(
                        "security_policy provider must not be empty".into(),
                    ));
                }
                if sp.roles.is_none() && sp.scopes.is_none() {
                    return Err(CamelError::RouteError(
                        "security_policy provider is only valid with the roles or scopes form".into(),
                    ));
                }
            }
            if let Some(audiences) = &sp.audiences {
                if audiences.is_empty() {
                    return Err(CamelError::RouteError(
                        "security_policy audiences must not be empty".into(),
                    ));
                }
                if sp.roles.is_none() && sp.scopes.is_none() {
                    return Err(CamelError::RouteError(
                        "security_policy audiences is only valid with the roles or scopes form".into(),
                    ));
                }
            }
            if let Some(roles) = sp.roles {
                if roles.is_empty() {
                    return Err(CamelError::RouteError(
                        "security_policy roles must not be empty".into(),
                    ));
                }
                Ok(DeclarativeSecurityPolicy::Roles {
                    roles,
                    all_required: sp.all_required.unwrap_or(true),
                    credential_sources: sp.credential_sources,
                    provider: sp.provider,
                    audiences: sp.audiences,
                })
            } else if let Some(scopes) = sp.scopes {
                if scopes.is_empty() {
                    return Err(CamelError::RouteError(
                        "security_policy scopes must not be empty".into(),
                    ));
                }
                Ok(DeclarativeSecurityPolicy::Scopes {
                    scopes,
                    all_required: sp.all_required.unwrap_or(true),
                    credential_sources: sp.credential_sources,
                    provider: sp.provider,
                    audiences: sp.audiences,
                })
            } else if let Some(name) = sp.r#ref {
                if sp.all_required.is_some() {
                    return Err(CamelError::RouteError(
                        "security_policy all_required is not valid with ref form".into(),
                    ));
                }
                Ok(DeclarativeSecurityPolicy::Ref { name })
            } else if let Some(path) = sp.wasm {
                if sp.all_required.is_some() {
                    return Err(CamelError::RouteError(
                        "security_policy all_required is not valid with wasm form".into(),
                    ));
                }
                Ok(DeclarativeSecurityPolicy::Wasm {
                    path,
                    config: sp.config.unwrap_or_default(),
                })
            } else if let Some(perm) = sp.permission {
                if perm.policy.trim().is_empty() {
                    return Err(CamelError::RouteError(
                        "security_policy permission policy must not be empty".into(),
                    ));
                }
                if sp.all_required.is_some() {
                    return Err(CamelError::RouteError(
                        "security_policy all_required is not valid with permission form".into(),
                    ));
                }
                Ok(DeclarativeSecurityPolicy::Permission {
                    policy: perm.policy,
                    resource: perm
                        .resource
                        .map(|src| yaml_source_to_value_source("resource", src))
                        .transpose()?
                        .unwrap_or(camel_auth::PermissionValueSource::Header(
                            "x-resource".into(),
                        )),
                    action: perm
                        .action
                        .map(|src| yaml_source_to_value_source("action", src))
                        .transpose()?
                        .unwrap_or(camel_auth::PermissionValueSource::Header(
                            "x-action".into(),
                        )),
                    scopes: perm.scopes.unwrap_or_default(),
                    context: perm
                        .context
                        .map(|ctx| camel_auth::PermissionContextConfig {
                            include_headers: ctx.headers,
                            include_properties: ctx.properties,
                        })
                        .unwrap_or_default(),
                    cache_ttl_secs: perm.cache_ttl_secs,
                    cache_negative_ttl_secs: perm.cache_negative_ttl_secs,
                })
            } else {
                unreachable!("validated forms count above")
            }
        })
        .transpose()?;

    let unit_of_work = if route.on_complete.is_some() || route.on_failure.is_some() {
        Some(camel_api::UnitOfWorkConfig {
            on_complete: route.on_complete,
            on_failure: route.on_failure,
        })
    } else {
        None
    };

    let trace_attributes = parse_trace_block(&route.id, route.trace)?;

    let steps = route
        .steps
        .into_iter()
        .map(|step| route_step_to_declarative_step(step, script_ctx))
        .collect::<Result<Vec<_>, _>>()?;

    let from = merge_endpoint_uri(&route.from, route.parameters, script_ctx)?;

    Ok(DeclarativeRoute {
        from,
        route_id: route.id,
        auto_startup: route.auto_startup,
        startup_order: route.startup_order,
        concurrency,
        error_handler,
        circuit_breaker,
        security_policy,
        unit_of_work,
        steps,
        // Business-error-model Task 2.2: the seam carriage set by rest
        // lowering (plain-route YAML cannot author it — the
        // `#[serde(skip_deserializing)]` fence rejects the key).
        http_error_mapping: route.http_error_mapping,
        trace_attributes,
    })
}

/// Parse a `ResequenceCompletionYaml` into a `BatchCompletion`.
/// Exactly one of `size`, `timeout`, or `size_or_timeout` must be set.
fn parse_resequence_completion(
    c: &crate::route_ast::ResequenceCompletionYaml,
) -> Result<camel_api::resequencer::BatchCompletion, CamelError> {
    use camel_api::resequencer::BatchCompletion;
    match (c.size, c.timeout, &c.size_or_timeout) {
        (Some(s), None, None) => {
            if s == 0 {
                return Err(CamelError::ValidationError(
                    "resequence: batch completion size must be > 0".into(),
                ));
            }
            Ok(BatchCompletion::Size(s))
        }
        (None, Some(t), None) => {
            if t == 0 {
                return Err(CamelError::ValidationError(
                    "resequence: batch completion timeout must be > 0".into(),
                ));
            }
            Ok(BatchCompletion::Timeout(t))
        }
        (None, None, Some(v)) => {
            if v.len() != 2 {
                return Err(CamelError::ValidationError(format!(
                    "resequence: size_or_timeout must be [size, timeout_ms], got {} elements",
                    v.len()
                )));
            }
            let size = v[0] as usize;
            let timeout = v[1];
            if size == 0 || timeout == 0 {
                return Err(CamelError::ValidationError(
                    "resequence: both size and timeout in size_or_timeout must be > 0".into(),
                ));
            }
            Ok(BatchCompletion::SizeOrTimeout(size, timeout))
        }
        _ => Err(CamelError::ValidationError(
            "resequence: completion must specify exactly one of 'size', 'timeout', or 'size_or_timeout'".into(),
        )),
    }
}

fn parse_multicast_aggregation(s: &str) -> Result<MulticastAggregationDef, CamelError> {
    match s {
        "last_wins" => Ok(MulticastAggregationDef::LastWins),
        "collect_all" => Ok(MulticastAggregationDef::CollectAll),
        "original" => Ok(MulticastAggregationDef::Original),
        other => Err(CamelError::ValidationError(format!(
            "unknown aggregation strategy: {other}"
        ))),
    }
}

/// The redis endpoint query parameter naming a script file on disk.
const REDIS_SCRIPT_FILE_PARAM: &str = "scriptFile";

/// The redis URI schemes whose endpoints accept `script`/`scriptFile`.
///
/// Mirrors `RedisEndpointConfig::from_uri`, which parses script parameters for
/// BOTH the plain schemes and the sentinel schemes (the sentinel pair fails
/// closed at endpoint build when the component's `sentinel` feature is off).
/// Every scheme listed here must get the same route-relative anchoring.
const REDIS_SCRIPT_SCHEMES: [&str; 4] = ["redis", "rediss", "redis-sentinel", "rediss-sentinel"];

/// Merge a raw endpoint URI with its `parameters:` map into the canonical
/// merged URI, then resolve a redis `scriptFile` against the route document.
///
/// An empty map passes the raw URI through byte-identical (no parse/render
/// round-trip), preserving existing routes exactly. A non-empty map goes
/// through [`EndpointUri`]'s fail-closed merge; duplicate keys across the
/// query and the map surface as `CamelError::EndpointUri` (its `Display`
/// names the offending key). Template substitution already ran before
/// parsing, so the merge sees the substituted value.
fn merge_endpoint_uri(
    raw_uri: &str,
    params: BTreeMap<String, String>,
    script_ctx: &ScriptLoadContext,
) -> Result<String, CamelError> {
    let merged = if params.is_empty() {
        raw_uri.to_string()
    } else {
        EndpointUri::try_from_uri_and_params(raw_uri, params)
            .map(|uri| uri.to_canonical_string())
            .map_err(CamelError::EndpointUri)?
    };
    resolve_endpoint_script_file(&merged, script_ctx)
}

/// Resolve a redis endpoint's `scriptFile` path BEFORE the endpoint is built.
///
/// The value is a filesystem path authored in the route document, so it
/// follows the `source_file` rules: relative paths join the route file's
/// directory (`script_ctx.base_dir`), absolute paths stay as-is, and no
/// multi-directory guessing happens. Reading the file here (rather than only
/// rewriting the URI) records it in `script_ctx`, so the watch registry and
/// the document source hash see it exactly like a script `source_file`.
///
/// Non-redis URIs, URIs without `scriptFile`, and absolute paths already
/// reachable by the component pass through unchanged. Every scheme the
/// component accepts script parameters on is treated as redis:
/// `redis`, `rediss`, and the two sentinel schemes (the sentinel pair fails
/// closed at endpoint build when the feature is off, but the path anchoring
/// must still happen at route load).
fn resolve_endpoint_script_file(
    uri: &str,
    script_ctx: &ScriptLoadContext,
) -> Result<String, CamelError> {
    let Some(colon) = uri.find(':') else {
        return Ok(uri.to_string());
    };
    if !REDIS_SCRIPT_SCHEMES.contains(&&uri[..colon]) {
        return Ok(uri.to_string());
    }
    let Some((_, query)) = uri[colon..].split_once('?') else {
        return Ok(uri.to_string());
    };
    let pairs = camel_endpoint::raw_query_pairs(query)?;
    if !pairs.iter().any(|(key, _)| key == REDIS_SCRIPT_FILE_PARAM) {
        return Ok(uri.to_string());
    }
    // The component consumes the DECODED value, so resolve the decoded one.
    let parsed = camel_endpoint::parse_uri(uri)?;
    let Some(raw_value) = parsed.params.get(REDIS_SCRIPT_FILE_PARAM) else {
        return Ok(uri.to_string());
    };
    let resolved = resolve_redis_script_path(raw_value, script_ctx)?;
    let encoded = encode_uri_value(&resolved.to_string_lossy());

    // Splice the encoded value over the authored value span only: every other
    // query byte — `&` separators, empty segments, a trailing `&` — survives
    // exactly as written.
    let Some((_, span)) = pairs.iter().find(|(key, _)| key == REDIS_SCRIPT_FILE_PARAM) else {
        return Ok(uri.to_string());
    };
    let span_start = span.as_ptr() as usize - query.as_ptr() as usize;
    // `pairs` holds `key=value` spans; `parse_uri` already rejected bare keys,
    // so the separator is present. `authored_key` keeps any authored key
    // percent-encoding byte-for-byte.
    let Some((authored_key, _)) = span.split_once('=') else {
        return Ok(uri.to_string());
    };
    let value_start = span_start + authored_key.len() + 1;
    let value_end = span_start + span.len();

    let prefix_len = uri.len() - query.len();
    let mut rebuilt = String::with_capacity(prefix_len + query.len() + encoded.len());
    rebuilt.push_str(&uri[..prefix_len]);
    rebuilt.push_str(&query[..value_start]);
    rebuilt.push_str(&encoded);
    rebuilt.push_str(&query[value_end..]);
    Ok(rebuilt)
}

/// Resolve and read a redis `scriptFile` value, recording the contents under
/// the canonicalized path. A read failure names the resolved path.
fn resolve_redis_script_path(
    raw: &str,
    script_ctx: &ScriptLoadContext,
) -> Result<PathBuf, CamelError> {
    if raw.trim().is_empty() {
        return Err(CamelError::RouteError(
            "redis endpoint `scriptFile` must not be empty".into(),
        ));
    }
    let resolved = script_ctx.resolve(raw)?;
    let contents = camel_api::read_script_source(&resolved)?;
    script_ctx.record(resolved.clone(), contents);
    Ok(resolved)
}

/// Percent-encode a filesystem path for a Camel URI query value.
///
/// Deliberately stricter than `camel_api::endpoint_uri`'s param renderer,
/// which leaves `(`, `)` and multi-byte UTF-8 verbatim. That set is a syntax
/// hazard here: a path containing `RAW(` makes `camel_endpoint`'s scanner
/// swallow the following `&`-separated pairs into the filename, and any
/// non-ASCII byte panics the byte-indexed scanner. Only RFC 3986 unreserved
/// bytes plus `/` and `:` pass through; everything else — `&`, `=`, `%`, `#`,
/// `?`, `+`, space, parentheses, and every non-ASCII UTF-8 byte — is encoded
/// as uppercase `%XX`, so the value round-trips through `parse_uri` as ONE
/// opaque value.
fn encode_uri_value(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                out.push(char::from(byte));
            }
            _ => {
                out.push('%');
                out.push(char::from(HEX[usize::from(byte >> 4)]));
                out.push(char::from(HEX[usize::from(byte & 0x0F)]));
            }
        }
    }
    out
}

/// Combine the full-form `config.parameters` map with the step-level
/// `parameters` map. A key declared in both maps fails closed with the
/// duplicate-key error naming the first colliding key (BTreeMap iteration
/// order = the smallest colliding key); disjoint maps merge.
fn combine_params(
    config: BTreeMap<String, String>,
    step: BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, CamelError> {
    let mut merged = config;
    for key in step.keys() {
        if merged.contains_key(key) {
            return Err(CamelError::EndpointUri(EndpointUriError::DuplicateKey {
                key: key.clone(),
            }));
        }
    }
    merged.extend(step);
    Ok(merged)
}

pub(crate) fn route_step_to_declarative_step(
    step: RouteDslStep,
    script_ctx: &ScriptLoadContext,
) -> Result<DeclarativeStep, CamelError> {
    match step {
        RouteDslStep::To(ToStep { to, parameters }) => {
            if to.trim().is_empty() {
                return Err(CamelError::RouteError("to: URI must not be empty".into()));
            }
            let uri = merge_endpoint_uri(&to, parameters, script_ctx)?;
            Ok(DeclarativeStep::To(ToStepDef::new(uri)))
        }
        RouteDslStep::WireTap(WireTapStep {
            wire_tap,
            parameters,
        }) => {
            if wire_tap.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "wire_tap: URI must not be empty".into(),
                ));
            }
            let uri = merge_endpoint_uri(&wire_tap, parameters, script_ctx)?;
            Ok(DeclarativeStep::WireTap(WireTapStepDef { uri }))
        }
        RouteDslStep::Stop(StopStep { stop }) => {
            if stop {
                Ok(DeclarativeStep::Stop)
            } else {
                Err(CamelError::RouteError(
                    "'stop: false' is invalid; remove the step or use 'stop: true'".into(),
                ))
            }
        }
        RouteDslStep::StreamCache(step) => {
            let threshold = match step.stream_cache {
                StreamCacheBody::Enabled(true) => None,
                StreamCacheBody::Enabled(false) => {
                    return Err(CamelError::RouteError(
                        "'stream_cache: false' is invalid; remove the step or use 'stream_cache: true'"
                            .into(),
                    ));
                }
                StreamCacheBody::Config(config) => config.threshold,
            };
            Ok(DeclarativeStep::StreamCache(StreamCacheStepDef {
                threshold,
            }))
        }
        RouteDslStep::Log(LogStep { log }) => {
            let (message_data, level_result): (
                crate::route_ast::LogMessageData,
                Result<LogLevelDef, CamelError>,
            ) = match log {
                crate::route_ast::LogBody::Message(message) => (
                    crate::route_ast::LogMessageData::Literal(message),
                    Ok(LogLevelDef::Info),
                ),
                crate::route_ast::LogBody::Config(config) => {
                    let level_result: Result<LogLevelDef, CamelError> =
                        match config.level.as_deref().unwrap_or("info") {
                            "trace" => Ok(LogLevelDef::Trace),
                            "debug" => Ok(LogLevelDef::Debug),
                            "info" => Ok(LogLevelDef::Info),
                            "warn" => Ok(LogLevelDef::Warn),
                            "error" => Ok(LogLevelDef::Error),
                            other => Err(CamelError::RouteError(format!(
                                "unsupported log level `{other}`"
                            ))),
                        };
                    (config.message, level_result)
                }
            };
            let (message, level) = match message_data {
                // A bare string like `log: "Got ${body}"` is always evaluated as Simple Language,
                // matching Apache Camel behaviour: the message field "uses simple language".
                crate::route_ast::LogMessageData::Literal(s) => {
                    let level = level_result?;
                    (
                        ValueSourceDef::Expression(LanguageExpressionDef {
                            language: "simple".to_string(),
                            source: s,
                        }),
                        level,
                    )
                }
                crate::route_ast::LogMessageData::Expr(expr) => {
                    if let Some(None) = expr.value {
                        return Err(CamelError::RouteError(
                            "log.message: `value: null` is not a valid log message value; set `value` to a string or remove it".into(),
                        ));
                    }
                    let level = level_result?;
                    (
                        parse_value_source(
                            expr.value.flatten().map(serde_json::Value::String),
                            ExprSourceArgs {
                                language: expr.language,
                                source: expr.source,
                                source_file: expr.source_file,
                                simple: expr.simple,
                                rhai: expr.rhai,
                                jsonpath: expr.jsonpath,
                                xpath: expr.xpath,
                                js: expr.js,
                                minijinja: expr.minijinja,
                                context: "log.message",
                            },
                            script_ctx,
                        )?,
                        level,
                    )
                }
            };
            Ok(DeclarativeStep::Log(LogStepDef { message, level }))
        }
        RouteDslStep::SetHeader(SetHeaderStep { set_header }) => {
            if set_header.key.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "set_header: key must not be empty".into(),
                ));
            }
            let value = parse_value_source(
                set_header.value,
                ExprSourceArgs {
                    language: set_header.language,
                    source: set_header.source,
                    source_file: set_header.source_file,
                    simple: set_header.simple,
                    rhai: set_header.rhai,
                    jsonpath: set_header.jsonpath,
                    xpath: set_header.xpath,
                    js: set_header.js,
                    minijinja: set_header.minijinja,
                    context: "set_header",
                },
                script_ctx,
            )?;
            Ok(DeclarativeStep::SetHeader(SetHeaderStepDef {
                key: set_header.key,
                value,
            }))
        }
        RouteDslStep::Throw(ThrowStep { throw }) => {
            let code = throw.code.unwrap_or_default();
            if code.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "throw: code must not be empty".into(),
                ));
            }
            let kind = match throw.kind {
                Some(kind) => {
                    if kind.trim().is_empty() {
                        return Err(CamelError::RouteError(
                            "throw: kind must not be empty".into(),
                        ));
                    }
                    Some(kind.trim().to_string())
                }
                None => None,
            };
            if let Some(data) = throw.data.as_ref()
                && !data.is_object()
            {
                return Err(CamelError::RouteError(
                    "throw: data must be a JSON object".into(),
                ));
            }
            let message = throw.message.map(|source| {
                ValueSourceDef::Expression(LanguageExpressionDef {
                    language: "simple".to_string(),
                    source,
                })
            });
            Ok(DeclarativeStep::Throw(ThrowStepDef {
                code: code.trim().to_string(),
                kind,
                message,
                data: throw.data,
            }))
        }
        RouteDslStep::RemoveHeader(RemoveHeaderStep { remove_header }) => {
            if remove_header.key.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "remove_header: key must not be empty".into(),
                ));
            }
            Ok(DeclarativeStep::RemoveHeader(RemoveHeaderStepDef {
                key: remove_header.key,
            }))
        }
        RouteDslStep::SetProperty(SetPropertyStep { set_property }) => {
            if set_property.name.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "set_property: key must not be empty".into(),
                ));
            }
            let value = parse_value_source(
                set_property.value,
                ExprSourceArgs {
                    language: set_property.language,
                    source: set_property.source,
                    source_file: set_property.source_file,
                    simple: set_property.simple,
                    rhai: set_property.rhai,
                    jsonpath: set_property.jsonpath,
                    xpath: set_property.xpath,
                    js: set_property.js,
                    minijinja: set_property.minijinja,
                    context: "set_property",
                },
                script_ctx,
            )?;
            Ok(DeclarativeStep::SetProperty(SetPropertyStepDef {
                key: set_property.name,
                value,
            }))
        }
        RouteDslStep::SetBody(SetBodyStep { set_body }) => {
            let value = match set_body {
                SetBodyData::Literal(value) => literal_value_source(value, "set_body")?,
                SetBodyData::Config(SetBodyConfig {
                    value,
                    language,
                    source,
                    source_file,
                    simple,
                    rhai,
                    jsonpath,
                    xpath,
                    js,
                    minijinja,
                }) => parse_value_source(
                    value,
                    ExprSourceArgs {
                        language,
                        source,
                        source_file,
                        simple,
                        rhai,
                        jsonpath,
                        xpath,
                        js,
                        minijinja,
                        context: "set_body",
                    },
                    script_ctx,
                )?,
            };
            Ok(DeclarativeStep::SetBody(SetBodyStepDef { value }))
        }
        RouteDslStep::Transform(TransformStep { transform }) => {
            let value = match transform {
                SetBodyData::Literal(value) => literal_value_source(value, "transform")?,
                SetBodyData::Config(SetBodyConfig {
                    value,
                    language,
                    source,
                    source_file,
                    simple,
                    rhai,
                    jsonpath,
                    xpath,
                    js,
                    minijinja,
                }) => parse_value_source(
                    value,
                    ExprSourceArgs {
                        language,
                        source,
                        source_file,
                        simple,
                        rhai,
                        jsonpath,
                        xpath,
                        js,
                        minijinja,
                        context: "transform",
                    },
                    script_ctx,
                )?,
            };
            Ok(DeclarativeStep::SetBody(SetBodyStepDef { value }))
        }
        RouteDslStep::Script(ScriptStep { script }) => {
            // `ScriptData` is built by serde, so the script step never flows
            // through `parse_language_expression` — resolve it here.
            let expression = resolve_script_expression(
                ExprSourceArgs {
                    language: script.language,
                    source: script.source,
                    source_file: script.source_file,
                    simple: None,
                    rhai: None,
                    jsonpath: None,
                    xpath: None,
                    js: script.js,
                    minijinja: script.minijinja,
                    context: "script",
                },
                script_ctx,
            )?;
            Ok(DeclarativeStep::Script(ScriptStepDef { expression }))
        }
        RouteDslStep::Filter(FilterStep { filter }) => {
            let predicate = parse_predicate_block(&filter, "filter", script_ctx)?;
            let steps = filter
                .steps
                .into_iter()
                .map(|step| route_step_to_declarative_step(step, script_ctx))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(DeclarativeStep::Filter(crate::model::FilterStepDef {
                predicate,
                steps,
            }))
        }
        RouteDslStep::Function(FunctionStep { function: data }) => {
            if data.runtime.is_empty() {
                return Err(CamelError::RouteError(
                    "function: 'runtime' must not be empty".into(),
                ));
            }
            if data.source.is_empty() {
                return Err(CamelError::RouteError(
                    "function: 'source' must not be empty".into(),
                ));
            }
            if let Some(t) = data.timeout_ms
                && t == 0
            {
                return Err(CamelError::RouteError(
                    "function: 'timeout_ms' must be greater than 0".into(),
                ));
            }
            if data.runtime != "deno" {
                return Err(CamelError::RouteError(format!(
                    "function: unsupported runtime '{}'. Supported runtimes: [\"deno\"]",
                    data.runtime
                )));
            }
            Ok(DeclarativeStep::Function(crate::model::FunctionStepDef {
                runtime: data.runtime,
                source: data.source,
                timeout_ms: data.timeout_ms,
            }))
        }
        RouteDslStep::Choice(ChoiceStep {
            choice: ChoiceData { when, otherwise },
        }) => {
            let whens = when
                .into_iter()
                .map(|block| {
                    let predicate = parse_predicate_block(&block, "choice.when", script_ctx)?;
                    let steps = block
                        .steps
                        .into_iter()
                        .map(|step| route_step_to_declarative_step(step, script_ctx))
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(WhenStepDef { predicate, steps })
                })
                .collect::<Result<Vec<_>, CamelError>>()?;

            let otherwise = match otherwise {
                Some(steps) => Some(
                    steps
                        .into_iter()
                        .map(|step| route_step_to_declarative_step(step, script_ctx))
                        .collect::<Result<Vec<_>, _>>()?,
                ),
                None => None,
            };

            Ok(DeclarativeStep::Choice(ChoiceStepDef { whens, otherwise }))
        }
        RouteDslStep::Split(SplitStep { split }) => {
            let expression = if split.streaming {
                let stream_cfg = split.stream.unwrap_or_default();
                let config = StreamSplitConfig {
                    format: match stream_cfg.format.as_deref() {
                        Some("ndjson") => StreamSplitFormat::Ndjson,
                        Some("lines") => StreamSplitFormat::Lines,
                        Some("chunks") => StreamSplitFormat::Chunks,
                        Some("zip") => StreamSplitFormat::Zip,
                        Some("tar") => StreamSplitFormat::Tar,
                        Some("tar.gz") => StreamSplitFormat::TarGz,
                        Some("mime") => StreamSplitFormat::Mime,
                        Some("auto") | None => StreamSplitFormat::Auto,
                        Some(other) => {
                            return Err(CamelError::RouteError(format!(
                                "unsupported stream.format '{other}'"
                            )));
                        }
                    },
                    max_record_bytes: stream_cfg.max_record_bytes.unwrap_or(1024 * 1024),
                    batch_size: stream_cfg.batch_size.unwrap_or(1),
                    chunk_size: stream_cfg.chunk_size,
                    max_parts: stream_cfg.max_parts,
                    max_part_size: stream_cfg.max_part_size,
                    content_types: stream_cfg.content_types,
                    include_origin: true,
                };
                config.validate()?;
                SplitExpressionDef::Stream(config)
            } else {
                match split.expression {
                    None => SplitExpressionDef::BodyLines,
                    Some(SplitExpressionYaml::Simple(s)) => match s.as_str() {
                        "body_lines" | "lines" => SplitExpressionDef::BodyLines,
                        "body_json_array" | "json_array" => SplitExpressionDef::BodyJsonArray,
                        other => {
                            return Err(CamelError::RouteError(format!(
                                "unsupported split.expression `{other}`"
                            )));
                        }
                    },
                    Some(SplitExpressionYaml::Config(SplitExpressionConfig {
                        language,
                        source,
                        source_file,
                        simple,
                        rhai,
                        jsonpath,
                        xpath,
                        js,
                        minijinja,
                    })) => {
                        let expr = parse_language_expression(
                            ExprSourceArgs {
                                language,
                                source,
                                source_file,
                                simple,
                                rhai,
                                jsonpath,
                                xpath,
                                js,
                                minijinja,
                                context: "split.expression",
                            },
                            script_ctx,
                        )?;
                        SplitExpressionDef::Language(expr)
                    }
                }
            };

            let aggregation = match split.aggregation.as_str() {
                "last_wins" => SplitAggregationDef::LastWins,
                "collect_all" => SplitAggregationDef::CollectAll,
                "original" => SplitAggregationDef::Original,
                other => {
                    return Err(CamelError::RouteError(format!(
                        "unsupported split.aggregation `{other}`"
                    )));
                }
            };

            let steps = split
                .steps
                .into_iter()
                .map(|step| route_step_to_declarative_step(step, script_ctx))
                .collect::<Result<Vec<_>, _>>()?;

            Ok(DeclarativeStep::Split(SplitStepDef {
                expression,
                aggregation,
                parallel: split.parallel,
                parallel_limit: split.parallel_limit,
                trace_item_threshold: split.trace_item_threshold,
                stop_on_exception: split.stop_on_exception,
                steps,
            }))
        }
        RouteDslStep::Aggregate(AggregateStep { aggregate }) => {
            let strategy = match aggregate.strategy.as_str() {
                "collect_all" => AggregateStrategyDef::CollectAll,
                other => {
                    return Err(CamelError::RouteError(format!(
                        "unsupported aggregate.strategy `{other}`"
                    )));
                }
            };

            let completion_predicate = aggregate
                .completion_predicate
                .map(|block| {
                    parse_predicate_block(&block, "aggregate.completion_predicate", script_ctx)
                })
                .transpose()?;

            Ok(DeclarativeStep::Aggregate(AggregateStepDef {
                header: aggregate.header,
                correlation_key: aggregate.correlation_key,
                completion_size: aggregate.completion_size,
                completion_timeout_ms: aggregate.completion_timeout_ms,
                completion_predicate,
                strategy,
                max_buckets: aggregate.max_buckets,
                max_bucket_size: aggregate.max_bucket_size,
                bucket_ttl_ms: aggregate.bucket_ttl_ms,
                force_completion_on_stop: aggregate.force_completion_on_stop,
                discard_on_timeout: aggregate.discard_on_timeout,
            }))
        }
        RouteDslStep::Multicast(MulticastStep { multicast }) => {
            let aggregation = parse_multicast_aggregation(multicast.aggregation.as_str())?;

            let steps = multicast
                .steps
                .into_iter()
                .map(|step| route_step_to_declarative_step(step, script_ctx))
                .collect::<Result<Vec<_>, _>>()?;

            Ok(DeclarativeStep::Multicast(MulticastStepDef {
                steps,
                parallel: multicast.parallel,
                parallel_limit: multicast.parallel_limit,
                stop_on_exception: multicast.stop_on_exception,
                timeout_ms: multicast.timeout_ms,
                aggregation,
            }))
        }
        RouteDslStep::Transacted(TransactedStep { transacted }) => {
            if transacted.datasource.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "transacted: 'datasource' must not be empty".into(),
                ));
            }
            let datasource = transacted.datasource;
            let steps = transacted
                .steps
                .into_iter()
                .map(|step| route_step_to_declarative_step(step, script_ctx))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(DeclarativeStep::Transacted(TransactedStepDef {
                datasource,
                steps,
            }))
        }
        // ponytail: scatter_gather is pure DSL sugar over Multicast — lowers directly,
        // no new DeclarativeStep variant, no new processor.
        RouteDslStep::ScatterGather(step) => {
            let aggregation =
                parse_multicast_aggregation(step.scatter_gather.aggregation.as_str())?;

            if step.scatter_gather.endpoints.is_empty() {
                return Err(CamelError::ValidationError(
                    "scatter_gather requires at least one endpoint".into(),
                ));
            }

            let steps: Vec<DeclarativeStep> = step
                .scatter_gather
                .endpoints
                .into_iter()
                .map(|endpoint| {
                    if endpoint.trim().is_empty() {
                        return Err(CamelError::RouteError(
                            "scatter_gather: endpoint URI must not be empty".into(),
                        ));
                    }
                    let uri = merge_endpoint_uri(&endpoint, BTreeMap::new(), script_ctx)?;
                    Ok(DeclarativeStep::To(ToStepDef::new(uri)))
                })
                .collect::<Result<Vec<_>, _>>()?;

            Ok(DeclarativeStep::Multicast(MulticastStepDef {
                steps,
                parallel: true,
                parallel_limit: None,
                stop_on_exception: false,
                timeout_ms: None,
                aggregation,
            }))
        }
        RouteDslStep::ConvertBodyTo(step) => {
            let def = match step.convert_body_to.to_lowercase().as_str() {
                "text" => BodyTypeDef::Text,
                "json" => BodyTypeDef::Json,
                "bytes" => BodyTypeDef::Bytes,
                "xml" => BodyTypeDef::Xml,
                "empty" => BodyTypeDef::Empty,
                other => {
                    return Err(CamelError::RouteError(format!(
                        "unknown convert_body_to target: '{}'. Expected: text, json, bytes, xml, empty",
                        other
                    )));
                }
            };
            Ok(DeclarativeStep::ConvertBodyTo(def))
        }
        RouteDslStep::Marshal(MarshalStep { marshal, config }) => {
            if marshal.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "marshal: format must not be empty".into(),
                ));
            }
            Ok(DeclarativeStep::Marshal(DataFormatDef {
                format: marshal,
                schema: None,
                config,
                request_borne: false,
            }))
        }
        RouteDslStep::ResponseMarshal(MarshalStep { marshal, config }) => {
            if marshal.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "marshal: format must not be empty".into(),
                ));
            }
            Ok(DeclarativeStep::ResponseMarshal(DataFormatDef {
                format: marshal,
                schema: None,
                config,
                request_borne: false,
            }))
        }
        RouteDslStep::Unmarshal(UnmarshalStep {
            unmarshal,
            schema,
            config,
            request_borne,
        }) => {
            if unmarshal.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "unmarshal: format must not be empty".into(),
                ));
            }
            Ok(DeclarativeStep::Unmarshal(DataFormatDef {
                format: unmarshal,
                schema,
                config,
                request_borne,
            }))
        }
        RouteDslStep::Bean(BeanStep {
            bean: BeanStepData { name, method },
        }) => {
            if name.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "bean: name must not be empty".into(),
                ));
            }
            Ok(DeclarativeStep::Bean(BeanStepDef::new(name, method)))
        }
        RouteDslStep::DynamicRouter(DynamicRouterStep {
            dynamic_router:
                DynamicRouterData {
                    language,
                    source,
                    source_file,
                    simple,
                    rhai,
                    js,
                    minijinja,
                    uri_delimiter,
                    cache_size,
                    ignore_invalid_endpoints,
                    max_iterations,
                },
        }) => {
            let expression = parse_language_expression(
                ExprSourceArgs {
                    language,
                    source,
                    source_file,
                    simple,
                    rhai,
                    jsonpath: None,
                    xpath: None,
                    js,
                    minijinja,
                    context: "dynamic_router",
                },
                script_ctx,
            )?;
            Ok(DeclarativeStep::DynamicRouter(DynamicRouterStepDef {
                expression,
                uri_delimiter,
                cache_size,
                ignore_invalid_endpoints,
                max_iterations,
            }))
        }
        RouteDslStep::LoadBalance(LoadBalanceStep {
            load_balance:
                LoadBalanceData {
                    strategy,
                    distribution_ratio,
                    steps,
                },
        }) => {
            let strategy = match strategy.as_str() {
                "round_robin" => LoadBalanceStrategyDef::RoundRobin,
                "random" => LoadBalanceStrategyDef::Random,
                "failover" => LoadBalanceStrategyDef::Failover,
                "weighted" => {
                    let ratio = distribution_ratio.ok_or_else(|| {
                        CamelError::RouteError(
                            "weighted strategy requires distribution_ratio (e.g. \"4,2,1\")".into(),
                        )
                    })?;
                    LoadBalanceStrategyDef::Weighted {
                        distribution_ratio: ratio,
                    }
                }
                other => {
                    return Err(CamelError::RouteError(format!(
                        "unsupported load_balance.strategy `{other}`"
                    )));
                }
            };
            let steps = steps
                .into_iter()
                .map(|step| route_step_to_declarative_step(step, script_ctx))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(DeclarativeStep::LoadBalance(LoadBalanceStepDef {
                strategy,
                steps,
            }))
        }
        RouteDslStep::RoutingSlip(RoutingSlipStep {
            routing_slip:
                RoutingSlipData {
                    language,
                    source,
                    source_file,
                    simple,
                    rhai,
                    js,
                    minijinja,
                    uri_delimiter,
                    cache_size,
                    ignore_invalid_endpoints,
                    max_hops,
                },
        }) => {
            let expression = parse_language_expression(
                ExprSourceArgs {
                    language,
                    source,
                    source_file,
                    simple,
                    rhai,
                    jsonpath: None,
                    xpath: None,
                    js,
                    minijinja,
                    context: "routing_slip",
                },
                script_ctx,
            )?;
            Ok(DeclarativeStep::RoutingSlip(RoutingSlipStepDef {
                expression,
                uri_delimiter,
                cache_size,
                ignore_invalid_endpoints,
                max_hops,
            }))
        }
        RouteDslStep::RecipientList(RecipientListStep {
            recipient_list:
                RecipientListData {
                    language,
                    source,
                    source_file,
                    simple,
                    rhai,
                    js,
                    minijinja,
                    delimiter,
                    parallel,
                    parallel_limit,
                    stop_on_exception,
                    strategy,
                },
        }) => {
            let expression = parse_language_expression(
                ExprSourceArgs {
                    language,
                    source,
                    source_file,
                    simple,
                    rhai,
                    jsonpath: None,
                    xpath: None,
                    js,
                    minijinja,
                    context: "recipient_list",
                },
                script_ctx,
            )?;
            let aggregation = match strategy.as_deref() {
                None => MulticastAggregationDef::LastWins,
                Some(s) => parse_multicast_aggregation(s)?,
            };
            Ok(DeclarativeStep::RecipientList(RecipientListStepDef {
                expression,
                delimiter,
                parallel,
                parallel_limit,
                stop_on_exception,
                aggregation,
            }))
        }
        RouteDslStep::Throttle(ThrottleStep {
            throttle:
                ThrottleData {
                    max_requests,
                    period_secs,
                    strategy,
                    steps,
                },
        }) => {
            let strategy = match strategy.as_deref() {
                None | Some("delay") => ThrottleStrategyDef::Delay,
                Some("reject") => ThrottleStrategyDef::Reject,
                Some("drop") => ThrottleStrategyDef::Drop,
                Some(other) => {
                    return Err(CamelError::RouteError(format!(
                        "unsupported throttle.strategy `{other}`"
                    )));
                }
            };
            let steps = steps
                .into_iter()
                .map(|step| route_step_to_declarative_step(step, script_ctx))
                .collect::<Result<Vec<_>, _>>()?;
            if max_requests == 0 {
                return Err(CamelError::RouteError(
                    "throttle: max_requests must be > 0".into(),
                ));
            }
            Ok(DeclarativeStep::Throttle(ThrottleStepDef {
                max_requests,
                period_ms: period_secs.saturating_mul(1000),
                strategy,
                steps,
            }))
        }
        RouteDslStep::Delay(DelayStep { delay }) => {
            let (delay_ms, dynamic_header) = match delay {
                DelayBody::Short(ms) => (ms, None),
                DelayBody::Full(cfg) => (cfg.delay_ms, cfg.dynamic_header),
            };
            if delay_ms == 0 {
                return Err(CamelError::RouteError("delay: delay_ms must be > 0".into()));
            }
            Ok(DeclarativeStep::Delay(DelayStepDef {
                delay_ms,
                dynamic_header,
            }))
        }
        RouteDslStep::Loop(LoopStep { loop_data }) => {
            let (count, while_predicate, steps, max_iterations) = match loop_data {
                LoopData::Count(n) => (Some(n), None, vec![], None),
                LoopData::Full(cfg) => {
                    let predicate = match &cfg.while_expr {
                        Some(expr) => Some(parse_loop_while_expr(expr, "loop.while", script_ctx)?),
                        None => None,
                    };
                    let sub_steps = cfg
                        .steps
                        .into_iter()
                        .map(|step| route_step_to_declarative_step(step, script_ctx))
                        .collect::<Result<Vec<_>, _>>()?;
                    (cfg.count, predicate, sub_steps, cfg.max_iterations)
                }
            };
            Ok(DeclarativeStep::Loop(LoopStepDef {
                count,
                while_predicate,
                steps,
                max_iterations,
            }))
        }
        RouteDslStep::Validate(ValidateStep { validate }) => {
            let expr = LanguageExpressionDef {
                language: "simple".into(),
                source: validate,
            };
            Ok(DeclarativeStep::Validate(ValidateStepDef {
                predicate: expr,
            }))
        }
        RouteDslStep::Enrich(EnrichStep { enrich, parameters }) => {
            let (uri, strategy, config_params) = unpack_enrich_body(enrich)?;
            let params = combine_params(config_params, parameters)?;
            let uri = merge_endpoint_uri(&uri, params, script_ctx)?;
            Ok(DeclarativeStep::Enrich(EnrichStepDef {
                uri,
                strategy,
                timeout_ms: None,
            }))
        }
        RouteDslStep::PollEnrich(PollEnrichStep {
            poll_enrich,
            parameters,
        }) => {
            let (uri, strategy, timeout, config_params) = unpack_poll_enrich_body(poll_enrich)?;
            let params = combine_params(config_params, parameters)?;
            let uri = merge_endpoint_uri(&uri, params, script_ctx)?;
            Ok(DeclarativeStep::PollEnrich(EnrichStepDef {
                uri,
                strategy,
                timeout_ms: timeout,
            }))
        }
        RouteDslStep::IdempotentConsumer(IdempotentConsumerStep {
            idempotent_consumer: body,
        }) => {
            if body.repository.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "idempotent_consumer: 'repository' must not be empty".into(),
                ));
            }
            if body.expression.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "idempotent_consumer: 'expression' must not be empty".into(),
                ));
            }
            let steps = body
                .steps
                .into_iter()
                .map(|step| route_step_to_declarative_step(step, script_ctx))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(DeclarativeStep::IdempotentConsumer(
                IdempotentConsumerStepDef {
                    repository: body.repository,
                    expression: LanguageExpressionDef {
                        language: "simple".into(),
                        source: body.expression,
                    },
                    steps,
                    eager: body.eager,
                    remove_on_failure: body.remove_on_failure,
                    on_missing_key: body.on_missing_key,
                    namespace: body.namespace,
                    reservation_ttl: body.reservation_ttl,
                },
            ))
        }
        RouteDslStep::Cache(CacheStep { cache }) => {
            let (repository, key, ttl, max_entry_bytes, coalesce_misses, on_miss_steps) =
                match cache {
                    CacheBody::Uri(repo) => (Some(repo), String::new(), None, None, None, vec![]),
                    CacheBody::Full(cfg) => (
                        cfg.repository,
                        cfg.key,
                        cfg.ttl,
                        cfg.max_entry_bytes,
                        cfg.coalesce_misses,
                        cfg.on_miss,
                    ),
                };
            if key.trim().is_empty() {
                return Err(CamelError::ValidationError(
                    "cache: key is required for full form (use cache: <repository> for shorthand or cache: { key: ... } for full)".into(),
                ));
            }
            let on_miss = on_miss_steps
                .into_iter()
                .map(|step| route_step_to_declarative_step(step, script_ctx))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(DeclarativeStep::Cache(CacheStepDef {
                repository,
                key: LanguageExpressionDef {
                    language: "simple".into(),
                    source: key,
                },
                ttl,
                max_entry_bytes,
                coalesce_misses: coalesce_misses.unwrap_or(false),
                on_miss,
            }))
        }
        RouteDslStep::CacheInvalidate(CacheInvalidateStep {
            cache_invalidate: body,
        }) => {
            let key = body.key.map(|source| LanguageExpressionDef {
                language: "simple".into(),
                source,
            });
            let key_prefix = body.key_prefix.map(|source| LanguageExpressionDef {
                language: "simple".into(),
                source,
            });
            Ok(DeclarativeStep::CacheInvalidate(CacheInvalidateStepDef {
                repository: body.repository,
                key,
                key_prefix,
            }))
        }
        RouteDslStep::CachePeekStale(CachePeekStaleStep {
            cache_peek_stale: body,
        }) => {
            if body.key.trim().is_empty() {
                return Err(CamelError::ValidationError(
                    "cache_peek_stale: key is required".into(),
                ));
            }
            // Single source of validation with the compile path (compile.rs).
            camel_processor::PeekStaleMissPolicy::parse_on_miss(body.on_miss.as_deref())?;
            Ok(DeclarativeStep::CachePeekStale(CachePeekStaleStepDef {
                repository: body.repository,
                key: LanguageExpressionDef {
                    language: "simple".into(),
                    source: body.key,
                },
                on_miss: body.on_miss,
            }))
        }
        RouteDslStep::CacheClear(CacheClearStep { cache_clear: body }) => {
            Ok(DeclarativeStep::CacheClear(CacheClearStepDef {
                repository: body.repository,
            }))
        }
        RouteDslStep::CacheStats(CacheStatsStep { cache_stats: body }) => {
            Ok(DeclarativeStep::CacheStats(CacheStatsStepDef {
                repository: body.repository,
            }))
        }
        RouteDslStep::ClaimCheck(ClaimCheckStep {
            claim_check:
                ClaimCheckBody {
                    repository,
                    operation,
                    key,
                    filter,
                },
        }) => {
            if repository.trim().is_empty() {
                return Err(CamelError::ValidationError(
                    "claim_check: repository is required".into(),
                ));
            }
            if operation.trim().is_empty() {
                return Err(CamelError::ValidationError(
                    "claim_check: operation is required".into(),
                ));
            }
            if key.trim().is_empty() {
                return Err(CamelError::ValidationError(
                    "claim_check: key is required".into(),
                ));
            }
            match operation.as_str() {
                "set" | "get" | "get_and_remove" | "push" | "pop" => {}
                other => {
                    return Err(CamelError::ValidationError(format!(
                        "claim_check: unknown operation '{other}'"
                    )));
                }
            }
            Ok(DeclarativeStep::ClaimCheck(ClaimCheckStepDef {
                repository,
                operation,
                key: LanguageExpressionDef {
                    language: "simple".into(),
                    source: key,
                },
                filter,
            }))
        }
        RouteDslStep::Sampling(SamplingStep { sampling }) => {
            let period = match sampling {
                SamplingBody::Short(n) => n,
                SamplingBody::Full(cfg) => cfg.period,
            };
            if period == 0 {
                return Err(CamelError::ValidationError(
                    "sampling: period must be > 0".into(),
                ));
            }
            Ok(DeclarativeStep::Sampling(SamplingStepDef { period }))
        }
        RouteDslStep::Sort(SortStep {
            sort:
                SortBody {
                    expression,
                    reverse,
                    language,
                },
        }) => {
            let lang = language.unwrap_or_else(|| "simple".to_string());
            if expression.trim().is_empty() {
                return Err(CamelError::ValidationError(
                    "sort: expression is required".into(),
                ));
            }
            Ok(DeclarativeStep::Sort(SortStepDef {
                expression: LanguageExpressionDef {
                    language: lang,
                    source: expression,
                },
                reverse,
            }))
        }
        RouteDslStep::Resequence(ResequenceStep {
            resequence: ResequenceData { batch, stream },
        }) => {
            let mode = match (batch, stream) {
                (Some(b), None) => {
                    let completion = parse_resequence_completion(&b.completion)?;
                    ResequenceModeDef::Batch {
                        correlation: b.correlation,
                        sort: b.sort,
                        completion,
                    }
                }
                (None, Some(s)) => ResequenceModeDef::Stream {
                    sequence: s.sequence,
                    capacity: s.capacity,
                    gap_timeout: s.gap_timeout,
                    on_gap: match s.on_gap {
                        StreamGapPolicyYaml::EmitPartial => camel_api::GapPolicy::EmitPartial,
                        StreamGapPolicyYaml::DropAndLog => camel_api::GapPolicy::DropAndLog,
                    },
                    on_capacity_exceeded: match s.on_capacity_exceeded {
                        StreamCapacityPolicyYaml::LogAndDrop => {
                            camel_api::CapacityPolicy::LogAndDrop
                        }
                        StreamCapacityPolicyYaml::DropOldest => {
                            camel_api::CapacityPolicy::DropOldest
                        }
                    },
                    dedup: s.dedup,
                },
                (Some(_), Some(_)) => {
                    return Err(CamelError::ValidationError(
                        "resequence: must specify exactly one of 'batch' or 'stream'".into(),
                    ));
                }
                (None, None) => {
                    return Err(CamelError::ValidationError(
                        "resequence: must specify 'batch' or 'stream'".into(),
                    ));
                }
            };
            Ok(DeclarativeStep::Resequence(ResequenceStepDef { mode }))
        }
        RouteDslStep::Metric(step) => Ok(DeclarativeStep::Metric(step.metric)),
        RouteDslStep::SetHeaderIfAbsent(SetHeaderStep { set_header }) => {
            if set_header.key.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "set_header_if_absent: key must not be empty".into(),
                ));
            }
            let value = parse_value_source(
                set_header.value,
                ExprSourceArgs {
                    language: set_header.language,
                    source: set_header.source,
                    source_file: set_header.source_file,
                    simple: set_header.simple,
                    rhai: set_header.rhai,
                    jsonpath: set_header.jsonpath,
                    xpath: set_header.xpath,
                    js: set_header.js,
                    minijinja: set_header.minijinja,
                    context: "set_header_if_absent",
                },
                script_ctx,
            )?;
            Ok(DeclarativeStep::SetHeaderIfAbsent(SetHeaderStepDef {
                key: set_header.key,
                value,
            }))
        }
        RouteDslStep::ContentNegotiation(step) => Ok(DeclarativeStep::ContentNegotiation(
            ContentNegotiationStepDef {
                consumes: step.consumes.trim().to_string(),
                produces: step.produces.trim().to_string(),
                check_content_type: step.check_content_type,
            },
        )),
        RouteDslStep::DoTry(DoTryStep { do_try: data }) => {
            // Spec §7.2 Rule 4: try steps must be non-empty.
            if data.steps.is_empty() {
                return Err(CamelError::Config("doTry `steps` cannot be empty".into()));
            }

            let steps = data
                .steps
                .into_iter()
                .map(|step| route_step_to_declarative_step(step, script_ctx))
                .collect::<Result<Vec<_>, _>>()?;
            let catch = data
                .catch
                .into_iter()
                .map(|c| {
                    // Reject unsupported Continued disposition at parse time (spec §3 Non-Goal).
                    if matches!(c.disposition, ExceptionDisposition::Continued) {
                        return Err(CamelError::Config(
                            "doTry catch clause uses unsupported disposition `Continued`; \
                             only Handled and Propagate are supported in MVP"
                                .into(),
                        ));
                    }
                    // Spec §7.2 Rule 1: matcher exclusivity — exactly one main matcher
                    // (`exception` XOR `when` XOR `code` XOR `business_kind`).
                    let main_matchers = [
                        c.exception.is_some(),
                        c.when.is_some(),
                        c.code.is_some(),
                        c.business_kind.is_some(),
                    ]
                    .into_iter()
                    .filter(|present| *present)
                    .count();
                    if main_matchers != 1 {
                        return Err(CamelError::Config(
                            "doTry catch clause must specify exactly one main matcher: \
                             `exception`, `when`, `code`, or `business_kind`"
                                .into(),
                        ));
                    }
                    // Spec §7.2 Rule 2: `on_when` is allowed ONLY with `exception`,
                    // `code`, or `business_kind` as the main matcher. `on_when`
                    // alongside `when` (alone) is a hard error.
                    if c.on_when.is_some() && c.when.is_some() {
                        return Err(CamelError::Config(
                            "doTry catch clause `on_when` requires `exception`, `code`, or \
                             `business_kind` as the main matcher (not `when`)"
                                .into(),
                        ));
                    }
                    // Spec §7.2 Rule 3: `"*"` isolation — cannot mix with other variant names.
                    if let Some(ref names) = c.exception
                        && names.iter().any(|n| n == "*") && names.len() > 1
                    {
                        return Err(CamelError::Config(
                            "doTry catch clause `exception: ['*']` cannot mix with other variant names"
                                .into(),
                        ));
                    }
                    // Reject empty/blank exception variant names — silent never-matches otherwise.
                    if let Some(ref names) = c.exception {
                        if names.is_empty() {
                            return Err(CamelError::Config(
                                "doTry catch clause `exception` cannot be an empty list".into(),
                            ));
                        }
                        if names.iter().any(|n| n.trim().is_empty()) {
                            return Err(CamelError::Config(
                                "doTry catch clause `exception` cannot contain blank variant names"
                                    .into(),
                            ));
                        }
                    }
                    // Spec §7.2 Rule 4: catch clause steps must be non-empty.
                    if c.steps.is_empty() {
                        return Err(CamelError::Config(
                            "doTry catch clause `steps` cannot be empty".into(),
                        ));
                    }

                    let exception = c.exception;
                    let when = c.when.map(|s| LanguageExpressionDef {
                        language: "simple".into(),
                        source: s,
                    });
                    let on_when = c.on_when.map(|s| LanguageExpressionDef {
                        language: "simple".into(),
                        source: s,
                    });
                    let clause_steps = c
                        .steps
                        .into_iter()
                        .map(|step| route_step_to_declarative_step(step, script_ctx))
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(DoTryCatchClauseDef {
                        exception,
                        when,
                        code: c.code,
                        business_kind: c.business_kind,
                        on_when,
                        disposition: c.disposition,
                        steps: clause_steps,
                    })
                })
                .collect::<Result<Vec<_>, CamelError>>()?;
            let finally = if let Some(f) = data.finally {
                // Spec §7.2 Rule 4: finally steps must be non-empty.
                if f.steps.is_empty() {
                    return Err(CamelError::Config(
                        "doTry `finally.steps` cannot be empty".into(),
                    ));
                }
                let on_when = f.on_when.map(|s| LanguageExpressionDef {
                    language: "simple".into(),
                    source: s,
                });
                let fsteps = f
                    .steps
                    .into_iter()
                    .map(|step| route_step_to_declarative_step(step, script_ctx))
                    .collect::<Result<Vec<_>, _>>()?;
                Some(DoTryFinallyDef {
                    on_when,
                    steps: fsteps,
                })
            } else {
                None
            };
            Ok(DeclarativeStep::DoTry {
                steps,
                catch,
                finally,
            })
        }
    }
}

/// Unpacked `enrich` body: `(uri, strategy, full_form_parameters)`.
type EnrichParts = (String, Option<String>, BTreeMap<String, String>);

/// Unpacked `poll_enrich` body: `(uri, strategy, timeout, full_form_parameters)`.
type PollEnrichParts = (
    String,
    Option<String>,
    Option<u64>,
    BTreeMap<String, String>,
);

fn unpack_enrich_body(body: EnrichBody) -> Result<EnrichParts, CamelError> {
    match body {
        EnrichBody::Uri(uri) => {
            if uri.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "enrich: URI must not be empty".into(),
                ));
            }
            Ok((uri, None, BTreeMap::new()))
        }
        EnrichBody::Full(config) => {
            if config.uri.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "enrich: URI must not be empty".into(),
                ));
            }
            Ok((config.uri, config.strategy, config.parameters))
        }
    }
}

fn unpack_poll_enrich_body(body: EnrichBody) -> Result<PollEnrichParts, CamelError> {
    match body {
        EnrichBody::Uri(uri) => {
            if uri.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "poll_enrich: URI must not be empty".into(),
                ));
            }
            Ok((uri, None, None, BTreeMap::new()))
        }
        EnrichBody::Full(config) => {
            if config.uri.trim().is_empty() {
                return Err(CamelError::RouteError(
                    "poll_enrich: URI must not be empty".into(),
                ));
            }
            Ok((
                config.uri,
                config.strategy,
                config.timeout,
                config.parameters,
            ))
        }
    }
}

/// Lower a `filter`/`when` predicate block to a language expression through
/// the shared script-file resolution rules.
fn parse_predicate_block(
    block: &PredicateBlock,
    context: &str,
    script_ctx: &ScriptLoadContext,
) -> Result<LanguageExpressionDef, CamelError> {
    resolve_script_expression(
        ExprSourceArgs {
            language: block.language.clone(),
            source: block.source.clone(),
            source_file: block.source_file.clone(),
            simple: block.simple.clone(),
            rhai: block.rhai.clone(),
            jsonpath: block.jsonpath.clone(),
            xpath: block.xpath.clone(),
            js: block.js.clone(),
            minijinja: block.minijinja.clone(),
            context,
        },
        script_ctx,
    )
}

/// Lower a `loop.while` expression through the shared script-file resolution
/// rules.
fn parse_loop_while_expr(
    expr: &LoopWhileExpr,
    context: &str,
    script_ctx: &ScriptLoadContext,
) -> Result<LanguageExpressionDef, CamelError> {
    resolve_script_expression(
        ExprSourceArgs {
            language: expr.language.clone(),
            source: expr.source.clone(),
            source_file: expr.source_file.clone(),
            simple: expr.simple.clone(),
            rhai: expr.rhai.clone(),
            jsonpath: expr.jsonpath.clone(),
            xpath: expr.xpath.clone(),
            js: expr.js.clone(),
            minijinja: expr.minijinja.clone(),
            context,
        },
        script_ctx,
    )
}

/// The valid value-source alternatives, in the order the error messages list
/// them. Shared by every rejection message so the wording cannot drift.
const VALUE_SOURCE_ALTERNATIVES: &str = "`value`, `language`+`source`, `source_file`, `simple`, `rhai`, `jsonpath`, `xpath`, `js`, `minijinja`";

/// The keys a value-source mapping accepts. Any other key makes the mapping an
/// unknown-key rejection instead of an implicit literal object.
const VALUE_SOURCE_CONFIG_KEYS: [&str; 10] = [
    "value",
    "language",
    "source",
    "source_file",
    "simple",
    "rhai",
    "jsonpath",
    "xpath",
    "js",
    "minijinja",
];

/// Fixed declaration order for wrong-type diagnostics: the first present field
/// whose value is neither a string nor null is the one reported.
const VALUE_SOURCE_FIELD_ORDER: [&str; 9] = [
    "language",
    "source",
    "source_file",
    "simple",
    "rhai",
    "jsonpath",
    "xpath",
    "js",
    "minijinja",
];

/// Lower a `SetBodyData::Literal` into a value source. A JSON object is never a
/// literal body: it is a value-source mapping that failed `SetBodyConfig`
/// deserialization and must be rejected. Every other variant keeps the existing
/// top-level `${}` gate.
fn literal_value_source(
    value: serde_json::Value,
    verb: &str,
) -> Result<ValueSourceDef, CamelError> {
    match value {
        serde_json::Value::Object(map) => Err(reject_bare_map(&map, verb)),
        other => Ok(bare_string_value_source(other)),
    }
}

/// Build the rejection error for an object that reached the literal branch.
///
/// Unknown keys take priority and are reported lexicographically. Otherwise the
/// first wrong-typed field in declaration order is named. Values are never
/// formatted into the message.
fn reject_bare_map(map: &serde_json::Map<String, serde_json::Value>, verb: &str) -> CamelError {
    let hint = format!(
        "expected exactly one of {VALUE_SOURCE_ALTERNATIVES}. To set an object literal body, wrap it: `{verb}: {{ value: {{ ... }} }}`"
    );

    let mut unknown: Vec<&str> = map
        .keys()
        .map(String::as_str)
        .filter(|key| !VALUE_SOURCE_CONFIG_KEYS.contains(key))
        .collect();
    if !unknown.is_empty() {
        unknown.sort_unstable();
        let keys = unknown
            .iter()
            .map(|key| format!("`{key}`"))
            .collect::<Vec<_>>()
            .join(", ");
        return CamelError::RouteError(format!(
            "{verb}: unknown key(s) {keys} in value-source mapping; {hint}"
        ));
    }

    let wrong_type = VALUE_SOURCE_FIELD_ORDER.iter().copied().find(|field| {
        map.get(*field).is_some_and(|value| {
            !matches!(
                value,
                serde_json::Value::String(_) | serde_json::Value::Null
            )
        })
    });
    if let Some(field) = wrong_type {
        return CamelError::RouteError(format!("{verb}: wrong type for key `{field}`; {hint}"));
    }

    CamelError::RouteError(format!("{verb}: invalid value-source mapping; {hint}"))
}

/// Gate a bare **top-level** string value source behind the `${}` template
/// rule (Task 1.3, mission359-languagep1wave).
///
/// A top-level `Value::String` containing `"${"` compiles to a Simple template
/// expression; everything else (a plain string, a non-string value, or a string
/// nested inside an object/array literal) stays a literal. One helper serves the
/// YAML and JSON route compilers.
fn bare_string_value_source(value: serde_json::Value) -> ValueSourceDef {
    let source = match &value {
        serde_json::Value::String(source) if source.contains("${") => source.clone(),
        _ => return ValueSourceDef::Literal(value),
    };
    ValueSourceDef::Expression(LanguageExpressionDef {
        language: "simple".to_string(),
        source,
    })
}

/// Script-file resolution context threaded from the parse entry points to
/// every expression lowering.
///
/// `base_dir` anchors relative `source_file` references: the route file's
/// parent directory for file-backed loads, `None` (CWD semantics) for string
/// parsing. The sink records every successfully read script as
/// `(path, contents)`; discovery folds the contents into the document source
/// hash and the paths feed the watch registry. The `RefCell` keeps the parse
/// closures `Fn` (the loader-layer typed probe requires `Fn`), which is safe
/// because the context lives entirely inside one single-threaded
/// document-parse scope: one thread creates it, fills it, and folds it — the
/// borrow is never held across threads or across `await` points.
#[derive(Default)]
pub(crate) struct ScriptLoadContext {
    base_dir: Option<PathBuf>,
    scripts: RefCell<BTreeMap<PathBuf, String>>,
}

impl ScriptLoadContext {
    /// Context for a document loaded from `base_dir`'s directory; `None`
    /// gives CWD semantics for string-based parsing.
    pub(crate) fn new(base_dir: Option<PathBuf>) -> Self {
        Self {
            base_dir,
            scripts: RefCell::new(BTreeMap::new()),
        }
    }

    /// Resolve `raw` to an ABSOLUTE path without touching the filesystem, so
    /// every diagnostic names the same path the read uses: relative paths
    /// join `base_dir`, and anything still relative joins the process
    /// current working directory.
    fn resolve(&self, raw: &str) -> Result<PathBuf, CamelError> {
        if raw.trim().is_empty() {
            return Err(CamelError::RouteError(
                "script `source_file` must not be empty".into(),
            ));
        }
        let raw_path = Path::new(raw);
        let candidate = match (&self.base_dir, raw_path.is_absolute()) {
            (Some(base_dir), false) => base_dir.join(raw_path),
            _ => raw_path.to_path_buf(),
        };
        if candidate.is_absolute() {
            return Ok(candidate);
        }
        Ok(match std::env::current_dir() {
            Ok(cwd) => cwd.join(candidate),
            Err(_) => candidate,
        })
    }

    /// Record a successfully read script under its canonicalized path —
    /// canonicalized AFTER the read so symlinked watcher paths stay
    /// realistic — and keep its contents for the source-hash fold.
    fn record(&self, abs_path: PathBuf, contents: String) {
        let key = std::fs::canonicalize(&abs_path).unwrap_or(abs_path);
        self.scripts.borrow_mut().insert(key, contents);
    }

    /// Consume the context into the recorded `(path, contents)` map. The
    /// `BTreeMap` keys give the deterministic path order the hash fold and
    /// the probe-then-retry dedup rely on.
    pub(crate) fn into_scripts(self) -> BTreeMap<PathBuf, String> {
        self.scripts.into_inner()
    }
}

/// Named-fields parameter set for the shared script-expression resolver
/// (ADR-0091): one struct instead of eight positional arguments.
struct ExprSourceArgs<'a> {
    language: Option<String>,
    source: Option<String>,
    source_file: Option<String>,
    simple: Option<String>,
    rhai: Option<String>,
    jsonpath: Option<String>,
    xpath: Option<String>,
    js: Option<String>,
    minijinja: Option<String>,
    context: &'a str,
}

/// The exactly-one error for expression objects, extended to name
/// `source_file` as an accepted form.
fn exactly_one_source_error(context: &str) -> CamelError {
    CamelError::RouteError(format!(
        "{context} must define exactly one source form: `language`+`source`, `source_file`, `simple`, `rhai`, `jsonpath`, `xpath`, `js`, or `minijinja`"
    ))
}

/// The exactly-one error for value sources: `value` joins the shared
/// expression alternatives.
fn value_source_exactly_one_error(context: &str) -> CamelError {
    CamelError::RouteError(format!(
        "{context} must define exactly one value source: `value`, `language+source`, `source_file`, `simple`, `rhai`, `jsonpath`, `xpath`, `js`, or `minijinja`"
    ))
}

/// Shared expression resolution for every DSL expression object (script
/// step, predicates, loop-while, value sources). Implements the counting
/// rules across the source forms:
///
/// - `source_file` together with `source` fails with a named error (context,
///   both field names, and the absolute resolved path) raised BEFORE any
///   file IO;
/// - `source_file` together with a shorthand (`simple`/`rhai`/`jsonpath`/
///   `xpath`/`js`/`minijinja`) fails the exactly-one rule;
/// - `source_file` alone or with `language` resolves to the ABSOLUTE path
///   first (diagnostics stay ready when the file is missing), infers the
///   language from the extension unless `language` is set (explicit wins),
///   reads the file verbatim, records it in `script_ctx`, and inlines the
///   contents as the expression source;
/// - otherwise exactly one of `language`+`source`, `simple`, `rhai`,
///   `jsonpath`, `xpath`, `js`, `minijinja` must be set.
fn resolve_script_expression(
    args: ExprSourceArgs<'_>,
    script_ctx: &ScriptLoadContext,
) -> Result<LanguageExpressionDef, CamelError> {
    let ExprSourceArgs {
        language,
        source,
        source_file,
        simple,
        rhai,
        jsonpath,
        xpath,
        js,
        minijinja,
        context,
    } = args;

    if let Some(raw) = source_file {
        // Conflict rules run before any file IO.
        if source.is_some() {
            let resolved = script_ctx.resolve(&raw)?;
            return Err(CamelError::RouteError(format!(
                "{context}: `source` and `source_file` must not be set together \
                 (resolved `source_file` to `{}`)",
                resolved.display()
            )));
        }
        if simple.is_some()
            || rhai.is_some()
            || jsonpath.is_some()
            || xpath.is_some()
            || js.is_some()
            || minijinja.is_some()
        {
            return Err(exactly_one_source_error(context));
        }
        let resolved = script_ctx.resolve(&raw)?;
        let language = match language {
            Some(language) => language,
            None => camel_api::infer_script_language(&resolved)?,
        };
        let source = camel_api::read_script_source(&resolved)?;
        script_ctx.record(resolved, source.clone());
        return Ok(LanguageExpressionDef { language, source });
    }

    if language.is_some() != source.is_some() {
        return Err(CamelError::RouteError(format!(
            "{context}: `language` and `source` must be set together"
        )));
    }

    let mut selected = Vec::new();
    if let (Some(language), Some(source)) = (language, source) {
        selected.push(LanguageExpressionDef { language, source });
    }
    if let Some(source) = simple {
        selected.push(LanguageExpressionDef {
            language: "simple".to_string(),
            source,
        });
    }
    if let Some(source) = rhai {
        selected.push(LanguageExpressionDef {
            language: "rhai".to_string(),
            source,
        });
    }
    if let Some(source) = jsonpath {
        selected.push(LanguageExpressionDef {
            language: "jsonpath".to_string(),
            source,
        });
    }
    if let Some(source) = xpath {
        selected.push(LanguageExpressionDef {
            language: "xpath".to_string(),
            source,
        });
    }
    if let Some(source) = js {
        selected.push(LanguageExpressionDef {
            language: "js".to_string(),
            source,
        });
    }
    if let Some(source) = minijinja {
        selected.push(LanguageExpressionDef {
            language: "minijinja".to_string(),
            source,
        });
    }
    if selected.len() != 1 {
        return Err(exactly_one_source_error(context));
    }
    Ok(selected.remove(0))
}

/// Lower a value-source expression (`value` literal or one expression form).
///
/// `value` is exclusive with every expression form. When `source_file` is
/// set the shared resolver runs FIRST so its named pre-IO conflict errors
/// take precedence over the value-source count; without `source_file` the
/// local count (which includes `value`) picks the one accepted form and the
/// shared resolver builds the expression.
fn parse_value_source(
    literal: Option<serde_json::Value>,
    args: ExprSourceArgs<'_>,
    script_ctx: &ScriptLoadContext,
) -> Result<ValueSourceDef, CamelError> {
    let context = args.context;
    if args.source_file.is_some() {
        let expression = resolve_script_expression(args, script_ctx)?;
        return match literal {
            Some(_) => Err(value_source_exactly_one_error(context)),
            None => Ok(ValueSourceDef::Expression(expression)),
        };
    }

    let mut count = 0;
    if literal.is_some() {
        count += 1;
    }
    if args.language.is_some() || args.source.is_some() {
        if args.language.is_some() && args.source.is_some() {
            count += 1;
        } else {
            return Err(CamelError::RouteError(format!(
                "{context}: `language` and `source` must be set together"
            )));
        }
    }
    if args.simple.is_some() {
        count += 1;
    }
    if args.rhai.is_some() {
        count += 1;
    }
    if args.jsonpath.is_some() {
        count += 1;
    }
    if args.xpath.is_some() {
        count += 1;
    }
    if args.js.is_some() {
        count += 1;
    }
    if args.minijinja.is_some() {
        count += 1;
    }

    if count != 1 {
        return Err(value_source_exactly_one_error(context));
    }

    if let Some(value) = literal {
        return Ok(bare_string_value_source(value));
    }
    Ok(ValueSourceDef::Expression(resolve_script_expression(
        args, script_ctx,
    )?))
}

/// Lower a language expression through the shared script-file resolution
/// rules ([`resolve_script_expression`]).
fn parse_language_expression(
    args: ExprSourceArgs<'_>,
    script_ctx: &ScriptLoadContext,
) -> Result<LanguageExpressionDef, CamelError> {
    resolve_script_expression(args, script_ctx)
}

use crate::util::read_route_file_capped;

pub fn load_from_file(path: &Path) -> Result<Vec<RouteDefinition>, CamelError> {
    load_from_file_with_env(path, &|_| None)
}

/// Lookup-injectable variant of [`load_from_file`]: `${env:NAME}` placeholders
/// in the raw file text resolve through `lookup` (never the process
/// environment) before YAML parsing, using the same tree-walk-first strategy
/// as discovery's YAML arm: parse-tree interpolation first — comments never
/// interpolate, substituted leaves keep STRING typing at the interpolation
/// seam — falling back to the legacy whole-text splice when the document does
/// not survive the YAML round-trip. After a failed typed parse, the
/// loader-layer probe coerces integer-typed positions under `routes:` to
/// numbers via interpolation provenance (string/polymorphic positions are
/// untouched; at most 8 candidate leaves; REST blocks and templates keep
/// today's semantics) — see [`parse_routes_with_env`]. Same 16 MiB cap and
/// path-annotated errors; an unresolved variable without default fails
/// naming the variable.
pub fn load_from_file_with_env(
    path: &Path,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<Vec<RouteDefinition>, CamelError> {
    info!(path = %path.display(), "loading routes from file");
    let content = read_route_file_capped(path).map_err(|e| {
        // log-policy: system-broken
        error!(path = %path.display(), error = %e, "failed to load routes from file");
        e
    })?;
    // Script `source_file` references resolve against the route file's
    // directory (string-based parse entry points keep CWD semantics).
    let script_ctx = ScriptLoadContext::new(path.parent().map(Path::to_path_buf));
    match parse_routes_with_env_inner(&content, lookup, &script_ctx) {
        Ok(routes) => {
            // File-backed loads have no discovery/reload pass to publish
            // later, so their script dependencies are committed directly.
            let script_paths: BTreeSet<PathBuf> = script_ctx.into_scripts().into_keys().collect();
            let registry = crate::script_watch::ScriptWatchRegistry::global();
            for route in &routes {
                registry.register_direct(route.route_id(), script_paths.clone());
            }
            Ok(routes)
        }
        Err(RoutesEnvError::Unresolved(var)) => Err(CamelError::RouteError(format!(
            "Environment variable '{var}' not set (required by {})",
            path.display()
        ))),
        Err(RoutesEnvError::Parse(e)) => match e {
            CamelError::RouteError(msg) => Err(CamelError::RouteError(format!(
                "{msg} (in {})",
                path.display()
            ))),
            other => Err(other),
        },
    }
}

/// Typed error surface of [`parse_routes_with_env`]: callers distinguish an
/// unresolved `${env:NAME}` variable from a route-document parse failure BY
/// TYPE — no message inspection.
#[derive(Debug)]
pub enum RoutesEnvError {
    /// A `${env:NAME}` placeholder did not resolve (no value, no default).
    Unresolved(String),
    /// The interpolated document failed route parsing (after any probe).
    Parse(CamelError),
}

impl std::fmt::Display for RoutesEnvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RoutesEnvError::Unresolved(var) => {
                write!(f, "Environment variable '{var}' not set")
            }
            RoutesEnvError::Parse(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RoutesEnvError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            RoutesEnvError::Unresolved(_) => None,
            RoutesEnvError::Parse(e) => Some(e),
        }
    }
}

/// Interpolation + typed parse in one seam: resolve `${env:NAME}`
/// placeholders through `lookup` (tree-walk first, legacy splice fallback —
/// see [`crate::env_interpolation::interpolate_yaml_source`]), then parse
/// the interpolated text through the loader-layer typed probe
/// (`crate::env_int_probe`): a document whose only defect is a string
/// placeholder at an integer-typed position under `routes:` still loads,
/// with exactly the integer positions coerced. Documents that parse today
/// are unaffected (probing runs only after failure); JSON route files and
/// REST/template subtrees never probe.
///
/// On final parse failure the seam replays the interpolated text through
/// the logging [`parse_yaml`] exactly once (preserving today's error log
/// for genuinely broken documents) and returns the original first-pass
/// annotated error.
pub fn parse_routes_with_env(
    raw: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<Vec<RouteDefinition>, RoutesEnvError> {
    parse_routes_with_env_inner(raw, lookup, &ScriptLoadContext::new(None))
}

/// Context-aware core of [`parse_routes_with_env`]: the caller owns the
/// [`ScriptLoadContext`] (file-backed loads anchor `source_file` resolution
/// at the route file's directory) and the parse closure stays `Fn` because
/// the context mutates only through its interior `RefCell`.
fn parse_routes_with_env_inner(
    raw: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
    script_ctx: &ScriptLoadContext,
) -> Result<Vec<RouteDefinition>, RoutesEnvError> {
    let (text, provenance) =
        crate::env_interpolation::interpolate_yaml_source_with_provenance(raw, lookup)
            .map_err(RoutesEnvError::Unresolved)?;
    match crate::env_int_probe::parse_with_probe(&text, provenance.as_deref(), |probe_text| {
        parse_yaml_for_probe(probe_text, script_ctx)
    }) {
        Ok(routes) => Ok(routes),
        Err(first) => {
            // Final-failure replay (logging only): re-run the interpolated
            // text through the logging parser exactly once so genuinely
            // broken documents keep today's error log. The returned error
            // stays the original first-pass failure, augmented with the
            // Substituted diagnostic suffix on eligible errors.
            let _ = parse_yaml_with_provenance(&text, script_ctx, KeyProvenance::Substituted);
            Err(RoutesEnvError::Parse(augment_saved_yaml_error(
                first, &text,
            )))
        }
    }
}

/// Lookup-injectable sibling of [`extract_rest_blocks`] for file input:
/// reads the file under the shared 16 MiB cap and resolves `${env:NAME}`
/// placeholders through `lookup` (never the process environment) before
/// extracting the `rest:` blocks. Extension dispatch mirrors discovery's
/// `interpolate_for_parse` with one deliberate divergence: `.json` uses the
/// legacy whole-text splice ([`crate::env_interpolation::interpolate_env_with`])
/// as its FIRST pass, while `yaml`, `yml`, **and extension-less** files all
/// take the tree-walk-first YAML seam
/// ([`crate::env_interpolation::interpolate_yaml_source`]) — discovery routes
/// unknown extensions to the splice arm, but this surface keeps its
/// historical YAML-parse behavior (and comment hermeticity) for them.
/// Same error wording as [`load_from_file_with_env`]: an unresolved variable
/// without default fails naming the variable; parse errors are annotated
/// with the file path.
///
/// Typed-position parity with [`parse_routes_with_env`] (envtyped-routes
/// task 1.6): after a failed typed extract, both arms run the loader-layer
/// probe with a QUIET extract oracle — YAML over the tree-walk provenance,
/// JSON over the splice first pass through the same oracle-generic repair
/// gates as the crate-private `json::repair_json_with_probe` helper (so the
/// extract arm can never repair a duplicate-key document the route seam
/// refuses). On final
/// failure the YAML arm replays the document through the logging
/// [`extract_rest_blocks`] exactly once (preserving today's single error
/// log) and returns the ORIGINAL first-pass error annotated with the path.
/// The JSON arm defers its single error log to the FINAL-failure branch
/// (repair did not apply): a repair that wins emits no error-level event at
/// all, while an unrepairable document still logs exactly once and returns
/// its original first-pass error.
pub fn extract_rest_blocks_from_file_with_env(
    path: &Path,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<Vec<RouteDslRest>, CamelError> {
    info!(path = %path.display(), "extracting rest blocks from file");
    let content = read_route_file_capped(path).map_err(|e| {
        // log-policy: system-broken
        error!(path = %path.display(), error = %e, "failed to load routes from file");
        e
    })?;
    let not_set = |var: String| {
        CamelError::RouteError(format!(
            "Environment variable '{var}' not set (required by {})",
            path.display()
        ))
    };
    match path.extension().and_then(|e| e.to_str()) {
        Some("json") => {
            let interpolated = crate::env_interpolation::interpolate_env_with(&content, lookup)
                .map_err(not_set)?;
            let parse_err = match serde_json::from_str::<RouteDslRoutes>(&interpolated) {
                Ok(dsl) => return Ok(dsl.rest),
                Err(e) => e,
            };
            let first_error = CamelError::RouteError(format!(
                "JSON parse error: {parse_err} (in {})",
                path.display()
            ));
            let probe =
                |probe_text: &str, provenance: &[crate::env_interpolation::ProvenancePath]| {
                    crate::env_int_probe::parse_json_with_probe(
                        probe_text,
                        Some(provenance),
                        extract_rest_blocks_json_for_probe,
                    )
                };
            match crate::json::repair_json_with_probe(&interpolated, &content, lookup, &probe) {
                Ok(Some(rest)) => Ok(rest),
                Ok(None) => {
                    // Final-failure log site: only when no repair applies, so a
                    // winning repair stays silent and a broken document keeps
                    // exactly one error event.
                    // log-policy: system-broken
                    error!(error = %parse_err, "json parse failed");
                    Err(first_error)
                }
                Err(variable) => Err(not_set(variable)),
            }
        }
        _ => {
            let (interpolated, provenance) =
                crate::env_interpolation::interpolate_yaml_source_with_provenance(&content, lookup)
                    .map_err(not_set)?;
            let first = match provenance.as_deref() {
                Some(provenance) => {
                    crate::env_int_probe::run_probe::<
                        crate::env_int_probe::YamlDoc,
                        Vec<RouteDslRest>,
                    >(&interpolated, provenance, extract_rest_blocks_for_probe)
                }
                // No tree walk (legacy splice fallback) means no provenance:
                // only the first pass is possible.
                None => extract_rest_blocks_for_probe(&interpolated),
            };
            match first {
                Ok(rest) => Ok(rest),
                Err(first_error) => {
                    // Final-failure replay (logging only): re-run the
                    // interpolated text through the logging extractor exactly
                    // once so genuinely broken documents keep today's error
                    // log. The returned error stays the original first-pass
                    // failure, annotated with the file path.
                    let _ = extract_rest_blocks(&interpolated);
                    Err(match first_error {
                        CamelError::RouteError(msg) => {
                            CamelError::RouteError(format!("{msg} (in {})", path.display()))
                        }
                        other => other,
                    })
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camel_component_api::test_support::EnvGuard;
    use std::fs::File;

    #[test]
    fn test_parse_valid_yaml() {
        let yaml = r#"
routes:
  - id: "test-route"
    from: "timer:tick?period=1000"
    steps:
      - set_header:
          key: "source"
          value: "timer"
      - to: "log:info"
"#;
        let defs = parse_yaml(yaml).unwrap();
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].route_id(), "test-route");
        assert_eq!(defs[0].from_uri(), "timer:tick?period=1000");
    }

    #[test]
    fn test_parse_invalid_yaml_produces_parse_error() {
        let yaml = r#"
routes:
  - id: [invalid
    from: "timer:tick"
"#;
        let err = match parse_yaml(yaml) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("expected parse error for invalid YAML"),
        };
        assert!(
            err.contains("YAML parse error"),
            "expected 'YAML parse error' in message, got: {err}"
        );
    }

    #[test]
    fn test_parse_missing_id_fails() {
        let yaml = r#"
routes:
  - from: "timer:tick"
    steps:
      - to: "log:info"
"#;
        let result = parse_yaml(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_empty_id_fails() {
        let yaml = r#"
routes:
  - id: ""
    from: "timer:tick"
"#;
        let result = parse_yaml(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_multiple_routes() {
        let yaml = r#"
routes:
  - id: "route-a"
    from: "timer:tick"
    steps:
      - to: "log:info"
  - id: "route-b"
    from: "timer:tock"
    auto_startup: false
    startup_order: 10
"#;
        let defs = parse_yaml(yaml).unwrap();
        assert_eq!(defs.len(), 2);
        assert_eq!(defs[1].route_id(), "route-b");
    }

    #[test]
    fn test_parse_defaults() {
        let yaml = r#"
routes:
  - id: "default-route"
    from: "timer:tick"
"#;
        let defs = parse_yaml(yaml).unwrap();
        assert!(defs[0].auto_startup());
        assert_eq!(defs[0].startup_order(), 1000);
    }

    #[test]
    fn test_parse_yaml_to_declarative_preserves_route_metadata() {
        let yaml = r#"
routes:
  - id: "declarative-route"
    from: "timer:tick"
    auto_startup: false
    startup_order: 7
    steps:
      - log: "hello"
      - to: "mock:out"
"#;

        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].route_id, "declarative-route");
        assert_eq!(routes[0].from, "timer:tick");
        assert!(!routes[0].auto_startup);
        assert_eq!(routes[0].startup_order, 7);
        assert_eq!(routes[0].steps.len(), 2);
    }

    #[test]
    fn test_parse_yaml_to_declarative_parses_on_exceptions() {
        let yaml = r#"
routes:
  - id: "eh-route"
    from: "direct:start"
    error_handler:
      dead_letter_channel: "log:dlc"
      on_exceptions:
        - kind: "Io"
          handled_by: "log:io"
          retry:
            max_attempts: 3
"#;

        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let eh = routes[0]
            .error_handler
            .as_ref()
            .expect("error handler should be present");
        let clauses = eh
            .on_exceptions
            .as_ref()
            .expect("on_exceptions should be present");
        assert_eq!(clauses.len(), 1);
        assert_eq!(clauses[0].kind.as_deref(), Some("Io"));
        assert!(clauses[0].message_contains.is_none());
        let retry = clauses[0].retry.as_ref().expect("retry should be present");
        assert_eq!(retry.max_attempts, 3);
        assert_eq!(clauses[0].handled_by.as_deref(), Some("log:io"));
    }

    #[test]
    fn test_parse_yaml_continued_true() {
        let yaml = r#"
routes:
  - id: "continued-route"
    from: "direct:start"
    steps:
      - to: "log:out"
    error_handler:
      dead_letter_channel: "log:dlq"
      on_exceptions:
        - kind: "ProcessorError"
          continued: true
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let eh = routes[0]
            .error_handler
            .as_ref()
            .expect("error handler should be present");
        let on_ex = eh
            .on_exceptions
            .as_ref()
            .expect("on_exceptions should be present");
        assert_eq!(on_ex[0].continued, Some(true));
    }

    #[test]
    fn test_parse_yaml_to_canonical_supports_to_log_stop_subset() {
        let yaml = r#"
routes:
  - id: "canonical-v1"
    from: "direct:start"
    steps:
      - to: "mock:out"
      - log:
          message: "hello"
      - stop: true
"#;
        let routes = parse_yaml_to_canonical(yaml, false).unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].0.route_id, "canonical-v1");
        assert_eq!(routes[0].0.from, "direct:start");
        assert_eq!(routes[0].0.version, 2);
        assert_eq!(routes[0].0.steps.len(), 3);
    }

    #[test]
    fn test_parse_yaml_to_canonical_supports_advanced_declarative_steps() {
        let yaml = r#"
routes:
  - id: "canonical-v1-advanced"
    from: "direct:start"
    circuit_breaker:
      failure_threshold: 4
      open_duration_ms: 750
    steps:
      - filter:
          simple: "${header.kind} == 'A'"
          steps:
            - to: "mock:filtered"
      - choice:
          when:
            - simple: "${header.kind} == 'A'"
              steps:
                - to: "mock:a"
          otherwise:
            - to: "mock:other"
      - split:
          expression: body_lines
          aggregation: collect_all
          steps:
            - to: "mock:split"
      - aggregate:
          header: "orderId"
          correlation_key: "${header.orderId}"
          completion_size: 2
      - wire_tap: "mock:tap"
      - script:
          language: "rhai"
          source: 'body = "ok";'
"#;

        let routes = parse_yaml_to_canonical(yaml, false).unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].0.route_id, "canonical-v1-advanced");
        assert_eq!(routes[0].0.steps.len(), 6);
        let cb = routes[0]
            .0
            .circuit_breaker
            .as_ref()
            .expect("circuit breaker should be present");
        assert_eq!(cb.failure_threshold, 4);
        assert_eq!(cb.open_duration_ms, 750);
    }

    #[test]
    fn test_parse_yaml_to_canonical_aggregate_completion_predicate() {
        let yaml = r#"
routes:
  - id: "canonical-aggregate-predicate"
    from: "direct:start"
    steps:
      - aggregate:
          header: orderId
          correlation_key: "${header.orderId}"
          completion_predicate:
            simple: "${body} == 'DONE'"
"#;
        let routes = parse_yaml_to_canonical(yaml, false).unwrap();
        assert_eq!(routes.len(), 1);
        let (route, _loss) = &routes[0];
        let agg = route
            .steps
            .iter()
            .find_map(|step| {
                if let camel_api::runtime::CanonicalStepSpec::Aggregate(spec) = step {
                    Some(spec)
                } else {
                    None
                }
            })
            .expect("expected an Aggregate step");
        assert!(
            agg.completion_predicate.is_some(),
            "completion_predicate must survive YAML -> canonical round-trip"
        );
        let pred = agg
            .completion_predicate
            .as_ref()
            .expect("predicate present");
        assert_eq!(pred.language, "simple");
        assert_eq!(pred.source, "${body} == 'DONE'");
    }

    #[test]
    fn aggregate_yaml_parses_without_header_key() {
        let yaml = r#"
routes:
  - id: "aggregate-no-header"
    from: "direct:start"
    steps:
      - aggregate:
          correlation_key: "${header.orderId}"
          completion_size: 2
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes.len(), 1);
        let agg = routes[0]
            .steps
            .iter()
            .find_map(|step| {
                if let DeclarativeStep::Aggregate(spec) = step {
                    Some(spec)
                } else {
                    None
                }
            })
            .expect("expected an Aggregate step");
        assert_eq!(agg.header, "");
        assert_eq!(agg.correlation_key.as_deref(), Some("${header.orderId}"));
        assert_eq!(agg.completion_size, Some(2));
    }

    #[test]
    fn test_parse_yaml_to_canonical_aggregate_no_completion_predicate() {
        let yaml = r#"
routes:
  - id: "canonical-aggregate-no-predicate"
    from: "direct:start"
    steps:
      - aggregate:
          header: orderId
          correlation_key: "${header.orderId}"
          completion_size: 2
"#;
        let routes = parse_yaml_to_canonical(yaml, false).unwrap();
        assert_eq!(routes.len(), 1);
        let (route, _loss) = &routes[0];
        let agg = route
            .steps
            .iter()
            .find_map(|step| {
                if let camel_api::runtime::CanonicalStepSpec::Aggregate(spec) = step {
                    Some(spec)
                } else {
                    None
                }
            })
            .expect("expected an Aggregate step");
        assert!(
            agg.completion_predicate.is_none(),
            "aggregate without completion_predicate must yield None"
        );
    }

    #[test]
    fn test_parse_yaml_to_canonical_rejects_unsupported_steps() {
        let yaml = r#"
routes:
  - id: "canonical-v1-unsupported"
    from: "direct:start"
    steps:
      - set_header:
          key: "k"
          value: "v"
"#;
        let err = parse_yaml_to_canonical(yaml, false)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("canonical v2 does not support step `set_header`"),
            "unexpected error: {err}"
        );
        assert!(
            err.contains("out-of-scope"),
            "expected explicit canonical subset reason, got: {err}"
        );
    }

    #[test]
    fn parse_security_policy_roles() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      roles: ["admin", "superuser"]
      all_required: false
    steps:
      - to: log:info
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes.len(), 1);
        let sp = routes[0].security_policy.as_ref().unwrap();
        match sp {
            DeclarativeSecurityPolicy::Roles {
                roles,
                all_required,
                credential_sources: _,
                provider: _,
                audiences: _,
            } => {
                assert_eq!(roles, &vec!["admin".to_string(), "superuser".to_string()]);
                assert!(!all_required);
            }
            _ => panic!("expected Roles"),
        }
    }

    #[test]
    fn parse_security_policy_scopes() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      scopes: ["read:api"]
    steps:
      - to: log:info
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let sp = routes[0].security_policy.as_ref().unwrap();
        match sp {
            DeclarativeSecurityPolicy::Scopes {
                scopes,
                all_required,
                credential_sources: _,
                provider: _,
                audiences: _,
            } => {
                assert_eq!(scopes, &vec!["read:api".to_string()]);
                assert!(*all_required);
            }
            _ => panic!("expected Scopes"),
        }
    }

    #[test]
    fn parse_security_policy_ref() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      ref: "my-custom-policy"
    steps:
      - to: log:info
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let sp = routes[0].security_policy.as_ref().unwrap();
        match sp {
            DeclarativeSecurityPolicy::Ref { name } => {
                assert_eq!(name, "my-custom-policy");
            }
            _ => panic!("expected Ref"),
        }
    }

    #[test]
    fn trust_upstream_flag_fails_at_load() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      roles: ["admin"]
      trust_upstream_principal: true
    steps:
      - to: log:info
"#;
        let result = parse_yaml_to_declarative(yaml);
        let err = match result {
            Err(e) => e.to_string(),
            Ok(_) => panic!("expected load error for removed trust_upstream_principal flag"),
        };
        assert!(
            err.contains("trust_upstream_principal"),
            "load error must name the removed field, got: {err}"
        );
    }

    #[test]
    fn parse_security_policy_wasm() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      wasm: "plugins/my-auth-policy.wasm"
    steps:
      - to: log:info
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let sp = routes[0].security_policy.as_ref().unwrap();
        match sp {
            DeclarativeSecurityPolicy::Wasm { path, config } => {
                assert_eq!(path, "plugins/my-auth-policy.wasm");
                assert!(
                    config.is_empty(),
                    "per-route config must be empty; use Camel.toml"
                );
            }
            _ => panic!("expected Wasm"),
        }
    }

    #[test]
    fn parse_security_policy_permission() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      permission:
        policy: "keycloak-uma"
        cache_ttl_secs: 60
    steps:
      - to: log:info
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let sp = routes[0].security_policy.as_ref().unwrap();
        match sp {
            DeclarativeSecurityPolicy::Permission {
                policy,
                resource,
                action,
                scopes,
                context,
                cache_ttl_secs,
                cache_negative_ttl_secs,
            } => {
                assert_eq!(policy, "keycloak-uma");
                assert_eq!(
                    resource,
                    &camel_auth::PermissionValueSource::Header("x-resource".into())
                );
                assert_eq!(
                    action,
                    &camel_auth::PermissionValueSource::Header("x-action".into())
                );
                assert!(scopes.is_empty());
                assert_eq!(context, &camel_auth::PermissionContextConfig::default());
                assert_eq!(*cache_ttl_secs, Some(60));
                assert_eq!(*cache_negative_ttl_secs, None);
            }
            _ => panic!("expected Permission"),
        }
    }

    #[test]
    fn parse_security_policy_permission_full_shape() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      permission:
        policy: "invoice-policy"
        resource:
          header: "CamelResourceId"
        action:
          literal: "read"
        scopes: ["read", "write"]
        context:
          headers: ["CamelTenantId"]
          properties: ["camel.auth.subject"]
        cache_ttl_secs: 60
    steps:
      - to: log:info
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let sp = routes[0].security_policy.as_ref().unwrap();
        match sp {
            DeclarativeSecurityPolicy::Permission {
                policy,
                resource,
                action,
                scopes,
                context,
                cache_ttl_secs,
                cache_negative_ttl_secs,
            } => {
                assert_eq!(policy, "invoice-policy");
                assert_eq!(
                    resource,
                    &camel_auth::PermissionValueSource::Header("CamelResourceId".to_string())
                );
                assert_eq!(
                    action,
                    &camel_auth::PermissionValueSource::Literal("read".to_string())
                );
                assert_eq!(scopes, &vec!["read".to_string(), "write".to_string()]);
                assert_eq!(context.include_headers, vec!["CamelTenantId".to_string()]);
                assert_eq!(
                    context.include_properties,
                    vec!["camel.auth.subject".to_string()]
                );
                assert_eq!(*cache_ttl_secs, Some(60));
                assert_eq!(*cache_negative_ttl_secs, None);
            }
            _ => panic!("expected Permission"),
        }
    }

    #[test]
    fn parse_security_policy_permission_with_all_ttl() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      permission:
        policy: "keycloak-uma"
        cache_ttl_secs: 120
        cache_negative_ttl_secs: 30
    steps:
      - to: log:info
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let sp = routes[0].security_policy.as_ref().unwrap();
        match sp {
            DeclarativeSecurityPolicy::Permission {
                policy,
                resource,
                action,
                scopes,
                context,
                cache_ttl_secs,
                cache_negative_ttl_secs,
            } => {
                assert_eq!(policy, "keycloak-uma");
                assert_eq!(
                    resource,
                    &camel_auth::PermissionValueSource::Header("x-resource".into())
                );
                assert_eq!(
                    action,
                    &camel_auth::PermissionValueSource::Header("x-action".into())
                );
                assert!(scopes.is_empty());
                assert_eq!(context, &camel_auth::PermissionContextConfig::default());
                assert_eq!(*cache_ttl_secs, Some(120));
                assert_eq!(*cache_negative_ttl_secs, Some(30));
            }
            _ => panic!("expected Permission"),
        }
    }

    #[test]
    fn parse_security_policy_permission_empty_policy_rejected() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      permission:
        policy: ""
    steps:
      - to: log:info
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn load_rejects_empty_source_list() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      roles: ["r"]
      credential_sources: []
    steps:
      - to: log:info
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(
            err.contains("credential_sources"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn load_rejects_empty_cookie_name() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      roles: ["r"]
      credential_sources:
        - cookie: {name: ""}
    steps:
      - to: log:info
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(
            err.contains("credential_sources") && err.contains("name"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn load_rejects_empty_query_param() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      roles: ["r"]
      credential_sources:
        - query_param: {param: "  "}
    steps:
      - to: log:info
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(
            err.contains("credential_sources") && err.contains("param"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn load_rejects_invalid_header_token_name() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      roles: ["r"]
      credential_sources:
        - header: {name: "Bad Header:"}
    steps:
      - to: log:info
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(
            err.contains("credential_sources") && err.contains("header"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn load_rejects_malformed_source_form() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      roles: ["r"]
      credential_sources:
        - cookie: {}
    steps:
      - to: log:info
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(err.contains("name"), "unexpected error: {err}");
    }

    #[test]
    fn load_rejects_unknown_source_form() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      roles: ["r"]
      credential_sources:
        - weird_source: {}
    steps:
      - to: log:info
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(
            err.contains("unknown variant") && err.contains("weird_source"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn load_rejects_unknown_source_payload_field() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      roles: ["r"]
      credential_sources:
        - cookie: {name: session, typo: 1}
    steps:
      - to: log:info
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(err.contains("typo"), "unexpected error: {err}");
    }

    #[test]
    fn load_rejects_wasm_only_with_sources() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      wasm: "plugins/my-policy.wasm"
      credential_sources:
        - cookie: {name: session}
    steps:
      - to: log:info
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(
            err.contains("credential_sources") && err.contains("security_policy"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn load_rejects_ref_only_with_sources() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      ref: "my-custom-policy"
      credential_sources:
        - cookie: {name: session}
    steps:
      - to: log:info
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(
            err.contains("credential_sources") && err.contains("security_policy"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn load_rejects_permission_only_with_sources() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      permission:
        policy: "keycloak-uma"
      credential_sources:
        - cookie: {name: session}
    steps:
      - to: log:info
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(
            err.contains("credential_sources") && err.contains("security_policy"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn parse_security_policy_permission_with_all_required_rejected() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      permission:
        policy: "keycloak-uma"
      all_required: true
    steps:
      - to: log:info
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn parse_security_policy_empty_rejected() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy: {}
    steps:
      - to: log:info
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn parse_security_policy_multiple_forms_rejected() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      roles: ["admin"]
      scopes: ["read"]
    steps:
      - to: log:info
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn parse_security_policy_empty_roles_rejected() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      roles: []
    steps:
      - to: log:info
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn parse_security_policy_ref_with_all_required_rejected() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      ref: "my-policy"
      all_required: true
    steps:
      - to: log:info
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn parse_security_policy_empty_scopes_rejected() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      scopes: []
    steps:
      - to: log:info
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn parse_security_policy_wasm_with_all_required_rejected() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      wasm: "plugin.wasm"
      all_required: true
    steps:
      - to: log:info
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn parse_security_policy_none_is_ok() {
        let yaml = r#"
routes:
  - id: r-plain
    from: direct:start
    steps:
      - to: log:info
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert!(routes[0].security_policy.is_none());
    }

    #[test]
    fn parse_yaml_to_canonical_rejects_security_policy() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      roles: ["admin"]
    steps:
      - to: log:info
"#;
        let result = parse_yaml_to_canonical(yaml, false);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_yaml_supports_all_declarative_step_kinds() {
        let yaml = r#"
routes:
  - id: "all-steps"
    from: "direct:start"
    sequential: true
    error_handler:
      dead_letter_channel: "log:dlc"
      retry:
        max_attempts: 2
    circuit_breaker:
      failure_threshold: 3
      open_duration_ms: 500
    steps:
      - log:
          message: "hello"
          level: "debug"
      - set_header:
          key: "kind"
          value: "A"
      - set_body:
          value: "payload"
      - filter:
          simple: "${header.kind} == 'A'"
          steps:
            - to: "mock:filtered"
      - choice:
          when:
            - simple: "${header.kind} == 'A'"
              steps:
                - to: "mock:a"
          otherwise:
            - to: "mock:other"
      - split:
          expression: body_lines
          aggregation: collect_all
          steps:
            - to: "mock:split"
      - aggregate:
          header: "orderId"
          correlation_key: "${header.orderId}"
          completion_size: 2
      - wire_tap: "mock:tap"
      - multicast:
          steps:
            - to: "mock:left"
            - to: "mock:right"
      - script:
          language: "rhai"
          source: 'body = "ok";'
      - stop: true
"#;

        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].steps.len(), 11);

        let defs = parse_yaml(yaml).unwrap();
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].route_id(), "all-steps");
    }

    #[test]
    fn test_parse_yaml_claim_check() {
        let yaml = r#"
routes:
  - id: "cc-test"
    from: "direct:in"
    steps:
      - claim_check:
          repository: memory
          operation: set
          key: "${header.claimKey}"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes.len(), 1);
        let step = &routes[0].steps[0];
        assert!(
            matches!(step, DeclarativeStep::ClaimCheck(ClaimCheckStepDef {
            repository,
            operation,
            ..
        }) if repository == "memory" && operation == "set")
        );
    }

    #[test]
    fn test_parse_yaml_claim_check_filter_accepted() {
        let yaml = r#"
routes:
  - id: "cc-filter"
    from: "direct:in"
    steps:
      - claim_check:
          repository: memory
          operation: set
          key: "${header.claimKey}"
          filter: "someFilter"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let step = &routes[0].steps[0];
        match step {
            DeclarativeStep::ClaimCheck(def) => {
                assert_eq!(def.filter.as_deref(), Some("someFilter"));
            }
            other => panic!("expected ClaimCheck, got {other:?}"),
        }
    }

    #[test]
    fn test_load_from_file() {
        use std::io::Write;
        let temp_dir = std::env::temp_dir();
        let file_path = temp_dir.join("test_routes.yaml");

        let yaml_content = r#"
routes:
  - id: "file-route"
    from: "timer:tick"
    steps:
      - to: "log:info"
"#;

        let mut file = std::fs::File::create(&file_path).unwrap();
        file.write_all(yaml_content.as_bytes()).unwrap();

        let defs = load_from_file(&file_path).unwrap();
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].route_id(), "file-route");

        std::fs::remove_file(&file_path).ok();
    }

    /// Verifies that `log:` with a Simple Language expression is parsed into a
    /// `DeclarativeStep::Log` that carries a `ValueSourceDef::Expression`, not a bare String.
    /// This test drives the requirement that `LogStepDef.message` becomes a `ValueSourceDef`.
    #[test]
    fn test_log_step_with_simple_expression_parses_as_expression() {
        let yaml = r#"
routes:
  - id: "log-expr"
    from: "timer:tick"
    steps:
      - log:
          message:
            simple: "${header.CamelTimerCounter} World"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes.len(), 1);
        let step = &routes[0].steps[0];
        match step {
            DeclarativeStep::Log(def) => match &def.message {
                ValueSourceDef::Expression(expr) => {
                    assert_eq!(expr.language, "simple");
                    assert_eq!(expr.source, "${header.CamelTimerCounter} World");
                }
                ValueSourceDef::Literal(_) => {
                    panic!("expected Expression, got Literal")
                }
                _ => panic!("unexpected ValueSourceDef variant"),
            },
            _ => panic!("expected Log step, got {:?}", step),
        }
    }

    #[test]
    fn transform_step_sets_body() {
        let yaml = r#"
routes:
  - id: "transform-step"
    from: "timer:tick"
    steps:
      - transform:
          simple: "hello"
      - to: "log:out"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes.len(), 1);
        let steps = &routes[0].steps;
        assert_eq!(steps.len(), 2);
        assert!(matches!(&steps[0], DeclarativeStep::SetBody(_)));
    }

    #[test]
    fn transform_same_output_as_set_body() {
        let yaml_transform = r#"
routes:
  - id: "transform-eq"
    from: "timer:tick"
    steps:
      - transform:
          simple: "world"
"#;
        let yaml_set_body = r#"
routes:
  - id: "transform-eq"
    from: "timer:tick"
    steps:
      - set_body:
          simple: "world"
"#;
        let routes_t = parse_yaml_to_declarative(yaml_transform).unwrap();
        let routes_s = parse_yaml_to_declarative(yaml_set_body).unwrap();
        assert_eq!(
            format!("{:?}", routes_t[0].steps[0]),
            format!("{:?}", routes_s[0].steps[0])
        );
    }

    /// `SetHeaderIfAbsent` shares `SetHeaderStep`/`parse_value_source` but is
    /// REST-lowered (`#[serde(skip_deserializing)]`), so it cannot be authored
    /// through a YAML parse. Assert the shared gate directly on the seam.
    #[test]
    fn set_header_if_absent_shares_value_gate() {
        let value = parse_value_source(
            Some(serde_json::Value::String("Hi ${header.h}".to_string())),
            ExprSourceArgs {
                language: None,
                source: None,
                source_file: None,
                simple: None,
                rhai: None,
                jsonpath: None,
                xpath: None,
                js: None,
                minijinja: None,
                context: "set_header_if_absent",
            },
            &ScriptLoadContext::new(None),
        )
        .expect("set_header_if_absent value source parses");
        assert_eq!(
            value,
            ValueSourceDef::Expression(LanguageExpressionDef {
                language: "simple".to_string(),
                source: "Hi ${header.h}".to_string(),
            })
        );
    }

    #[test]
    fn test_parse_loop_shorthand() {
        let yaml = r#"
routes:
  - id: "loop-short"
    from: "direct:start"
    steps:
      - loop: 3
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes.len(), 1);
    }

    #[test]
    fn test_parse_loop_count_with_steps() {
        let yaml = r#"
routes:
  - id: "loop-count"
    from: "direct:start"
    steps:
      - loop:
          count: 3
          steps:
            - to: "mock:result"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes.len(), 1);
    }

    #[test]
    fn test_parse_loop_while_simple() {
        let yaml = r#"
routes:
  - id: "loop-while"
    from: "direct:start"
    steps:
      - loop:
          while:
            simple: "${body} contains 'retry'"
          steps:
            - to: "mock:retry"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes.len(), 1);
    }

    #[test]
    fn test_parse_loop_both_count_and_while_ok_at_yaml_level() {
        let yaml = r#"
routes:
  - id: "loop-both"
    from: "direct:start"
    steps:
      - loop:
          count: 3
          while:
            simple: "${body}"
          steps:
            - to: "mock:result"
"#;
        // Both fields can coexist in YAML AST — validation happens in step_resolution
        let result = parse_yaml_to_declarative(yaml);
        assert!(result.is_ok());
    }

    // ── rc-gddb2: value-source multi-key authoring must error loudly ──
    //
    // `literal`, `header`, and `property` are alternative sources for the
    // same permission field. Setting more than one is ambiguous authoring:
    // the compiler must reject it, never resolve it silently.

    #[test]
    fn parse_security_policy_permission_multi_key_resource_rejected() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      permission:
        policy: "keycloak-uma"
        resource:
          literal: "invoice"
          header: "X-Resource-Id"
    steps:
      - to: log:info
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(
            err.contains("security_policy permission resource"),
            "got: {err}"
        );
        assert!(err.contains("exactly one"), "got: {err}");
        assert!(err.contains("literal"), "got: {err}");
        assert!(err.contains("header"), "got: {err}");
    }

    #[test]
    fn parse_security_policy_permission_multi_key_action_rejected() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      permission:
        policy: "keycloak-uma"
        action:
          header: "X-Action"
          property: "route.action"
    steps:
      - to: log:info
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(
            err.contains("security_policy permission action"),
            "got: {err}"
        );
        assert!(err.contains("exactly one"), "got: {err}");
        assert!(err.contains("header"), "got: {err}");
        assert!(err.contains("property"), "got: {err}");
    }

    #[test]
    fn parse_security_policy_permission_all_three_source_keys_rejected() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      permission:
        policy: "keycloak-uma"
        resource:
          literal: "invoice"
          header: "X-Resource-Id"
          property: "route.resource"
    steps:
      - to: log:info
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(
            err.contains("security_policy permission resource"),
            "got: {err}"
        );
        assert!(err.contains("literal"), "got: {err}");
        assert!(err.contains("header"), "got: {err}");
        assert!(err.contains("property"), "got: {err}");
    }

    #[test]
    fn parse_security_policy_permission_no_source_key_rejected() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      permission:
        policy: "keycloak-uma"
        resource: {}
    steps:
      - to: log:info
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(
            err.contains("security_policy permission resource"),
            "got: {err}"
        );
        assert!(err.contains("exactly one"), "got: {err}");
        assert!(err.contains("none set"), "got: {err}");
    }

    #[test]
    fn parse_security_policy_permission_property_single_key_resolves() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      permission:
        policy: "keycloak-uma"
        resource:
          property: "route.resource"
    steps:
      - to: log:info
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let sp = routes[0].security_policy.as_ref().unwrap();
        match sp {
            DeclarativeSecurityPolicy::Permission { resource, .. } => {
                assert_eq!(
                    resource,
                    &camel_auth::PermissionValueSource::Property("route.resource".into())
                );
            }
            _ => panic!("expected Permission"),
        }
    }

    #[test]
    fn test_load_from_nonexistent_file() {
        let result = load_from_file(Path::new("/nonexistent/path/routes.yaml"));
        assert!(result.is_err());
    }

    #[test]
    fn parse_marshal_step() {
        let yaml = r#"
routes:
  - id: test
    from: "direct:in"
    steps:
      - marshal: json
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let steps = &routes[0].steps;
        assert!(
            matches!(&steps[0], DeclarativeStep::Marshal(DataFormatDef { format, .. }) if format == "json")
        );
    }

    #[test]
    fn parse_unmarshal_step() {
        let yaml = r#"
routes:
  - id: test
    from: "direct:in"
    steps:
      - unmarshal: xml
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let steps = &routes[0].steps;
        assert!(
            matches!(&steps[0], DeclarativeStep::Unmarshal(DataFormatDef { format, .. }) if format == "xml")
        );
    }

    #[test]
    fn test_parse_filter_jsonpath() {
        let yaml = r#"
routes:
  - id: "jsonpath-filter"
    from: "direct:start"
    steps:
      - filter:
          jsonpath: "$.active"
          steps:
            - to: "log:info"
"#;
        let defs = parse_yaml(yaml).unwrap();
        assert_eq!(defs.len(), 1);
    }

    #[test]
    fn test_parse_set_header_jsonpath() {
        let yaml = r#"
routes:
  - id: "jsonpath-header"
    from: "direct:start"
    steps:
      - set_header:
          key: "orderId"
          jsonpath: "$.order.id"
"#;
        let defs = parse_yaml(yaml).unwrap();
        assert_eq!(defs.len(), 1);
    }

    #[test]
    fn test_parse_set_property_literal() {
        let yaml = r#"
routes:
  - id: "property-route"
    from: "direct:start"
    steps:
      - set_property:
          name: "traceId"
          value: "abc-123"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        match &routes[0].steps[0] {
            DeclarativeStep::SetProperty(def) => {
                assert_eq!(def.key, "traceId");
                assert_eq!(
                    def.value,
                    ValueSourceDef::Literal(serde_json::Value::String("abc-123".into()))
                );
            }
            other => panic!("expected SetProperty step, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_set_body_jsonpath() {
        let yaml = r#"
routes:
  - id: "jsonpath-body"
    from: "direct:start"
    steps:
      - set_body:
          jsonpath: "$.items[0]"
"#;
        let defs = parse_yaml(yaml).unwrap();
        assert_eq!(defs.len(), 1);
    }

    #[test]
    fn test_parse_log_jsonpath() {
        let yaml = r#"
routes:
  - id: "jsonpath-log"
    from: "direct:start"
    steps:
      - log:
          message:
            jsonpath: "$.message"
"#;
        let defs = parse_yaml(yaml).unwrap();
        assert_eq!(defs.len(), 1);
    }

    #[test]
    fn test_parse_split_jsonpath() {
        let yaml = r#"
routes:
  - id: "jsonpath-split"
    from: "direct:start"
    steps:
      - split:
          expression:
            jsonpath: "$.items[*]"
          steps:
            - to: "log:info"
"#;
        let defs = parse_yaml(yaml).unwrap();
        assert_eq!(defs.len(), 1);
    }

    #[test]
    fn split_trace_item_threshold_parses() {
        let with_key: crate::route_ast::SplitStep = serde_yml::from_str(
            r#"
split:
  expression:
    jsonpath: "$.items[*]"
  trace_item_threshold: 5
  steps:
    - to: "log:info"
"#,
        )
        .unwrap();
        assert_eq!(with_key.split.trace_item_threshold, Some(5));

        let without_key: crate::route_ast::SplitStep = serde_yml::from_str(
            r#"
split:
  expression:
    jsonpath: "$.items[*]"
  steps:
    - to: "log:info"
"#,
        )
        .unwrap();
        assert_eq!(without_key.split.trace_item_threshold, None);

        let yaml = r#"
routes:
  - id: "threshold-split"
    from: "direct:start"
    steps:
      - split:
          expression:
            jsonpath: "$.items[*]"
          trace_item_threshold: 5
          steps:
            - to: "log:info"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        match &routes[0].steps[0] {
            DeclarativeStep::Split(def) => {
                assert_eq!(def.trace_item_threshold, Some(5));
            }
            other => panic!("expected Split, got {:?}", other.kind()),
        }
    }

    #[test]
    fn test_parse_choice_jsonpath() {
        let yaml = r#"
routes:
  - id: "jsonpath-choice"
    from: "direct:start"
    steps:
      - choice:
          when:
            - jsonpath: "$.priority == 'high'"
              steps:
                - to: "log:high"
          otherwise:
            - to: "log:low"
"#;
        let defs = parse_yaml(yaml).unwrap();
        assert_eq!(defs.len(), 1);
    }

    #[test]
    fn test_parse_filter_jsonpath_and_simple_fails() {
        let yaml = r#"
routes:
  - id: "jsonpath-conflict"
    from: "direct:start"
    steps:
      - filter:
          jsonpath: "$.active"
          simple: "${body} == 'test'"
          steps:
            - to: "log:info"
"#;
        let result = parse_yaml(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_filter_xpath() {
        let yaml = r#"
routes:
  - id: "xpath-filter"
    from: "direct:start"
    steps:
      - filter:
          xpath: "/orders/order[@status='pending']"
          steps:
            - to: "log:filtered"
"#;
        let routes = parse_yaml(yaml).expect("parse failed");
        assert_eq!(routes.len(), 1);
    }

    #[test]
    fn test_parse_set_header_xpath() {
        let yaml = r#"
routes:
  - id: "xpath-header"
    from: "direct:start"
    steps:
      - set_header:
          key: "title"
          xpath: "/books/book[1]/title"
      - to: "log:out"
"#;
        let routes = parse_yaml(yaml).expect("parse failed");
        assert_eq!(routes.len(), 1);
    }

    #[test]
    fn test_parse_set_body_xpath() {
        let yaml = r#"
routes:
  - id: "xpath-body"
    from: "direct:start"
    steps:
      - set_body:
          xpath: "//item[name='widget']/price"
      - to: "log:out"
"#;
        let routes = parse_yaml(yaml).expect("parse failed");
        assert_eq!(routes.len(), 1);
    }

    #[test]
    fn test_parse_log_xpath() {
        let yaml = r#"
routes:
  - id: "xpath-log"
    from: "direct:start"
    steps:
      - log:
          message:
            xpath: "/root/message"
"#;
        let routes = parse_yaml(yaml).expect("parse failed");
        assert_eq!(routes.len(), 1);
    }

    #[test]
    fn test_parse_split_xpath() {
        let yaml = r#"
routes:
  - id: "xpath-split"
    from: "direct:start"
    steps:
      - split:
          expression:
            xpath: "/catalog/book"
"#;
        let routes = parse_yaml(yaml).expect("parse failed");
        assert_eq!(routes.len(), 1);
    }

    #[test]
    fn test_parse_choice_xpath() {
        let yaml = r#"
routes:
  - id: "xpath-choice"
    from: "direct:start"
    steps:
      - choice:
          when:
            - xpath: "count(/errors/error) > 0"
              steps:
                - to: "log:error"
"#;
        let routes = parse_yaml(yaml).expect("parse failed");
        assert_eq!(routes.len(), 1);
    }

    #[test]
    fn test_parse_filter_xpath_and_simple_fails() {
        let yaml = r#"
routes:
  - id: "xpath-and-simple"
    from: "direct:start"
    steps:
      - filter:
          xpath: "/root/item"
          simple: "${header.type}"
          steps:
            - to: "log:out"
"#;
        let result = parse_yaml(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_filter_xpath_and_jsonpath_fails() {
        let yaml = r#"
routes:
  - id: "xpath-and-jsonpath"
    from: "direct:start"
    steps:
      - filter:
          xpath: "/root/item"
          jsonpath: "$.item"
          steps:
            - to: "log:out"
"#;
        let result = parse_yaml(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn validate_step_parses_to_validate_step_def() {
        let yaml = r#"
routes:
  - id: test
    from: "direct:in"
    steps:
      - validate: "schemas/order.xsd"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let step = &routes[0].steps[0];
        assert!(
            matches!(step, DeclarativeStep::Validate(ValidateStepDef { predicate }) if predicate.language == "simple" && predicate.source == "schemas/order.xsd"),
            "got: {step:?}"
        );
    }

    #[test]
    fn validate_step_does_not_break_untagged_resolution_order() {
        let yaml = r#"
routes:
  - id: test
    from: "direct:in"
    steps:
      - to: "direct:next"
      - validate: "schemas/order.xsd"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert!(matches!(routes[0].steps[0], DeclarativeStep::To(_)));
        assert!(matches!(routes[0].steps[1], DeclarativeStep::Validate(_)));
    }

    #[test]
    fn idempotent_consumer_parses_to_step_def_with_defaults() {
        let yaml = r#"
routes:
  - id: idem-test
    from: "direct:in"
    steps:
      - idempotent_consumer:
          repository: memory
          expression: "${header.messageId}"
          steps:
            - to: "log:info"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let step = &routes[0].steps[0];
        match step {
            DeclarativeStep::IdempotentConsumer(def) => {
                assert_eq!(def.repository, "memory");
                assert_eq!(def.expression.language, "simple");
                assert_eq!(def.expression.source, "${header.messageId}");
                assert_eq!(def.steps.len(), 1);
                assert!(matches!(def.steps[0], DeclarativeStep::To(_)));
                assert_eq!(def.eager, None, "eager default is None");
                assert_eq!(
                    def.remove_on_failure, None,
                    "remove_on_failure default is None"
                );
                assert_eq!(def.namespace, None, "namespace default is None");
            }
            other => panic!("expected IdempotentConsumer, got {other:?}"),
        }
    }

    #[test]
    fn idempotent_consumer_parses_namespace() {
        let yaml = r#"
routes:
  - id: idem-namespace
    from: "direct:in"
    steps:
      - idempotent_consumer:
          repository: memory
          expression: "${header.messageId}"
          namespace: "billing"
          steps:
            - to: "log:info"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        match &routes[0].steps[0] {
            DeclarativeStep::IdempotentConsumer(def) => {
                assert_eq!(def.namespace, Some("billing".to_string()));
            }
            other => panic!("expected IdempotentConsumer, got {other:?}"),
        }
    }

    #[test]
    fn idempotent_consumer_parses_eager_and_remove_on_failure_flags() {
        let yaml = r#"
routes:
  - id: idem-eager
    from: "direct:in"
    steps:
      - idempotent_consumer:
          repository: memory
          expression: "${header.messageId}"
          eager: true
          remove_on_failure: true
          steps:
            - to: "log:info"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        match &routes[0].steps[0] {
            DeclarativeStep::IdempotentConsumer(def) => {
                assert_eq!(def.eager, Some(true));
                assert_eq!(def.remove_on_failure, Some(true));
            }
            other => panic!("expected IdempotentConsumer, got {other:?}"),
        }
    }

    #[test]
    fn idempotent_consumer_rejects_empty_repository() {
        let yaml = r#"
routes:
  - id: idem-bad
    from: "direct:in"
    steps:
      - idempotent_consumer:
          repository: ""
          expression: "${header.messageId}"
          steps: []
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("repository"),
            "expected error about repository, got: {msg}"
        );
    }

    #[test]
    fn test_parse_stream_cache_shorthand() {
        let yaml = r#"
routes:
  - id: "sc-short"
    from: "direct:start"
    steps:
      - stream_cache: true
      - to: "log:out"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes.len(), 1);
        assert!(
            matches!(&routes[0].steps[0], DeclarativeStep::StreamCache(def) if def.threshold.is_none())
        );
    }

    #[test]
    fn test_parse_stream_cache_with_threshold() {
        let yaml = r#"
routes:
  - id: "sc-thresh"
    from: "direct:start"
    steps:
      - stream_cache: { threshold: 65536 }
      - to: "log:out"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes.len(), 1);
        match &routes[0].steps[0] {
            DeclarativeStep::StreamCache(def) => assert_eq!(def.threshold, Some(65536)),
            other => panic!("expected StreamCache, got {:?}", other),
        }
    }

    #[test]
    fn test_parse_stream_cache_false_rejected() {
        let yaml = r#"
routes:
  - id: "sc-false"
    from: "direct:start"
    steps:
      - stream_cache: false
"#;
        let result = parse_yaml_to_declarative(yaml);
        let err = result.unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("stream_cache: false"),
            "expected rejection message, got: {msg}"
        );
    }

    #[test]
    fn test_parse_function_step_happy_path() {
        let yaml = r#"
routes:
  - id: "fn-ok"
    from: "direct:start"
    steps:
      - function:
          runtime: deno
          source: "return { body: \"ok\" };"
          timeout_ms: 5000
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        match &routes[0].steps[0] {
            DeclarativeStep::Function(def) => {
                assert_eq!(def.runtime, "deno");
                assert_eq!(def.source, "return { body: \"ok\" };");
                assert_eq!(def.timeout_ms, Some(5000));
            }
            other => panic!("expected Function, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_function_step_rejects_bad_runtime() {
        let yaml = r#"
routes:
  - id: "fn-bad-runtime"
    from: "direct:start"
    steps:
      - function:
          runtime: node
          source: "return {};"
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(err.contains("unsupported runtime 'node'"));
        assert!(err.contains("[\"deno\"]"));
    }

    #[test]
    fn test_parse_function_step_rejects_empty_runtime_and_source() {
        let empty_runtime = r#"
routes:
  - id: "fn-empty-runtime"
    from: "direct:start"
    steps:
      - function:
          runtime: ""
          source: "return {};"
"#;
        let err = parse_yaml_to_declarative(empty_runtime)
            .unwrap_err()
            .to_string();
        assert!(err.contains("function: 'runtime' must not be empty"));

        let empty_source = r#"
routes:
  - id: "fn-empty-source"
    from: "direct:start"
    steps:
      - function:
          runtime: deno
          source: ""
"#;
        let err = parse_yaml_to_declarative(empty_source)
            .unwrap_err()
            .to_string();
        assert!(err.contains("function: 'source' must not be empty"));
    }

    #[test]
    fn test_parse_function_step_rejects_unknown_v1_keys() {
        let yaml = r#"
routes:
  - id: "fn-unknown"
    from: "direct:start"
    steps:
      - function:
          runtime: deno
          source: "return {};"
          provider: docker
"#;
        assert!(parse_yaml_to_declarative(yaml).is_err());
    }

    #[test]
    fn test_function_step_rejected_by_canonical_yaml() {
        let yaml = r#"
routes:
  - id: "fn-canonical-reject"
    from: "direct:start"
    steps:
      - function:
          runtime: deno
          source: "return {};"
          timeout_ms: 1000
"#;
        let err = parse_yaml_to_canonical(yaml, false)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("canonical v2 does not support step `function`"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_parse_yaml_empty_to_uri_rejected() {
        let yaml = r#"
routes:
  - id: test
    from: "timer:tick"
    steps:
      - to: ""
"#;
        let err = match parse_yaml(yaml) {
            Ok(_) => panic!("expected error, got success"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("URI must not be empty"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_parse_yaml_empty_wire_tap_uri_rejected() {
        let yaml = r#"
routes:
  - id: test
    from: "timer:tick"
    steps:
      - wire_tap: ""
"#;
        let err = match parse_yaml(yaml) {
            Ok(_) => panic!("expected error, got success"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("URI must not be empty"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_parse_yaml_empty_header_key_rejected() {
        let yaml = r#"
routes:
  - id: test
    from: "timer:tick"
    steps:
      - set_header:
          key: ""
          value: "test"
"#;
        let err = match parse_yaml(yaml) {
            Ok(_) => panic!("expected error, got success"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("key must not be empty"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_parse_yaml_empty_property_key_rejected() {
        let yaml = r#"
routes:
  - id: test
    from: "timer:tick"
    steps:
      - set_property:
          name: ""
          value: "test"
"#;
        let err = match parse_yaml(yaml) {
            Ok(_) => panic!("expected error, got success"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("key must not be empty"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_parse_yaml_zero_delay_rejected() {
        let yaml = r#"
routes:
  - id: test
    from: "timer:tick"
    steps:
      - delay: 0
"#;
        let err = match parse_yaml(yaml) {
            Ok(_) => panic!("expected error, got success"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("delay_ms must be > 0"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_parse_yaml_zero_throttle_rejected() {
        let yaml = r#"
routes:
  - id: test
    from: "timer:tick"
    steps:
      - throttle:
          max_requests: 0
"#;
        let err = match parse_yaml(yaml) {
            Ok(_) => panic!("expected error, got success"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("max_requests must be > 0"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_parse_yaml_zero_failure_threshold_rejected() {
        let yaml = r#"
routes:
  - id: test
    from: "timer:tick"
    circuit_breaker:
      failure_threshold: 0
      open_duration_ms: 5000
    steps:
      - to: "log:info"
"#;
        let err = match parse_yaml(yaml) {
            Ok(_) => panic!("expected error, got success"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("failure_threshold must be > 0"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn yaml_circuit_breaker_fallback_parses() {
        let yaml = r#"
routes:
  - id: "cb-fallback"
    from: "direct:start"
    circuit_breaker:
      failure_threshold: 1
      open_duration_ms: 60000
      fallback:
        - cache_peek_stale:
            repository: persistent
            key: "tile-xyz"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes.len(), 1);
        let cb = routes[0]
            .circuit_breaker
            .as_ref()
            .expect("circuit breaker should be present");
        assert_eq!(cb.fallback.len(), 1);
        match &cb.fallback[0] {
            DeclarativeStep::CachePeekStale(def) => {
                assert_eq!(def.repository.as_deref(), Some("persistent"));
                assert_eq!(def.key.language, "simple");
                assert_eq!(def.key.source, "tile-xyz");
            }
            other => panic!("expected CachePeekStale fallback step, got {other:?}"),
        }
    }

    #[test]
    fn yaml_circuit_breaker_unknown_field_rejected() {
        let yaml = r#"
routes:
  - id: "cb-unknown"
    from: "direct:start"
    circuit_breaker:
      failure_threshold: 1
      unknown_key: 1
"#;
        let err = parse_yaml_to_declarative(yaml)
            .expect_err("unknown circuit_breaker field must be rejected");
        let msg = format!("{err}");
        assert!(
            msg.contains("unknown field"),
            "expected 'unknown field' in error, got: {msg}"
        );
    }

    #[test]
    fn test_parse_yaml_empty_marshal_format_rejected() {
        let yaml = r#"
routes:
  - id: test
    from: "timer:tick"
    steps:
      - marshal: ""
"#;
        let err = match parse_yaml(yaml) {
            Ok(_) => panic!("expected error, got success"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("format must not be empty"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_parse_yaml_empty_bean_name_rejected() {
        let yaml = r#"
routes:
  - id: test
    from: "timer:tick"
    steps:
      - bean:
          name: ""
          method: "process"
"#;
        let err = match parse_yaml(yaml) {
            Ok(_) => panic!("expected error, got success"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("name must not be empty"),
            "unexpected error: {err}"
        );
    }

    // --- Template parsing tests (Phase 4) ---

    #[test]
    fn test_parse_yaml_templates_basic() {
        use crate::template::yaml::parse_yaml_templates;
        let yaml = r#"
routes: []
templates:
  - id: http-route
    parameters:
      - name: path
        default_value: /api
    routes:
      - id: "my-route"
        from: "rest:{{path}}"
        steps:
          - to: "log:info"
"#;
        let specs = parse_yaml_templates(yaml).unwrap();
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].id, "http-route");
        assert_eq!(specs[0].parameters.len(), 1);
        assert_eq!(specs[0].parameters[0].name, "path");
        assert_eq!(specs[0].routes[0]["id"], "my-route");
    }

    #[test]
    fn test_parse_yaml_templated_routes_basic() {
        use crate::template::yaml::parse_yaml_templated_routes;
        let yaml = r#"
routes: []
templated_routes:
  - route_template_ref: http-route
    route_id: my-http-route
    parameters:
      path: /users
"#;
        let specs = parse_yaml_templated_routes(yaml).unwrap();
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].route_template_ref, "http-route");
        assert_eq!(specs[0].route_id.as_deref(), Some("my-http-route"));
        assert_eq!(specs[0].parameters["path"], "/users");
    }

    #[test]
    fn test_parse_yaml_backward_compat_no_templates() {
        use crate::template::yaml::{parse_yaml_templated_routes, parse_yaml_templates};
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
"#;
        assert!(parse_yaml_templates(yaml).unwrap().is_empty());
        assert!(parse_yaml_templated_routes(yaml).unwrap().is_empty());
    }

    #[test]
    fn test_parse_json_templates_basic() {
        use crate::template::json::parse_json_templates;
        let json = r#"
{
    "routes": [],
    "templates": [
        {
            "id": "http-route",
            "parameters": [{"name": "path", "default_value": "/api"}],
            "routes": [
                {
                    "id": "my-route",
                    "from": "rest:{{path}}",
                    "steps": [{"to": "log:info"}]
                }
            ]
        }
    ]
}"#;
        let specs = parse_json_templates(json).unwrap();
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].id, "http-route");
        assert_eq!(specs[0].routes[0]["id"], "my-route");
    }

    #[test]
    fn test_parse_json_templated_routes_basic() {
        use crate::template::json::parse_json_templated_routes;
        let json = r#"
{
    "routes": [],
    "templated_routes": [
        {
            "route_template_ref": "http-route",
            "route_id": "my-route",
            "parameters": {"path": "/users"}
        }
    ]
}"#;
        let specs = parse_json_templated_routes(json).unwrap();
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].route_template_ref, "http-route");
        assert_eq!(specs[0].parameters["path"], "/users");
    }

    #[test]
    fn test_parse_json_backward_compat_no_templates() {
        use crate::template::json::{parse_json_templated_routes, parse_json_templates};
        let json = r#"
{
    "routes": [{"id": "r1", "from": "direct:start"}]
}"#;
        assert!(parse_json_templates(json).unwrap().is_empty());
        assert!(parse_json_templated_routes(json).unwrap().is_empty());
    }

    // --- Streaming split tests ---

    #[test]
    fn test_streaming_true_with_format_produces_stream_def() {
        let yaml = r#"
routes:
  - id: "stream-split"
    from: "direct:start"
    steps:
      - split:
          streaming: true
          stream:
            format: ndjson
          steps:
            - to: "mock:out"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let step = &routes[0].steps[0];
        match step {
            DeclarativeStep::Split(def) => match &def.expression {
                SplitExpressionDef::Stream(config) => {
                    assert_eq!(
                        config.format,
                        camel_api::StreamSplitFormat::Ndjson,
                        "expected Ndjson format"
                    );
                    assert_eq!(config.max_record_bytes, 1024 * 1024);
                    assert_eq!(config.batch_size, 1);
                    assert_eq!(config.chunk_size, None);
                    assert!(config.include_origin);
                }
                other => panic!("expected Stream expression, got {other:?}"),
            },
            other => panic!("expected Split step, got {other:?}"),
        }
    }

    #[test]
    fn test_streaming_true_without_stream_uses_defaults() {
        let yaml = r#"
routes:
  - id: "stream-split-defaults"
    from: "direct:start"
    steps:
      - split:
          streaming: true
          steps:
            - to: "mock:out"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let step = &routes[0].steps[0];
        match step {
            DeclarativeStep::Split(def) => match &def.expression {
                SplitExpressionDef::Stream(config) => {
                    assert_eq!(
                        config.format,
                        camel_api::StreamSplitFormat::Auto,
                        "expected Auto format"
                    );
                    assert_eq!(config.max_record_bytes, 1024 * 1024);
                    assert_eq!(config.batch_size, 1);
                    assert!(config.include_origin);
                }
                other => panic!("expected Stream expression, got {other:?}"),
            },
            other => panic!("expected Split step, got {other:?}"),
        }
    }

    #[test]
    fn test_missing_streaming_defaults_false() {
        let yaml = r#"
routes:
  - id: "no-streaming"
    from: "direct:start"
    steps:
      - split:
          expression: body_lines
          steps:
            - to: "mock:out"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let step = &routes[0].steps[0];
        match step {
            DeclarativeStep::Split(def) => {
                assert_eq!(
                    def.expression,
                    SplitExpressionDef::BodyLines,
                    "expected BodyLines when streaming is not set"
                );
            }
            other => panic!("expected Split step, got {other:?}"),
        }
    }

    #[test]
    fn test_streaming_true_with_format_zip_produces_zip_def() {
        let yaml = r#"
routes:
  - id: "zip-split-test"
    from: "direct:start"
    steps:
      - split:
          streaming: true
          stream:
            format: zip
          steps:
            - to: "mock:out"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let step = &routes[0].steps[0];
        match step {
            DeclarativeStep::Split(def) => match &def.expression {
                SplitExpressionDef::Stream(config) => {
                    assert_eq!(
                        config.format,
                        camel_api::StreamSplitFormat::Zip,
                        "expected Zip format"
                    );
                    assert_eq!(config.max_record_bytes, 1024 * 1024);
                    assert_eq!(config.batch_size, 1);
                    assert_eq!(config.chunk_size, None);
                    assert!(config.include_origin);
                }
                other => panic!("expected Stream expression, got {other:?}"),
            },
            other => panic!("expected Split step, got {other:?}"),
        }
    }

    #[test]
    fn test_streaming_true_with_format_tar_produces_tar_def() {
        let yaml = r#"
routes:
  - id: "tar-split-test"
    from: "direct:start"
    steps:
      - split:
          streaming: true
          stream:
            format: tar
          steps:
            - to: "mock:out"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let step = &routes[0].steps[0];
        match step {
            DeclarativeStep::Split(def) => match &def.expression {
                SplitExpressionDef::Stream(config) => {
                    assert_eq!(
                        config.format,
                        camel_api::StreamSplitFormat::Tar,
                        "expected Tar format"
                    );
                    assert_eq!(config.max_record_bytes, 1024 * 1024);
                    assert_eq!(config.batch_size, 1);
                    assert_eq!(config.chunk_size, None);
                    assert!(config.include_origin);
                }
                other => panic!("expected Stream expression, got {other:?}"),
            },
            other => panic!("expected Split step, got {other:?}"),
        }
    }

    #[test]
    fn test_streaming_true_with_format_tar_gz_produces_tar_gz_def() {
        let yaml = r#"
routes:
  - id: "tar-gz-split-test"
    from: "direct:start"
    steps:
      - split:
          streaming: true
          stream:
            format: tar.gz
          steps:
            - to: "mock:out"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let step = &routes[0].steps[0];
        match step {
            DeclarativeStep::Split(def) => match &def.expression {
                SplitExpressionDef::Stream(config) => {
                    assert_eq!(
                        config.format,
                        camel_api::StreamSplitFormat::TarGz,
                        "expected TarGz format"
                    );
                    assert_eq!(config.max_record_bytes, 1024 * 1024);
                    assert_eq!(config.batch_size, 1);
                    assert_eq!(config.chunk_size, None);
                    assert!(config.include_origin);
                }
                other => panic!("expected Stream expression, got {other:?}"),
            },
            other => panic!("expected Split step, got {other:?}"),
        }
    }

    #[test]
    fn test_yaml_to_json_value_conversion() {
        use crate::template::yaml::parse_yaml_templates;
        let yaml = r#"
routes: []
templates:
  - id: num-tpl
    routes:
      - id: num-route
        count: 42
        ratio: 3.5
        enabled: true
        nothing: null
"#;
        let specs = parse_yaml_templates(yaml).unwrap();
        assert_eq!(specs[0].routes[0]["count"], 42);
        assert_eq!(specs[0].routes[0]["ratio"], 3.5);
        assert_eq!(specs[0].routes[0]["enabled"], true);
        assert_eq!(specs[0].routes[0]["nothing"], serde_json::Value::Null);
    }

    // --- doTry parse tests ---

    #[test]
    fn do_try_parses_minimal_form() {
        let yaml = r#"
- do_try:
    steps:
      - to: "log:try"
"#;
        let steps: Vec<RouteDslStep> = serde_yml::from_str(yaml).unwrap();
        assert_eq!(steps.len(), 1);
        match &steps[0] {
            RouteDslStep::DoTry(d) => {
                assert_eq!(d.do_try.steps.len(), 1);
                assert!(d.do_try.catch.is_empty());
                assert!(d.do_try.finally.is_none());
            }
            other => panic!("expected DoTry, got {:?}", other),
        }
    }

    #[test]
    fn do_try_parses_full_form_with_catch_and_finally() {
        let yaml = r#"
- do_try:
    steps:
      - to: "log:try"
    catch:
      - exception: ["ProcessorError"]
        on_when: "${body} contains 'x'"
        disposition: propagate
        steps:
          - to: "log:caught"
      - when: "${exchangeProperty.CamelExceptionKind} == 'Io'"
        steps:
          - to: "log:io"
      - exception: ["*"]
        steps:
          - to: "log:all"
    finally:
      on_when: "${header.cleanup} == 'true'"
      steps:
        - to: "log:fin"
"#;
        let steps: Vec<RouteDslStep> = serde_yml::from_str(yaml).unwrap();
        match &steps[0] {
            RouteDslStep::DoTry(d) => {
                assert_eq!(d.do_try.catch.len(), 3);
                let c0 = &d.do_try.catch[0];
                assert_eq!(
                    c0.exception.as_deref().unwrap(),
                    &["ProcessorError".to_string()][..]
                );
                assert!(c0.on_when.is_some());
                assert_eq!(c0.steps.len(), 1, "catch clause must have steps field");
                let c1 = &d.do_try.catch[1];
                assert!(c1.when.is_some());
                let c2 = &d.do_try.catch[2];
                assert_eq!(c2.exception.as_deref().unwrap(), &["*".to_string()][..]);
                let f = d.do_try.finally.as_ref().unwrap();
                assert!(f.on_when.is_some());
                assert_eq!(f.steps.len(), 1);
            }
            other => panic!("expected DoTry, got {:?}", other),
        }
    }

    #[test]
    fn do_try_rejects_continued_disposition_at_yaml_level() {
        let yaml = r#"
routes:
  - id: "test-continued-reject"
    from: "direct:start"
    steps:
      - do_try:
          steps:
            - to: "log:try"
          catch:
            - exception: ["ProcessorError"]
              disposition: continued
              steps:
                - to: "log:catch"
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(result.is_err(), "Continued disposition should be rejected");
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("unsupported disposition `Continued`"),
            "error should mention Continued rejection: {err}"
        );
    }

    #[test]
    fn do_try_defaults_to_handled_disposition() {
        let yaml = r#"
- do_try:
    steps:
      - to: "log:try"
    catch:
      - exception: ["*"]
        steps:
          - to: "log:catch"
"#;
        let steps: Vec<RouteDslStep> = serde_yml::from_str(yaml).unwrap();
        match &steps[0] {
            RouteDslStep::DoTry(d) => {
                let c0 = &d.do_try.catch[0];
                assert_eq!(
                    c0.disposition,
                    camel_api::error_handler::ExceptionDisposition::Handled,
                    "default disposition should be Handled"
                );
            }
            other => panic!("expected DoTry, got {:?}", other),
        }
    }

    // ── Negative tests for spec §7.2 parse-time validation rules ──

    #[test]
    fn do_try_rejects_both_exception_and_when() {
        // Spec §7.2 Rule 1: matcher exclusivity — cannot have both `exception` and `when`.
        let yaml = r#"
- do_try:
    steps:
      - to: "log:try"
    catch:
      - exception: ["ProcessorError"]
        when: "${body} == 'x'"
        steps:
          - to: "log:caught"
"#;
        let steps: Vec<RouteDslStep> = serde_yml::from_str(yaml).unwrap();
        let decl = route_step_to_declarative_step(
            steps.into_iter().next().unwrap(),
            &ScriptLoadContext::new(None),
        );
        assert!(
            decl.is_err(),
            "must reject catch clause with both `exception` and `when`"
        );
    }

    #[test]
    fn do_try_rejects_on_when_without_matcher() {
        // Spec §7.2 Rule 1 + Rule 2: `on_when` requires `exception` as the main matcher;
        // no matcher at all is rejected by Rule 1.
        let yaml = r#"
- do_try:
    steps:
      - to: "log:try"
    catch:
      - on_when: "${body} == 'x'"
        steps:
          - to: "log:caught"
"#;
        let steps: Vec<RouteDslStep> = serde_yml::from_str(yaml).unwrap();
        let decl = route_step_to_declarative_step(
            steps.into_iter().next().unwrap(),
            &ScriptLoadContext::new(None),
        );
        assert!(
            decl.is_err(),
            "must reject catch clause with `on_when` but no matcher"
        );
    }

    #[test]
    fn do_try_rejects_star_mixed_with_other_variants() {
        // Spec §7.2 Rule 3: `"*"` isolation — cannot mix with other variant names.
        let yaml = r#"
- do_try:
    steps:
      - to: "log:try"
    catch:
      - exception: ["*", "ProcessorError"]
        steps:
          - to: "log:caught"
"#;
        let steps: Vec<RouteDslStep> = serde_yml::from_str(yaml).unwrap();
        let decl = route_step_to_declarative_step(
            steps.into_iter().next().unwrap(),
            &ScriptLoadContext::new(None),
        );
        assert!(
            decl.is_err(),
            "must reject catch clause with `*` mixed with other variants"
        );
    }

    #[test]
    fn do_try_rejects_empty_try_steps() {
        // Spec §7.2 Rule 4: try steps must be non-empty.
        let yaml = r#"
- do_try:
    steps: []
"#;
        let steps: Vec<RouteDslStep> = serde_yml::from_str(yaml).unwrap();
        let decl = route_step_to_declarative_step(
            steps.into_iter().next().unwrap(),
            &ScriptLoadContext::new(None),
        );
        assert!(decl.is_err(), "must reject doTry with empty `steps`");
    }

    #[test]
    fn do_try_rejects_empty_catch_steps() {
        // Spec §7.2 Rule 4: catch clause steps must be non-empty.
        let yaml = r#"
- do_try:
    steps:
      - to: "log:try"
    catch:
      - exception: ["*"]
        steps: []
"#;
        let steps: Vec<RouteDslStep> = serde_yml::from_str(yaml).unwrap();
        let decl = route_step_to_declarative_step(
            steps.into_iter().next().unwrap(),
            &ScriptLoadContext::new(None),
        );
        assert!(decl.is_err(), "must reject catch clause with empty `steps`");
    }

    #[test]
    fn do_try_rejects_empty_finally_steps() {
        // Spec §7.2 Rule 4: finally steps must be non-empty.
        let yaml = r#"
- do_try:
    steps:
      - to: "log:try"
    finally:
      steps: []
"#;
        let steps: Vec<RouteDslStep> = serde_yml::from_str(yaml).unwrap();
        let decl = route_step_to_declarative_step(
            steps.into_iter().next().unwrap(),
            &ScriptLoadContext::new(None),
        );
        assert!(decl.is_err(), "must reject finally with empty `steps`");
    }

    #[test]
    fn do_try_rejects_on_when_with_when_only() {
        // Spec §7.2 Rule 2: `on_when` allowed ONLY when `exception` is the main matcher.
        // `on_when` alongside `when` (alone) is a hard error.
        let yaml = r#"
- do_try:
    steps:
      - to: "log:try"
    catch:
      - when: "${body} == 'x'"
        on_when: "${header.flag} == true"
        steps:
          - to: "log:caught"
"#;
        let steps: Vec<RouteDslStep> = serde_yml::from_str(yaml).unwrap();
        let decl = route_step_to_declarative_step(
            steps.into_iter().next().unwrap(),
            &ScriptLoadContext::new(None),
        );
        assert!(
            decl.is_err(),
            "must reject catch clause with `on_when` when `when` (not `exception`) is the matcher"
        );
    }

    #[test]
    fn do_try_rejects_catch_clause_without_matcher() {
        // Spec §7.2 Rule 1: catch clause must have exactly one matcher (`exception` OR `when`).
        // Having neither is a hard error.
        let yaml = r#"
- do_try:
    steps:
      - to: "log:try"
    catch:
      - steps:
          - to: "log:caught"
"#;
        let steps: Vec<RouteDslStep> = serde_yml::from_str(yaml).unwrap();
        let decl = route_step_to_declarative_step(
            steps.into_iter().next().unwrap(),
            &ScriptLoadContext::new(None),
        );
        assert!(
            decl.is_err(),
            "must reject catch clause with neither `exception` nor `when`"
        );
    }

    #[test]
    fn do_try_rejects_empty_exception_list() {
        // An empty `exception: []` is a silent never-match; reject explicitly.
        let yaml = r#"
- do_try:
    steps:
      - to: "log:try"
    catch:
      - exception: []
        steps:
          - to: "log:caught"
"#;
        let steps: Vec<RouteDslStep> = serde_yml::from_str(yaml).unwrap();
        let decl = route_step_to_declarative_step(
            steps.into_iter().next().unwrap(),
            &ScriptLoadContext::new(None),
        );
        assert!(
            decl.is_err(),
            "must reject catch clause with empty `exception` list"
        );
    }

    #[test]
    fn do_try_rejects_blank_exception_variant_name() {
        // Blank variant names like `""` or `"  "` are silent never-matches; reject.
        let yaml = r#"
- do_try:
    steps:
      - to: "log:try"
    catch:
      - exception: [""]
        steps:
          - to: "log:caught"
"#;
        let steps: Vec<RouteDslStep> = serde_yml::from_str(yaml).unwrap();
        let decl = route_step_to_declarative_step(
            steps.into_iter().next().unwrap(),
            &ScriptLoadContext::new(None),
        );
        assert!(
            decl.is_err(),
            "must reject catch clause with blank variant name in `exception`"
        );
    }

    // ── YAML format annotation tests ──

    #[test]
    fn semantic_error_carries_yaml_format_prefix() {
        // A semantic error (empty route id) must be prefixed with "YAML DSL error:".
        let yaml = r#"
routes:
  - id: ""
    from: "timer:tick"
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(
            err.contains("YAML DSL error:"),
            "expected YAML DSL error prefix, got: {err}"
        );
        assert!(
            err.contains("must not be empty"),
            "expected original error message, got: {err}"
        );
    }

    #[test]
    fn yaml_parse_error_carries_format_prefix() {
        // A parse error from serde_yml must be wrapped with "YAML DSL error:".
        let yaml = r#"
routes:
  - id: [invalid
    from: "timer:tick"
"#;
        let err = match parse_yaml(yaml) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("expected parse error"),
        };
        assert!(
            err.contains("YAML DSL error:"),
            "expected YAML DSL error prefix, got: {err}"
        );
        assert!(
            err.contains("YAML parse error"),
            "expected original parse error message, got: {err}"
        );
    }

    #[test]
    fn scatter_gather_lowers_to_multicast() {
        let yaml = r#"
routes:
  - id: sg-route
    from: direct:start
    steps:
      - scatter_gather:
          endpoints:
            - direct:a
            - direct:b
            - direct:c
          aggregation: collect_all
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].steps.len(), 1);

        match &routes[0].steps[0] {
            DeclarativeStep::Multicast(def) => {
                assert_eq!(def.steps.len(), 3);
                assert!(matches!(def.steps[0], DeclarativeStep::To(_)));
                assert!(matches!(def.steps[1], DeclarativeStep::To(_)));
                assert!(matches!(def.steps[2], DeclarativeStep::To(_)));
                assert_eq!(def.aggregation, MulticastAggregationDef::CollectAll);
                assert!(def.parallel);
                assert!(def.parallel_limit.is_none());
                assert!(!def.stop_on_exception);
            }
            other => panic!("expected Multicast, got {:?}", other.kind()),
        }
    }

    #[test]
    fn scatter_gather_default_aggregation_is_last_wins() {
        let yaml = r#"
routes:
  - id: sg-route
    from: direct:start
    steps:
      - scatter_gather:
          endpoints:
            - direct:a
            - direct:b
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        match &routes[0].steps[0] {
            DeclarativeStep::Multicast(def) => {
                assert_eq!(def.aggregation, MulticastAggregationDef::LastWins);
            }
            other => panic!("expected Multicast, got {:?}", other.kind()),
        }
    }

    #[test]
    fn scatter_gather_rejects_empty_endpoint() {
        let yaml = r#"
routes:
  - id: sg-route
    from: direct:start
    steps:
      - scatter_gather:
          endpoints:
            - "  "
          aggregation: collect_all
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("must not be empty")
        );
    }

    #[test]
    fn scatter_gather_rejects_bad_aggregation() {
        let yaml = r#"
routes:
  - id: sg-route
    from: direct:start
    steps:
      - scatter_gather:
          endpoints:
            - direct:a
          aggregation: bad_strategy
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("unknown aggregation strategy")
        );
    }

    // ── REST expansion tests (Phase 1 Task 3) ──

    #[test]
    fn rest_block_expands_to_routes_in_parse_yaml_to_declarative() {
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
      - method: POST
        operation_id: createUser
        to: bean:createUser
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes.len(), 2);

        // First route: GET /users/{id}
        assert_eq!(routes[0].route_id, "getUser");
        assert!(routes[0].from.contains("httpMethod=GET"));
        assert!(routes[0].from.contains("0.0.0.0:8080"));
        assert!(routes[0].from.contains("/users/{id}"));

        // Second route: POST /users
        assert_eq!(routes[1].route_id, "createUser");
        assert!(routes[1].from.contains("httpMethod=POST"));
        assert!(routes[1].from.contains("0.0.0.0:8080"));
    }

    #[test]
    fn rest_block_expands_to_routes_in_parse_yaml() {
        let yaml = r#"
rest:
  - host: 0.0.0.0
    port: 8080
    path: /api
    operations:
      - method: GET
        path: /items
        operation_id: listItems
        to: bean:listHandler
"#;
        let defs = parse_yaml(yaml).unwrap();
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].route_id(), "listItems");
        assert!(defs[0].from_uri().contains("httpMethod=GET"));
    }

    #[test]
    fn rest_and_routes_together_expands_both() {
        let yaml = r#"
routes:
  - id: normal-route
    from: direct:start
    steps:
      - to: log:info
rest:
  - path: /api
    operations:
      - method: GET
        operation_id: getApi
        to: bean:handler
      - method: POST
        operation_id: postApi
        to: bean:creator
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        // 1 normal route + 2 REST-expanded routes = 3 total
        assert_eq!(routes.len(), 3);

        // First is the normal route (preserves order from YAML)
        assert_eq!(routes[0].route_id, "normal-route");
        assert_eq!(routes[0].from, "direct:start");

        // Then REST-expanded routes
        assert_eq!(routes[1].route_id, "getApi");
        assert_eq!(routes[2].route_id, "postApi");
    }

    #[test]
    fn rest_duplicate_operation_id_is_rejected() {
        let yaml = r#"
rest:
  - path: /users
    operations:
      - method: GET
        path: /{id}
        operation_id: duplicateOp
        to: bean:svc
  - path: /orders
    operations:
      - method: GET
        path: /{id}
        operation_id: duplicateOp
        to: bean:other
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("duplicate route id"),
            "expected duplicate route id error, got: {err}"
        );
        assert!(
            err.contains("duplicateOp"),
            "expected error to mention the duplicate id, got: {err}"
        );
    }

    #[test]
    fn rest_route_id_conflict_with_normal_route_is_rejected() {
        let yaml = r#"
routes:
  - id: conflictRoute
    from: direct:start
rest:
  - path: /api
    operations:
      - method: GET
        operation_id: conflictRoute
        to: bean:handler
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("duplicate route id"),
            "expected duplicate route id error, got: {err}"
        );
    }

    #[test]
    fn rest_with_multiple_verbs_all_expanded() {
        let yaml = r#"
rest:
  - path: /items
    operations:
      - method: GET
        to: bean:list
      - method: POST
        operation_id: createItem
        to: bean:create
      - method: PUT
        operation_id: updateItem
        to: bean:update
      - method: DELETE
        operation_id: deleteItem
        to: bean:delete
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes.len(), 4);
        // Declaration order (Vec), not alphabetical
        assert!(routes[0].from.contains("httpMethod=GET"));
        assert!(routes[1].from.contains("httpMethod=POST"));
        assert!(routes[2].from.contains("httpMethod=PUT"));
        assert!(routes[3].from.contains("httpMethod=DELETE"));
    }

    #[test]
    fn rest_op_without_method_fails_to_parse() {
        let yaml = r#"
rest:
  - host: 0.0.0.0
    port: 8080
    path: /api
    operations:
      - path: /health
        to: direct:a
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err();
        assert!(
            err.to_string().to_lowercase().contains("method"),
            "expected method-related parse error, got: {err}"
        );
    }

    #[test]
    fn extract_rest_blocks_returns_ast_without_lowering() {
        let yaml = r#"
rest:
  - host: 0.0.0.0
    port: 9090
    path: /api/users
    operations:
      - method: GET
        operation_id: listUsers
        to: direct:listUsers
routes:
  - id: dummy
    from: timer:tick
    steps:
      - to: log:info
"#;
        let blocks = extract_rest_blocks(yaml).expect("YAML should parse");
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].path, "/api/users");
        assert_eq!(blocks[0].operations.len(), 1);
        assert_eq!(blocks[0].operations[0].method, "GET");
    }

    #[test]
    fn extract_rest_blocks_empty_when_no_rest() {
        let yaml = r#"
routes:
  - id: dummy
    from: timer:tick
    steps:
      - to: log:info
"#;
        let blocks = extract_rest_blocks(yaml).expect("YAML should parse");
        assert!(blocks.is_empty());
    }

    #[test]
    fn load_from_file_rejects_oversized_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("oversized.yaml");
        std::fs::write(&path, "routes: []").unwrap();
        // Extend the file past the 16 MiB cap (sparse file, no actual disk usage)
        let file = File::create(&path).unwrap();
        file.set_len(16 * 1024 * 1024 + 1).unwrap();
        drop(file);

        let err = match load_from_file(&path) {
            Ok(_) => panic!("expected oversized file error"),
            Err(e) => e,
        };
        assert!(
            err.to_string().contains("exceeds max"),
            "expected size cap error, got: {err}"
        );
    }

    /// Asserts the first step is a `set_header` whose literal value resolved
    /// to `expected` with STRING typing (the wave-E canon: a substituted
    /// leaf keeps string typing). `set_header.value` is the real string-typed
    /// RouteDsl field used for the rev-2 loader tests — `RouteDslRoute` has
    /// no `title` metadata field, so the spec's `title` placeholder lives on
    /// the header value here.
    fn assert_set_header_value(routes: &[RouteDefinition], expected: &str) {
        match &routes[0].steps()[0] {
            camel_core::route::BuilderStep::DeclarativeSetHeader { key, value } => {
                assert_eq!(key, "k");
                assert_eq!(
                    value,
                    &ValueSourceDef::Literal(serde_json::Value::String(expected.into()))
                );
            }
            other => panic!("expected set_header step, got: {other:?}"),
        }
    }

    fn write_route_file(dir: &tempfile::TempDir, name: &str, body: &str) -> std::path::PathBuf {
        let path = dir.path().join(name);
        std::fs::write(&path, body).unwrap();
        path
    }

    /// Asserts the first step is a `throttle` whose compiled config carries
    /// `max_requests == expected` (the integer-probe acceptance shape).
    fn assert_throttle_max_requests(routes: &[RouteDefinition], expected: usize) {
        match &routes[0].steps()[0] {
            camel_core::route::BuilderStep::Throttle { config, .. } => {
                assert_eq!(config.max_requests, expected);
            }
            other => panic!("expected throttle step, got: {other:?}"),
        }
    }

    /// The demo shape: `throttle.max_requests` driven by an env placeholder
    /// with an integer default — loads via the typed probe, unset case.
    #[test]
    fn load_from_file_with_env_int_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "throttle-int-default.yaml",
            "routes:\n  - id: throttle-int\n    from: \"direct:start\"\n    steps:\n      - throttle:\n          max_requests: ${env:DWD_WARM_MAX_REQUESTS:-2}\n          period_secs: 1\n",
        );

        let routes = load_from_file_with_env(&path, &|_| None).unwrap();
        assert_throttle_max_requests(&routes, 2);
    }

    #[test]
    fn load_from_file_with_env_int_lookup_five() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "throttle-int-five.yaml",
            "routes:\n  - id: throttle-int\n    from: \"direct:start\"\n    steps:\n      - throttle:\n          max_requests: ${env:DWD_WARM_MAX_REQUESTS:-2}\n          period_secs: 1\n",
        );

        let routes = load_from_file_with_env(&path, &|name| {
            (name == "DWD_WARM_MAX_REQUESTS").then(|| "5".into())
        })
        .unwrap();
        assert_throttle_max_requests(&routes, 5);
    }

    #[test]
    fn unresolved_int_position_names_variable() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "throttle-unresolved.yaml",
            "routes:\n  - id: throttle-unresolved\n    from: \"direct:start\"\n    steps:\n      - throttle:\n          max_requests: ${env:NOPE}\n          period_secs: 1\n",
        );

        let err = match load_from_file_with_env(&path, &|_| None) {
            Ok(_) => panic!("expected unset env error"),
            Err(e) => e,
        };
        let msg = err.to_string();
        assert!(
            msg.contains("NOPE"),
            "expected var name in error, got: {msg}"
        );
        assert!(
            msg.contains("not set"),
            "expected lowercase 'not set', got: {msg}"
        );
        assert!(
            !msg.contains("did not match"),
            "must not leak serde error, got: {msg}"
        );
    }

    #[test]
    fn embedded_token_int_position_fails() {
        // An embedded token (`p-${env:...}`) is never provenance, so the
        // probe has no candidates — the pass-1 type error stands.
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "throttle-embedded.yaml",
            "routes:\n  - id: throttle-embedded\n    from: \"direct:start\"\n    steps:\n      - throttle:\n          max_requests: p-${env:RC_N:-2}\n          period_secs: 1\n",
        );

        let err = match load_from_file_with_env(&path, &|_| None) {
            Ok(_) => panic!("expected embedded-token int position to fail"),
            Err(e) => e,
        };
        let msg = err.to_string();
        assert!(
            msg.contains("did not match any variant"),
            "expected the pass-1 type error, got: {msg}"
        );
        assert!(
            !msg.contains("not set"),
            "resolvable default must not surface the env error, got: {msg}"
        );
    }

    #[test]
    fn notanumber_int_position_fails() {
        // `notanumber` is not a clean integer — no candidate, pass-1 error.
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "throttle-notanumber.yaml",
            "routes:\n  - id: throttle-notanumber\n    from: \"direct:start\"\n    steps:\n      - throttle:\n          max_requests: ${env:RC_J:-notanumber}\n          period_secs: 1\n",
        );

        let err = match load_from_file_with_env(&path, &|_| None) {
            Ok(_) => panic!("expected non-integer default to fail"),
            Err(e) => e,
        };
        assert!(
            err.to_string().contains("did not match any variant"),
            "expected the pass-1 type error, got: {}",
            err
        );
    }

    #[test]
    fn load_from_file_interpolates_string_placeholder() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "string-env.yaml",
            "routes:\n  - id: string-env\n    from: \"direct:start\"\n    steps:\n      - set_header:\n          key: k\n          value: ${env:RC_T:-hello}\n",
        );

        let routes = load_from_file(&path).unwrap();
        assert_set_header_value(&routes, "hello");
    }

    #[test]
    fn load_from_file_int_placeholder_loads_via_probe() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "throttle-env.yaml",
            "routes:\n  - id: throttle-env\n    from: \"direct:start\"\n    steps:\n      - throttle:\n          max_requests: ${env:MY_LIMIT:-2}\n          period_secs: 1\n",
        );

        // The typed probe coerces the integer position after the failed
        // typed parse — the same load outcome discovery's YAML arm produces
        // for the same file (boot parity), never the named-variable error.
        let routes = load_from_file(&path).unwrap();
        assert_throttle_max_requests(&routes, 2);
    }

    #[test]
    fn load_from_file_unset_no_default_errors_named() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "unset-no-def.yaml",
            "routes:\n  - id: unset-no-def\n    from: \"direct:start\"\n    steps:\n      - set_header:\n          key: k\n          value: ${env:UNSET_NO_DEF_xyz}\n",
        );

        let err = match load_from_file(&path) {
            Ok(_) => panic!("expected unset env error"),
            Err(e) => e,
        };
        let msg = err.to_string();
        assert!(
            msg.contains("UNSET_NO_DEF_xyz"),
            "expected var name in error, got: {msg}"
        );
        assert!(
            msg.contains("not set"),
            "expected lowercase 'not set', got: {msg}"
        );
        assert!(
            !msg.contains("did not match"),
            "must not leak serde error, got: {msg}"
        );
        assert!(
            !msg.contains("invalid type"),
            "must not leak serde error, got: {msg}"
        );
    }

    #[test]
    fn load_from_file_ambient_env_ignored_by_default_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "ambient.yaml",
            "routes:\n  - id: ambient\n    from: \"direct:start\"\n    steps:\n      - set_header:\n          key: k\n          value: ${env:RC93WCT_VAR:-hello}\n",
        );

        let _guard = EnvGuard::set("RC93WCT_VAR", "goodbye");
        let routes = load_from_file(&path).unwrap();
        assert_set_header_value(&routes, "hello");
    }

    #[test]
    fn load_from_file_with_env_injection_point() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "injected.yaml",
            "routes:\n  - id: injected\n    from: \"direct:start\"\n    steps:\n      - set_header:\n          key: k\n          value: ${env:RC93WCT_VAR:-hello}\n",
        );

        let routes = load_from_file_with_env(&path, &|_| Some("goodbye".into())).unwrap();
        assert_set_header_value(&routes, "goodbye");
    }

    #[test]
    fn load_from_file_commented_no_default_placeholder_harmless() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "commented.yaml",
            "# ${env:RC_C}\nroutes:\n  - id: commented\n    from: \"direct:start\"\n    steps:\n      - set_header:\n          key: k\n          value: \"literal\"\n",
        );

        let routes = load_from_file(&path).unwrap();
        assert_set_header_value(&routes, "literal");
    }

    #[test]
    fn load_from_file_roundtrip_fragile_fails_with_parse_error_not_env_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "roundtrip-fragile.yaml",
            "routes:\n  - id: roundtrip-fragile\n    from: \"direct:start\"\n    steps:\n      - set_header:\n          key: k\n          value: !mytag ${env:RC_T:-hello}\n",
        );

        let err = match load_from_file(&path) {
            Ok(_) => panic!("expected tagged-node route to fail typed deserialization"),
            Err(e) => e,
        };
        let msg = err.to_string();
        // The placeholder is resolvable (default `hello`), so the failure is
        // the document's own parse/deserialization error — the tagged node
        // fails typed deserialization under both strategies — never the
        // interpolation-layer env wording.
        assert!(
            !msg.contains("not set"),
            "resolvable placeholder must not surface the env error, got: {msg}"
        );
        assert!(
            !msg.contains("RC_T"),
            "resolvable placeholder must not name the env var, got: {msg}"
        );
        assert!(
            msg.contains("YAML parse error"),
            "expected the document's own parse error, got: {msg}"
        );
    }

    #[test]
    fn discovery_and_load_from_file_agree_on_int_placeholder() {
        let _guard = EnvGuard::remove("MY_LIMIT");
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "parity.yaml",
            "routes:\n  - id: parity\n    from: \"direct:start\"\n    steps:\n      - throttle:\n          max_requests: ${env:MY_LIMIT:-2}\n          period_secs: 1\n",
        );
        let pattern = path.to_string_lossy().to_string();

        // Both arms load the int placeholder through the typed probe with
        // the same coerced value (boot parity).
        let discovery_routes = crate::discovery::discover_routes(&[pattern]).unwrap();
        assert_eq!(discovery_routes.len(), 1);
        assert_throttle_max_requests(&discovery_routes, 2);

        let loaded = load_from_file(&path).unwrap();
        assert_throttle_max_requests(&loaded, 2);
    }

    // --- extract_rest_blocks_from_file_with_env (rc-gykds) ---

    #[test]
    fn extract_rest_from_file_string_default_resolves() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "rest-string.yaml",
            "rest:\n  - host: ${env:HOST:-0.0.0.0}\n    port: 9090\n    path: /api/users\n    operations:\n      - method: GET\n        operation_id: listUsers\n        to: direct:listUsers\n",
        );

        let rest = extract_rest_blocks_from_file_with_env(&path, &|_| None).unwrap();
        assert_eq!(rest[0].host, "0.0.0.0");
    }

    #[test]
    fn extract_rest_from_file_int_default_coerces() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "rest-int.yaml",
            "rest:\n  - host: 127.0.0.1\n    port: ${env:PORT:-8080}\n",
        );

        let rest = extract_rest_blocks_from_file_with_env(&path, &|_| None)
            .expect("int placeholder with a clean default must coerce via the probe");
        assert_eq!(rest[0].port, 8080);
    }

    #[test]
    fn extract_rest_from_file_int_notanumber_fails_type_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "rest-int-bad.yaml",
            "rest:\n  - host: 127.0.0.1\n    port: ${env:PORT:-notanumber}\n",
        );

        let err = match extract_rest_blocks_from_file_with_env(&path, &|_| None) {
            Ok(_) => panic!("expected a non-numeric default to keep the type mismatch"),
            Err(e) => e,
        };
        let msg = err.to_string();
        // Plain `u16` field, so the error class is the shim's type-mismatch
        // wording (`expected unsigned integer, found string`) — the same
        // class as the loader's boot-parity int test (which asserts the
        // untagged-variant wording for an enum field), NOT the named-variable
        // doc error. The probe has no candidate (`notanumber` is not a clean
        // integer), so the first-pass error stands.
        assert!(
            msg.contains("type mismatch")
                && msg.contains("expected unsigned integer")
                && msg.contains("found string"),
            "expected type-mismatch wording, got: {msg}"
        );
        assert!(
            !msg.contains("not set"),
            "int placeholder with default must not surface the named-var error, got: {msg}"
        );
        assert!(
            !msg.contains("Environment variable"),
            "int placeholder with default must not name the env var, got: {msg}"
        );
    }

    #[test]
    fn extract_rest_from_file_int_leading_zero_keeps_first_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "rest-int-leading-zero.yaml",
            "rest:\n  - host: 127.0.0.1\n    port: ${env:PORT:-007}\n",
        );

        let err = match extract_rest_blocks_from_file_with_env(&path, &|_| None) {
            Ok(_) => panic!("`007` is not a clean integer candidate, so the error stands"),
            Err(e) => e,
        };
        let msg = err.to_string();
        assert!(
            msg.contains("type mismatch")
                && msg.contains("expected unsigned integer")
                && msg.contains("found string"),
            "expected the first-pass type-mismatch wording for `007`, got: {msg}"
        );
    }

    #[test]
    fn extract_rest_final_failure_logs_exactly_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "rest-int-log.yaml",
            "rest:\n  - host: 127.0.0.1\n    port: ${env:PORT:-notanumber}\n",
        );

        let (counts, _guard) = crate::test_support::event_counting_subscriber();
        assert!(extract_rest_blocks_from_file_with_env(&path, &|_| None).is_err());
        assert_eq!(
            counts.error(),
            1,
            "final-failure replay must log exactly one error event"
        );
    }

    #[test]
    fn extract_rest_from_file_no_default_names_variable() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "rest-no-def.yaml",
            "rest:\n  - host: ${env:REST_HOST}\n",
        );

        let err = match extract_rest_blocks_from_file_with_env(&path, &|_| None) {
            Ok(_) => panic!("expected unset env error"),
            Err(e) => e,
        };
        let msg = err.to_string();
        assert!(
            msg.contains("REST_HOST"),
            "expected var name in error, got: {msg}"
        );
        assert!(
            msg.contains("not set"),
            "expected lowercase 'not set', got: {msg}"
        );
    }

    #[test]
    fn extract_rest_from_file_escape_stays_literal() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "rest-escape.yaml",
            "rest:\n  - host: $${env:KEEP:-x}\n    path: a$$b\n",
        );

        let rest = extract_rest_blocks_from_file_with_env(&path, &|_| None).unwrap();
        assert_eq!(rest[0].host, "${env:KEEP:-x}");
        assert_eq!(rest[0].path, "a$b");
    }

    #[test]
    fn extract_rest_from_file_comment_placeholder_harmless() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "rest-comment.yaml",
            "# ${env:MISSING}\nrest:\n  - host: literal-host\n",
        );

        let rest = extract_rest_blocks_from_file_with_env(&path, &|_| None).unwrap();
        assert_eq!(rest[0].host, "literal-host");
    }

    #[test]
    fn extract_rest_from_file_round_trip_fragile_parse_error_not_env() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "rest-roundtrip-fragile.yaml",
            "rest:\n  - host: !mytag ${env:RC_GYKDS_T:-hello}\n",
        );

        let err = match extract_rest_blocks_from_file_with_env(&path, &|_| None) {
            Ok(_) => panic!("expected tagged-node rest block to fail typed deserialization"),
            Err(e) => e,
        };
        let msg = err.to_string();
        // The placeholder is resolvable (default `hello`), so the failure is
        // the document's own parse/deserialization error — never the
        // interpolation-layer env wording. This proves the splice fallback
        // ran.
        assert!(
            !msg.contains("not set"),
            "resolvable placeholder must not surface the env error, got: {msg}"
        );
        assert!(
            !msg.contains("RC_GYKDS_T"),
            "resolvable placeholder must not name the env var, got: {msg}"
        );
        assert!(
            msg.contains("YAML parse error"),
            "expected the document's own parse error, got: {msg}"
        );
    }

    #[test]
    fn extract_rest_from_file_json_string_resolves() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "rest-string.json",
            r#"{"rest":[{"host":"${env:HOST:-0.0.0.0}","port":9090,"path":"/api/users","operations":[{"method":"GET","operation_id":"listUsers","to":"direct:listUsers"}]}]}"#,
        );

        let rest = extract_rest_blocks_from_file_with_env(&path, &|_| None).unwrap();
        assert_eq!(rest[0].host, "0.0.0.0");
    }

    #[test]
    fn extract_rest_json_int_default_coerces() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "rest-int.json",
            r#"{"rest":[{"host":"127.0.0.1","port":"${env:RC_OJ_PORT:-8082}"}]}"#,
        );

        let (counts, _guard) = crate::test_support::event_counting_subscriber();
        let rest = extract_rest_blocks_from_file_with_env(&path, &|_| None)
            .expect("JSON int placeholder with a clean default must coerce via the probe");
        assert_eq!(rest[0].port, 8082);
        assert_eq!(
            counts.error(),
            0,
            "a winning repair is a success: the JSON arm must emit zero error-level events"
        );
    }

    #[test]
    fn extract_rest_json_final_failure_logs_exactly_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "rest-int-log.json",
            r#"{"rest":[{"host":"127.0.0.1","port":"${env:RC_OJ_PORT:-notanumber}"}]}"#,
        );

        let (counts, _guard) = crate::test_support::event_counting_subscriber();
        assert!(extract_rest_blocks_from_file_with_env(&path, &|_| None).is_err());
        assert_eq!(
            counts.error(),
            1,
            "the first-pass JSON log site must fire exactly once"
        );
    }

    #[test]
    fn extract_rest_json_duplicate_key_never_repaired() {
        let dir = tempfile::tempdir().unwrap();
        // `path` is declared twice in the same object: the repair gate (shared
        // with the route seam through the oracle-generic helper) refuses
        // duplicate-key documents, so the still-string port keeps the
        // first-pass error even though it is a clean coercion candidate.
        let path = write_route_file(
            &dir,
            "rest-dup.json",
            r#"{"rest":[{"host":"127.0.0.1","port":"${env:RC_OJ_PORT:-8082}","path":"/a","path":"/b"}]}"#,
        );

        let err = match extract_rest_blocks_from_file_with_env(&path, &|_| None) {
            Ok(_) => panic!("duplicate-key JSON documents must never be repaired"),
            Err(e) => e,
        };
        let msg = err.to_string();
        assert!(
            msg.contains("JSON parse error"),
            "expected the first-pass JSON parse error, got: {msg}"
        );
    }

    #[test]
    fn extract_rest_from_file_json_no_default_names_variable() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "rest-no-def.json",
            r#"{"rest":[{"host":"${env:REST_HOST}"}]}"#,
        );

        let err = match extract_rest_blocks_from_file_with_env(&path, &|_| None) {
            Ok(_) => panic!("expected unset env error"),
            Err(e) => e,
        };
        let msg = err.to_string();
        assert!(
            msg.contains("REST_HOST"),
            "expected var name in error, got: {msg}"
        );
        assert!(
            msg.contains("not set"),
            "expected lowercase 'not set', got: {msg}"
        );
    }

    #[test]
    fn extract_rest_from_file_oversized_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("oversized-rest.yaml");
        std::fs::write(&path, "rest: []").unwrap();
        // Extend the file past the 16 MiB cap (sparse file, no actual disk usage)
        let file = File::create(&path).unwrap();
        file.set_len(16 * 1024 * 1024 + 1).unwrap();
        drop(file);

        let err = match extract_rest_blocks_from_file_with_env(&path, &|_| None) {
            Ok(_) => panic!("expected oversized file error"),
            Err(e) => e,
        };
        let msg = err.to_string();
        assert!(
            msg.contains("exceeds max"),
            "expected size cap error, got: {msg}"
        );
        assert!(
            !msg.contains("parse error"),
            "size cap must reject before parsing, got: {msg}"
        );
    }

    #[test]
    fn extract_rest_from_file_ambient_env_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "rest-ambient.yaml",
            "rest:\n  - host: ${env:RC_GYKDS_VAR:-0.0.0.0}\n",
        );

        let _guard = EnvGuard::set("RC_GYKDS_VAR", "evil");
        let rest = extract_rest_blocks_from_file_with_env(&path, &|_| None).unwrap();
        assert_eq!(rest[0].host, "0.0.0.0");
    }

    #[test]
    fn parse_unmarshal_with_config() {
        let yaml = r#"
routes:
  - id: test-config
    from: "direct:start"
    steps:
      - unmarshal: json
        config:
          max_bytes: 67108864
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let steps = &routes[0].steps;
        match &steps[0] {
            DeclarativeStep::Unmarshal(def) => {
                assert_eq!(def.format, "json");
                assert!(def.config.is_some());
                assert_eq!(def.config.as_ref().unwrap()["max_bytes"], 67108864);
            }
            _ => panic!("expected Unmarshal step"),
        }
    }

    #[test]
    fn set_header_if_absent_not_deserializable() {
        // A set_header-shaped input MUST deserialize to SetHeader, never
        // SetHeaderIfAbsent. Since RouteDslStep is #[serde(untagged)] and
        // SetHeaderIfAbsent has #[serde(skip_deserializing)], it is excluded
        // from the candidate list — this input can only match SetHeader.
        let yaml = "- set_header:\n    key: test\n    value: 200\n";
        let steps: Vec<RouteDslStep> = serde_yml::from_str(yaml).unwrap();
        assert!(
            matches!(steps[0], RouteDslStep::SetHeader(_)),
            "set_header input must deserialize to SetHeader, not SetHeaderIfAbsent"
        );
    }

    #[test]
    fn set_header_if_absent_yaml_key_rejected() {
        // A YAML input using the literal key `set_header_if_absent` must
        // fail deserialisation — the variant is skip_deserializing on an
        // untagged enum, so no candidate matches this shape.
        let yaml = "- set_header_if_absent:\n    name: CamelHttpResponseCode\n    value: 200\n";
        let result: Result<Vec<RouteDslStep>, _> = serde_yml::from_str(yaml);
        assert!(
            result.is_err(),
            "set_header_if_absent YAML key must be rejected at deserialization"
        );
    }

    #[test]
    fn authoring_path_produces_negotiation_declarative_step() {
        use crate::route_ast::ContentNegotiationStep;

        let route = RouteDslRoute {
            id: "negotiation-route".into(),
            from: "direct:start".into(),
            parameters: BTreeMap::new(),
            steps: vec![RouteDslStep::ContentNegotiation(ContentNegotiationStep {
                consumes: " application/json ".into(),
                produces: "application/json".into(),
                check_content_type: true,
            })],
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
        };
        let declarative =
            route_dsl_to_declarative_route(route, &ScriptLoadContext::new(None)).unwrap();
        match &declarative.steps[0] {
            DeclarativeStep::ContentNegotiation(def) => {
                assert_eq!(def.consumes, "application/json");
                assert_eq!(def.produces, "application/json");
                assert!(def.check_content_type);
            }
            other => panic!("expected ContentNegotiation step, got {other:?}"),
        }
    }

    #[test]
    fn authoring_cannot_spell_negotiation_step() {
        // A YAML input using the literal key `content_negotiation` must
        // fail — the variant is skip_deserializing on an untagged enum, so
        // no candidate matches this shape. Regression pin only: expected
        // to pass before and after the step lands.
        let yaml = r#"
routes:
  - id: negotiation-guard
    from: "direct:start"
    steps:
      - content_negotiation:
          consumes: application/json
          produces: application/json
          check_content_type: true
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(
            result.is_err(),
            "content_negotiation YAML key must be rejected at deserialization"
        );
    }

    #[test]
    fn response_marshal_is_not_authorable_from_yaml() {
        // `response_marshal` is an internal REST-lowering variant only: the
        // RouteDslStep arm is skip_deserializing, so an authored key of that
        // name matches no untagged candidate.
        let yaml = r#"
routes:
  - id: response-marshal-guard
    from: "direct:start"
    steps:
      - response_marshal:
          marshal: json
"#;
        let err = parse_yaml(yaml)
            .err()
            .expect("response_marshal YAML key must be rejected");
        assert!(
            err.to_string().contains("did not match any variant"),
            "expected untagged-enum rejection, got: {err}"
        );
    }

    #[test]
    fn yaml_rejects_authored_request_borne_marker() {
        // `request_borne` is a programmatic-only marker (ADR-0096), never
        // authorable. The positive control pins that the identical route
        // parses when the marker is absent; the marker variant must fail.
        // Under the untagged enum the specific `unknown_field` message is
        // swallowed, so only error occurrence is asserted.
        let control = r#"
routes:
  - id: request-borne-guard
    from: "direct:start"
    steps:
      - unmarshal: json
"#;
        let parsed: RouteDslRoutes =
            serde_yml::from_str(control).expect("control route without marker must parse");
        assert_eq!(parsed.routes.len(), 1);

        let with_marker = r#"
routes:
  - id: request-borne-guard
    from: "direct:start"
    steps:
      - unmarshal: json
        request_borne: true
"#;
        let result: Result<RouteDslRoutes, _> = serde_yml::from_str(with_marker);
        assert!(
            result.is_err(),
            "authored request_borne marker must be rejected at deserialization"
        );
    }

    #[test]
    fn lowering_preserves_default_false() {
        let yaml = r#"
routes:
  - id: default-false
    from: "direct:start"
    steps:
      - unmarshal: xml
"#;
        let parsed: RouteDslRoutes = serde_yml::from_str(yaml).unwrap();
        let route = parsed
            .routes
            .into_iter()
            .next()
            .expect("fixture has exactly one route");
        let declarative = route_dsl_to_declarative_route(route, &ScriptLoadContext::new(None))
            .expect("lowering must succeed");
        match &declarative.steps[0] {
            DeclarativeStep::Unmarshal(def) => {
                assert!(
                    !def.request_borne,
                    "authored unmarshal must not be request-borne"
                );
                assert_eq!(def.format, "xml");
            }
            other => panic!("expected Unmarshal step, got {other:?}"),
        }
    }

    #[test]
    fn authored_marshal_step_stays_marshal() {
        // A user-authored `marshal:` step must keep the step-side Marshal
        // semantics, never the internal ResponseMarshal variant.
        let yaml = r#"
routes:
  - id: authored-marshal
    from: "direct:start"
    steps:
      - marshal: json
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert!(
            matches!(
                &routes[0].steps[0],
                DeclarativeStep::Marshal(DataFormatDef { format, .. }) if format == "json"
            ),
            "authored marshal must lower to DeclarativeStep::Marshal, got {:?}",
            routes[0].steps[0]
        );
        assert!(
            !matches!(&routes[0].steps[0], DeclarativeStep::ResponseMarshal(_)),
            "authored marshal must not become ResponseMarshal"
        );
    }

    #[test]
    fn yaml_parses_cache_step_full() {
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - cache:
          repository: persistent
          key: "${header.k}"
          ttl: 24h
          max_entry_bytes: 1048576
          on_miss:
            - log: "miss"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let step = &routes[0].steps[0];
        match step {
            DeclarativeStep::Cache(def) => {
                assert_eq!(def.repository.as_deref(), Some("persistent"));
                assert_eq!(def.key.source, "${header.k}");
                assert_eq!(def.ttl.as_deref(), Some("24h"));
                assert_eq!(def.max_entry_bytes, Some(1048576));
                assert_eq!(def.on_miss.len(), 1);
            }
            _ => panic!("expected Cache step"),
        }
    }

    #[test]
    fn yaml_parses_cache_step_minimal() {
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - cache:
          key: "k"
          on_miss:
            - log: "x"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let step = &routes[0].steps[0];
        match step {
            DeclarativeStep::Cache(def) => {
                assert!(def.repository.is_none());
                assert_eq!(def.key.source, "k");
                assert!(def.ttl.is_none());
                assert!(def.max_entry_bytes.is_none());
                assert_eq!(def.on_miss.len(), 1);
            }
            _ => panic!("expected Cache step"),
        }
    }

    #[test]
    fn yaml_rejects_empty_key() {
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - cache:
          key: ""
          on_miss:
            - log: "x"
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(result.is_err(), "expected error for empty cache key");
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("cache: key is required"),
            "expected 'cache: key is required' in error, got: {err}"
        );
    }

    #[test]
    fn yaml_parses_cache_invalidate_and_peek_stale() {
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - cache_invalidate:
          repository: my-cache
          key: "${header.k}"
      - cache_peek_stale:
          key: "${header.k2}"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        assert_eq!(routes[0].steps.len(), 2);

        match &routes[0].steps[0] {
            DeclarativeStep::CacheInvalidate(def) => {
                assert_eq!(def.repository.as_deref(), Some("my-cache"));
                assert_eq!(def.key.as_ref().unwrap().source, "${header.k}");
                assert!(def.key_prefix.is_none());
            }
            other => panic!("expected CacheInvalidate, got {other:?}"),
        }

        match &routes[0].steps[1] {
            DeclarativeStep::CachePeekStale(def) => {
                assert!(def.repository.is_none());
                assert_eq!(def.key.source, "${header.k2}");
            }
            other => panic!("expected CachePeekStale, got {other:?}"),
        }
    }

    #[test]
    fn cache_peek_stale_on_miss_yaml_parses() {
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - cache_peek_stale:
          key: "${header.k2}"
          on_miss: continue
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        match &routes[0].steps[0] {
            DeclarativeStep::CachePeekStale(def) => {
                assert_eq!(def.on_miss.as_deref(), Some("continue"));
            }
            other => panic!("expected CachePeekStale, got {other:?}"),
        }
    }

    #[test]
    fn cache_peek_stale_on_miss_null_yaml_defaults() {
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - cache_peek_stale:
          key: "${header.k2}"
          on_miss: null
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        match &routes[0].steps[0] {
            DeclarativeStep::CachePeekStale(def) => {
                assert_eq!(def.on_miss, None);
            }
            other => panic!("expected CachePeekStale, got {other:?}"),
        }
    }

    #[test]
    fn cache_peek_stale_on_miss_invalid_yaml_rejected() {
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - cache_peek_stale:
          key: "${header.k2}"
          on_miss: skip
"#;
        let err = parse_yaml_to_declarative(yaml)
            .expect_err("invalid on_miss value must fail YAML conversion");
        let msg = format!("{err}");
        assert!(
            msg.contains("'skip'") && msg.contains("stop") && msg.contains("continue"),
            "error should name the invalid value and the allowed set, got: {msg}"
        );
    }

    #[test]
    fn yaml_parses_remove_header() {
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - remove_header:
          key: X-Foo
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        match &routes[0].steps[0] {
            DeclarativeStep::RemoveHeader(def) => {
                assert_eq!(def.key, "X-Foo");
            }
            other => panic!("expected RemoveHeader, got {other:?}"),
        }
    }

    #[test]
    fn yaml_rejects_empty_remove_header_key() {
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - remove_header:
          key: ""
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(
            result.is_err(),
            "expected error for empty remove_header key"
        );
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("remove_header: key must not be empty"),
            "expected 'remove_header: key must not be empty' in error, got: {err}"
        );
    }

    #[test]
    fn yaml_rejects_whitespace_remove_header_key() {
        let yaml = r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - remove_header:
          key: "   "
"#;
        let result = parse_yaml_to_declarative(yaml);
        assert!(
            result.is_err(),
            "expected error for whitespace-only remove_header key"
        );
    }

    /// Legacy layout (`handled_by` nested inside `retry`) is a hard parse
    /// error: the field moved to the clause level and `deny_unknown_fields`
    /// rejects it at parse time.
    #[test]
    fn test_yaml_legacy_retry_handled_by_is_hard_error() {
        let yaml = r#"
routes:
  - id: "legacy-handled-by"
    from: "direct:start"
    error_handler:
      on_exceptions:
        - kind: "Io"
          retry:
            max_attempts: 1
            handled_by: "log:io"
"#;
        let err = parse_yaml_to_declarative(yaml)
            .expect_err("legacy retry.handled_by must be a hard parse error");
        let msg = format!("{err}");
        assert!(
            msg.contains("handled_by"),
            "expected 'handled_by' in error, got: {msg}"
        );
        assert!(
            msg.contains("unknown field"),
            "expected 'unknown field' in error, got: {msg}"
        );
    }

    /// New layout: `handled_by` at clause level parses, alongside optional
    /// `retry` as sibling keys.
    #[test]
    fn test_yaml_clause_level_handled_by_parses() {
        let yaml = r#"
routes:
  - id: "clause-handled-by"
    from: "direct:start"
    error_handler:
      on_exceptions:
        - kind: "Io"
          handled_by: "log:io"
"#;
        let routes = parse_yaml_to_declarative(yaml).unwrap();
        let eh = routes[0]
            .error_handler
            .as_ref()
            .expect("error handler should be present");
        let clauses = eh
            .on_exceptions
            .as_ref()
            .expect("on_exceptions should be present");
        assert_eq!(clauses.len(), 1);
        assert_eq!(clauses[0].handled_by.as_deref(), Some("log:io"));
        assert!(clauses[0].retry.is_none());
    }

    /// Route-level `error_handler.retry` is equally strict: legacy
    /// `handled_by` inside it is rejected as an unknown field.
    #[test]
    fn test_yaml_top_level_retry_handled_by_rejected() {
        let yaml = r#"
routes:
  - id: "route-level-retry"
    from: "direct:start"
    error_handler:
      retry:
        max_attempts: 1
        handled_by: "log:x"
"#;
        let err = parse_yaml_to_declarative(yaml)
            .expect_err("route-level retry.handled_by must be a hard parse error");
        let msg = format!("{err}");
        assert!(
            msg.contains("handled_by"),
            "expected 'handled_by' in error, got: {msg}"
        );
        assert!(
            msg.contains("unknown field"),
            "expected 'unknown field' in error, got: {msg}"
        );
    }

    // ── Script file source (`source_file`) tests ──

    fn first_script_expression(routes: &[RouteDefinition]) -> LanguageExpressionDef {
        match &routes[0].steps()[0] {
            camel_core::route::BuilderStep::DeclarativeScript { expression } => expression.clone(),
            other => panic!("expected DeclarativeScript, got {other:?}"),
        }
    }

    #[test]
    fn script_source_file_loads_with_inferred_language() {
        let dir = tempfile::tempdir().unwrap();
        write_route_file(&dir, "hello.rhai", "1 + 1");
        let path = write_route_file(
            &dir,
            "doc.yaml",
            "routes:\n  - id: r\n    from: \"direct:start\"\n    steps:\n      - script:\n          source_file: \"hello.rhai\"\n",
        );

        let routes = load_from_file(&path).unwrap();
        let expression = first_script_expression(&routes);
        assert_eq!(expression.language, "rhai");
        assert_eq!(expression.source, "1 + 1");

        // Same fixture as JSON via `load_json_from_file`.
        let json_path = write_route_file(
            &dir,
            "doc.json",
            "{\"routes\":[{\"id\":\"r\",\"from\":\"direct:start\",\"steps\":[{\"script\":{\"source_file\":\"hello.rhai\"}}]}]}",
        );
        let routes = crate::json::load_json_from_file(&json_path).unwrap();
        let expression = first_script_expression(&routes);
        assert_eq!(expression.language, "rhai");
        assert_eq!(expression.source, "1 + 1");
    }

    #[test]
    fn script_source_and_source_file_rejected_pre_io() {
        let dir = tempfile::tempdir().unwrap();
        // The script file is absent: the rejection must happen before any IO.
        let path = write_route_file(
            &dir,
            "doc.yaml",
            "routes:\n  - id: r\n    from: \"direct:start\"\n    steps:\n      - script:\n          source: \"1 + 1\"\n          source_file: \"absent.rhai\"\n",
        );

        let err = load_from_file(&path)
            .err()
            .expect("load must fail")
            .to_string();
        assert!(err.contains("script"), "context missing: {err}");
        assert!(err.contains("`source`"), "field name missing: {err}");
        assert!(err.contains("`source_file`"), "field name missing: {err}");
        let resolved = dir.path().join("absent.rhai");
        assert!(
            err.contains(&resolved.display().to_string()),
            "resolved path missing: {err}"
        );
    }

    #[test]
    fn script_missing_source_form_error_names_source_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "doc.yaml",
            "routes:\n  - id: r\n    from: \"direct:start\"\n    steps:\n      - script: {}\n",
        );

        let err = load_from_file(&path)
            .err()
            .expect("load must fail")
            .to_string();
        assert!(err.contains("source_file"), "got: {err}");
    }

    #[test]
    fn script_shorthand_plus_source_file_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_route_file(
            &dir,
            "doc.yaml",
            "routes:\n  - id: r\n    from: \"direct:start\"\n    steps:\n      - set_header:\n          key: k\n          rhai: \"1 + 1\"\n          source_file: \"x.rhai\"\n",
        );

        let err = load_from_file(&path)
            .err()
            .expect("load must fail")
            .to_string();
        assert!(err.contains("exactly one"), "got: {err}");
    }

    #[test]
    fn explicit_language_wins_over_extension() {
        let dir = tempfile::tempdir().unwrap();
        write_route_file(&dir, "notes.txt", "hello");
        let path = write_route_file(
            &dir,
            "doc.yaml",
            "routes:\n  - id: r\n    from: \"direct:start\"\n    steps:\n      - script:\n          language: simple\n          source_file: \"notes.txt\"\n",
        );

        let routes = load_from_file(&path).unwrap();
        let expression = first_script_expression(&routes);
        assert_eq!(expression.language, "simple");
        assert_eq!(expression.source, "hello");
    }

    #[test]
    fn unknown_extension_error_names_resolved_path() {
        let dir = tempfile::tempdir().unwrap();
        write_route_file(&dir, "req.xyz", "opaque");
        let path = write_route_file(
            &dir,
            "doc.yaml",
            "routes:\n  - id: r\n    from: \"direct:start\"\n    steps:\n      - script:\n          source_file: \"req.xyz\"\n",
        );

        let err = load_from_file(&path)
            .err()
            .expect("load must fail")
            .to_string();
        let resolved = dir.path().join("req.xyz");
        assert!(
            err.contains(&resolved.display().to_string()),
            "resolved path missing: {err}"
        );
        assert!(err.contains("xyz"), "extension missing: {err}");
    }

    #[test]
    fn source_file_resolves_relative_to_route_file_dir() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("routes/scripts")).unwrap();
        write_route_file(&dir, "routes/scripts/x.rhai", "40 + 2");
        let doc = write_route_file(
            &dir,
            "routes/doc.yaml",
            "routes:\n  - id: r\n    from: \"direct:start\"\n    steps:\n      - script:\n          source_file: \"scripts/x.rhai\"\n",
        );

        let routes = load_from_file(&doc).unwrap();
        let expression = first_script_expression(&routes);
        assert_eq!(expression.source, "40 + 2");

        // Missing sibling: the error names the ABSOLUTE resolved path.
        let doc2 = write_route_file(
            &dir,
            "routes/doc2.yaml",
            "routes:\n  - id: r2\n    from: \"direct:start\"\n    steps:\n      - script:\n          source_file: \"scripts/absent.rhai\"\n",
        );
        let err = load_from_file(&doc2)
            .err()
            .expect("load must fail")
            .to_string();
        let resolved = dir.path().join("routes/scripts/absent.rhai");
        assert!(
            err.contains(&resolved.display().to_string()),
            "absolute resolved path missing: {err}"
        );
    }

    #[test]
    fn empty_script_file_rejected() {
        let dir = tempfile::tempdir().unwrap();
        write_route_file(&dir, "blank.rhai", " \n\t\n");
        let path = write_route_file(
            &dir,
            "doc.yaml",
            "routes:\n  - id: r\n    from: \"direct:start\"\n    steps:\n      - script:\n          source_file: \"blank.rhai\"\n",
        );

        let err = load_from_file(&path)
            .err()
            .expect("load must fail")
            .to_string();
        assert!(err.contains("empty"), "got: {err}");
        let resolved = dir.path().join("blank.rhai");
        assert!(
            err.contains(&resolved.display().to_string()),
            "resolved path missing: {err}"
        );
    }

    #[test]
    fn script_contents_verbatim() {
        let dir = tempfile::tempdir().unwrap();
        write_route_file(&dir, "verbatim.rhai", "${env:SECRET}");
        let path = write_route_file(
            &dir,
            "doc.yaml",
            "routes:\n  - id: r\n    from: \"direct:start\"\n    steps:\n      - script:\n          source_file: \"verbatim.rhai\"\n",
        );

        let routes = load_from_file(&path).unwrap();
        let expression = first_script_expression(&routes);
        assert_eq!(expression.source, "${env:SECRET}");
    }

    #[test]
    fn value_source_accepts_source_file() {
        let dir = tempfile::tempdir().unwrap();
        write_route_file(&dir, "v.rhai", "${body}");
        let path = write_route_file(
            &dir,
            "doc.yaml",
            "routes:\n  - id: r\n    from: \"direct:start\"\n    steps:\n      - set_header:\n          key: k\n          source_file: \"v.rhai\"\n",
        );

        let routes = load_from_file(&path).unwrap();
        match &routes[0].steps()[0] {
            camel_core::route::BuilderStep::DeclarativeSetHeader { value, .. } => {
                assert_eq!(
                    value,
                    &ValueSourceDef::Expression(LanguageExpressionDef {
                        language: "rhai".to_string(),
                        source: "${body}".to_string(),
                    })
                );
            }
            other => panic!("expected DeclarativeSetHeader, got {other:?}"),
        }
    }

    #[test]
    fn predicate_block_accepts_source_file() {
        let dir = tempfile::tempdir().unwrap();
        write_route_file(&dir, "p.rhai", "${body} != null");
        let path = write_route_file(
            &dir,
            "doc.yaml",
            "routes:\n  - id: r\n    from: \"direct:start\"\n    steps:\n      - filter:\n          source_file: \"p.rhai\"\n          steps:\n            - to: \"log:info\"\n",
        );

        let routes = load_from_file(&path).unwrap();
        match &routes[0].steps()[0] {
            camel_core::route::BuilderStep::DeclarativeFilter { predicate, .. } => {
                assert_eq!(predicate.language, "rhai");
                assert_eq!(predicate.source, "${body} != null");
            }
            other => panic!("expected DeclarativeFilter, got {other:?}"),
        }
    }

    #[test]
    fn loop_while_accepts_source_file() {
        let dir = tempfile::tempdir().unwrap();
        write_route_file(&dir, "w.rhai", "${body} < 10");
        let path = write_route_file(
            &dir,
            "doc.yaml",
            "routes:\n  - id: r\n    from: \"direct:start\"\n    steps:\n      - loop:\n          while:\n            source_file: \"w.rhai\"\n          steps:\n            - to: \"log:info\"\n",
        );

        let routes = load_from_file(&path).unwrap();
        match &routes[0].steps()[0] {
            camel_core::route::BuilderStep::DeclarativeLoop {
                while_predicate, ..
            } => {
                let predicate = while_predicate
                    .as_ref()
                    .expect("loop while predicate must be present");
                assert_eq!(predicate.language, "rhai");
                assert_eq!(predicate.source, "${body} < 10");
            }
            other => panic!("expected DeclarativeLoop, got {other:?}"),
        }
    }

    #[test]
    fn absolute_source_file_path_loads_from_string_parse() {
        let dir = tempfile::tempdir().unwrap();
        let abs = write_route_file(&dir, "abs.rhai", "7 * 6");
        let yaml = format!(
            "routes:\n  - id: r\n    from: \"direct:start\"\n    steps:\n      - script:\n          source_file: \"{}\"\n",
            abs.display()
        );

        let routes = parse_yaml(&yaml).unwrap();
        let expression = first_script_expression(&routes);
        assert_eq!(expression.source, "7 * 6");
    }

    // ── `js` / `minijinja` language shorthands ──

    fn declarative_steps(yaml: &str) -> Vec<DeclarativeStep> {
        let mut routes = parse_yaml_to_declarative(yaml).expect("yaml must parse to declarative");
        assert_eq!(routes.len(), 1, "expected exactly one route");
        routes.remove(0).steps
    }

    #[test]
    fn script_js_shorthand_lowers_to_js() {
        let yaml = r#"
routes:
  - id: "script-js"
    from: "direct:start"
    steps:
      - script:
          js: "exchange.id"
"#;
        let steps = declarative_steps(yaml);
        match &steps[0] {
            DeclarativeStep::Script(def) => {
                assert_eq!(def.expression.language, "js");
                assert_eq!(def.expression.source, "exchange.id");
            }
            other => panic!("expected Script step, got {other:?}"),
        }
    }

    #[test]
    fn script_minijinja_shorthand_lowers_to_minijinja() {
        let yaml = r#"
routes:
  - id: "script-minijinja"
    from: "direct:start"
    steps:
      - script:
          minijinja: "{{ body }}"
"#;
        let steps = declarative_steps(yaml);
        match &steps[0] {
            DeclarativeStep::Script(def) => {
                assert_eq!(def.expression.language, "minijinja");
                assert_eq!(def.expression.source, "{{ body }}");
            }
            other => panic!("expected Script step, got {other:?}"),
        }
    }

    #[test]
    fn transform_js_and_minijinja_shorthands_lower() {
        let yaml = r#"
routes:
  - id: "transform-shorthands"
    from: "direct:start"
    steps:
      - transform:
          js: "body + '_p'"
      - transform:
          minijinja: "{{ body }}-out"
"#;
        let steps = declarative_steps(yaml);
        match &steps[0] {
            DeclarativeStep::SetBody(def) => assert_eq!(
                def.value,
                ValueSourceDef::Expression(LanguageExpressionDef {
                    language: "js".to_string(),
                    source: "body + '_p'".to_string(),
                }),
                "transform js shorthand must lower to a js expression"
            ),
            other => panic!("expected SetBody step, got {other:?}"),
        }
        match &steps[1] {
            DeclarativeStep::SetBody(def) => assert_eq!(
                def.value,
                ValueSourceDef::Expression(LanguageExpressionDef {
                    language: "minijinja".to_string(),
                    source: "{{ body }}-out".to_string(),
                }),
                "transform minijinja shorthand must lower to a minijinja expression"
            ),
            other => panic!("expected SetBody step, got {other:?}"),
        }
    }

    #[test]
    fn set_header_js_shorthand_lowers() {
        let yaml = r#"
routes:
  - id: "set-header-shorthands"
    from: "direct:start"
    steps:
      - set_header:
          key: k
          js: "exchange.id"
      - set_header:
          key: k
          minijinja: "{{ body }}"
"#;
        let steps = declarative_steps(yaml);
        match &steps[0] {
            DeclarativeStep::SetHeader(def) => {
                assert_eq!(def.key, "k");
                assert_eq!(
                    def.value,
                    ValueSourceDef::Expression(LanguageExpressionDef {
                        language: "js".to_string(),
                        source: "exchange.id".to_string(),
                    })
                );
            }
            other => panic!("expected SetHeader step, got {other:?}"),
        }
        match &steps[1] {
            DeclarativeStep::SetHeader(def) => {
                assert_eq!(def.key, "k");
                assert_eq!(
                    def.value,
                    ValueSourceDef::Expression(LanguageExpressionDef {
                        language: "minijinja".to_string(),
                        source: "{{ body }}".to_string(),
                    })
                );
            }
            other => panic!("expected SetHeader step, got {other:?}"),
        }
    }

    #[test]
    fn set_body_js_shorthand_lowers() {
        let yaml = r#"
routes:
  - id: "set-body-js"
    from: "direct:start"
    steps:
      - set_body:
          js: "exchange.id"
"#;
        let steps = declarative_steps(yaml);
        match &steps[0] {
            DeclarativeStep::SetBody(def) => assert_eq!(
                def.value,
                ValueSourceDef::Expression(LanguageExpressionDef {
                    language: "js".to_string(),
                    source: "exchange.id".to_string(),
                })
            ),
            other => panic!("expected SetBody step, got {other:?}"),
        }
    }

    #[test]
    fn predicate_js_shorthand_lowers() {
        let yaml = r#"
routes:
  - id: "filter-shorthands"
    from: "direct:start"
    steps:
      - filter:
          js: "exchange.id != null"
          steps:
            - stop: true
      - filter:
          minijinja: "{{ body == 'x' }}"
          steps:
            - stop: true
"#;
        let steps = declarative_steps(yaml);
        match &steps[0] {
            DeclarativeStep::Filter(def) => {
                assert_eq!(def.predicate.language, "js");
                assert_eq!(def.predicate.source, "exchange.id != null");
            }
            other => panic!("expected Filter step, got {other:?}"),
        }
        match &steps[1] {
            DeclarativeStep::Filter(def) => {
                assert_eq!(def.predicate.language, "minijinja");
                assert_eq!(def.predicate.source, "{{ body == 'x' }}");
            }
            other => panic!("expected Filter step, got {other:?}"),
        }
    }

    #[test]
    fn loop_while_minijinja_shorthand_lowers() {
        let yaml = r#"
routes:
  - id: "loop-while-minijinja"
    from: "direct:start"
    steps:
      - loop:
          while:
            minijinja: "{{ body }}"
          steps:
            - stop: true
"#;
        let steps = declarative_steps(yaml);
        match &steps[0] {
            DeclarativeStep::Loop(def) => {
                let predicate = def
                    .while_predicate
                    .as_ref()
                    .expect("loop while predicate must be present");
                assert_eq!(predicate.language, "minijinja");
                assert_eq!(predicate.source, "{{ body }}");
            }
            other => panic!("expected Loop step, got {other:?}"),
        }
    }

    #[test]
    fn split_expression_js_shorthand_lowers() {
        let yaml = r#"
routes:
  - id: "split-js"
    from: "direct:start"
    steps:
      - split:
          expression:
            js: "body.split(',').length"
          aggregation: last_wins
          steps:
            - stop: true
"#;
        let steps = declarative_steps(yaml);
        match &steps[0] {
            DeclarativeStep::Split(def) => match &def.expression {
                SplitExpressionDef::Language(expr) => {
                    assert_eq!(expr.language, "js");
                    assert_eq!(expr.source, "body.split(',').length");
                }
                other => panic!("expected Language split expression, got {other:?}"),
            },
            other => panic!("expected Split step, got {other:?}"),
        }
    }

    #[test]
    fn log_message_js_shorthand_lowers() {
        let yaml = r#"
routes:
  - id: "log-shorthands"
    from: "direct:start"
    steps:
      - log:
          message:
            js: "exchange.id"
      - log:
          message:
            minijinja: "{{ body }}"
"#;
        let steps = declarative_steps(yaml);
        match &steps[0] {
            DeclarativeStep::Log(def) => assert_eq!(
                def.message,
                ValueSourceDef::Expression(LanguageExpressionDef {
                    language: "js".to_string(),
                    source: "exchange.id".to_string(),
                })
            ),
            other => panic!("expected Log step, got {other:?}"),
        }
        match &steps[1] {
            DeclarativeStep::Log(def) => assert_eq!(
                def.message,
                ValueSourceDef::Expression(LanguageExpressionDef {
                    language: "minijinja".to_string(),
                    source: "{{ body }}".to_string(),
                })
            ),
            other => panic!("expected Log step, got {other:?}"),
        }
    }

    #[test]
    fn json_entry_point_js_shorthand_lowers() {
        let cases = [("js", "exchange.id"), ("minijinja", "{{ body }}")];
        for (key, source) in cases {
            let expected = ValueSourceDef::Expression(LanguageExpressionDef {
                language: key.to_string(),
                source: source.to_string(),
            });

            let yaml = format!(
                "routes:\n  - id: r\n    from: \"direct:start\"\n    steps:\n      - log:\n          message:\n            {key}: \"{source}\"\n"
            );
            let yaml_steps = declarative_steps(&yaml);
            match &yaml_steps[0] {
                DeclarativeStep::Log(def) => assert_eq!(
                    def.message, expected,
                    "YAML `{key}` shorthand must lower to its language"
                ),
                other => panic!("expected Log step, got {other:?}"),
            }

            let source_json = serde_json::to_string(source).expect("serialize source");
            let json = format!(
                r#"{{"routes":[{{"id":"r","from":"direct:start","steps":[{{"log":{{"message":{{"{key}":{source_json}}}}}}}]}}]}}"#
            );
            let mut json_routes = crate::json::parse_json_to_declarative(&json)
                .expect("JSON doc must parse to declarative");
            assert_eq!(json_routes.len(), 1, "expected exactly one JSON route");
            let json_step = json_routes.remove(0).steps.remove(0);
            match &json_step {
                DeclarativeStep::Log(def) => assert_eq!(
                    def.message, expected,
                    "JSON `{key}` shorthand must lower to its language"
                ),
                other => panic!("expected Log step, got {other:?}"),
            }
        }
    }

    #[test]
    fn js_and_minijinja_together_rejected() {
        let yaml = r#"
routes:
  - id: "both-shorthands"
    from: "direct:start"
    steps:
      - set_body: { js: "a", minijinja: "b" }
"#;
        let err = parse_yaml_to_declarative(yaml)
            .expect_err("both shorthand sources must be rejected")
            .to_string();
        assert!(
            err.contains("must define exactly one value source"),
            "expected exactly-one value-source error, got: {err}"
        );
    }

    #[test]
    fn js_with_source_file_rejected() {
        let dir = tempfile::tempdir().unwrap();
        // `missing.js` does NOT exist: the conflict guard must reject before
        // any file IO, so no file-not-found diagnostic may appear.
        let path = write_route_file(
            &dir,
            "doc.yaml",
            "routes:\n  - id: r\n    from: \"direct:start\"\n    steps:\n      - set_body: { js: \"a\", source_file: \"missing.js\" }\n",
        );
        let err = load_from_file(&path)
            .err()
            .expect("load must fail")
            .to_string();
        assert!(
            err.contains("set_body must define exactly one source form"),
            "expected shared exactly-one source-form error, got: {err}"
        );
        assert!(
            !err.contains("cannot read script file"),
            "conflict must be rejected before any file IO, got: {err}"
        );
    }

    #[test]
    fn minijinja_with_source_file_rejected() {
        let dir = tempfile::tempdir().unwrap();
        // `missing.jinja` does NOT exist: the conflict guard must reject
        // before any file IO, so no file-not-found diagnostic may appear.
        let path = write_route_file(
            &dir,
            "doc.yaml",
            "routes:\n  - id: r\n    from: \"direct:start\"\n    steps:\n      - set_body: { minijinja: \"b\", source_file: \"missing.jinja\" }\n",
        );
        let err = load_from_file(&path)
            .err()
            .expect("load must fail")
            .to_string();
        assert!(
            err.contains("set_body must define exactly one source form"),
            "expected shared exactly-one source-form error, got: {err}"
        );
        assert!(
            !err.contains("cannot read script file"),
            "conflict must be rejected before any file IO, got: {err}"
        );
    }

    #[test]
    fn js_with_source_rejected() {
        let yaml = r#"
routes:
  - id: "js-plus-language-source"
    from: "direct:start"
    steps:
      - set_body:
          language: "js"
          source: "b"
          js: "a"
"#;
        let err = parse_yaml_to_declarative(yaml)
            .expect_err("js shorthand plus language+source must be rejected")
            .to_string();
        assert!(
            err.contains("must define exactly one value source"),
            "expected exactly-one value-source error, got: {err}"
        );
    }

    #[test]
    fn unknown_language_passes_parse() {
        let yaml = r#"
routes:
  - id: "unknown-language"
    from: "direct:start"
    steps:
      - set_body:
          language: "no-such-language"
          source: "x"
"#;
        let steps = declarative_steps(yaml);
        match &steps[0] {
            DeclarativeStep::SetBody(def) => assert_eq!(
                def.value,
                ValueSourceDef::Expression(LanguageExpressionDef {
                    language: "no-such-language".to_string(),
                    source: "x".to_string(),
                }),
                "parse carries an unknown language string through verbatim"
            ),
            other => panic!("expected SetBody step, got {other:?}"),
        }
    }

    #[test]
    fn set_header_if_absent_js_shorthand_lowers() {
        // `SetHeaderIfAbsent` is `#[serde(skip_deserializing)]` and cannot be
        // authored in YAML; exercise the lowering seam directly with the
        // parse-tree shape REST lowering produces.
        let step = RouteDslStep::SetHeaderIfAbsent(SetHeaderStep {
            set_header: SetHeaderData {
                key: "k".to_string(),
                value: None,
                language: None,
                source: None,
                source_file: None,
                simple: None,
                rhai: None,
                jsonpath: None,
                xpath: None,
                js: Some("exchange.id".to_string()),
                minijinja: None,
            },
        });
        let lowered = route_step_to_declarative_step(step, &ScriptLoadContext::new(None))
            .expect("set_header_if_absent js shorthand must lower");
        match lowered {
            DeclarativeStep::SetHeaderIfAbsent(def) => {
                assert_eq!(def.key, "k");
                assert_eq!(
                    def.value,
                    ValueSourceDef::Expression(LanguageExpressionDef {
                        language: "js".to_string(),
                        source: "exchange.id".to_string(),
                    })
                );
            }
            other => panic!("expected SetHeaderIfAbsent step, got {other:?}"),
        }
    }
}

#[cfg(test)]
mod provider_validation {
    use super::*;
    use crate::test_support::test_authenticator;
    use std::sync::Arc;

    fn two_provider_ctx() -> SecurityCompileContext {
        SecurityCompileContext::default()
            .with_named_authenticator("native", test_authenticator("native-user"))
            .with_named_authenticator("oidc", test_authenticator("oidc-user"))
    }

    #[test]
    fn ambiguous_provider_fails_at_load() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      roles: ["admin"]
    steps:
      - to: log:info
"#;
        let err = match parse_yaml_with_threshold_and_security(yaml, 1024, two_provider_ctx()) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("expected compile error for ambiguous named providers"),
        };
        assert!(err.contains("native"), "got: {err}");
        assert!(err.contains("oidc"), "got: {err}");
        assert!(err.contains("provider"), "got: {err}");
    }

    #[test]
    fn unknown_provider_fails_at_load() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      roles: ["admin"]
      provider: "saml"
    steps:
      - to: log:info
"#;
        let err = match parse_yaml_with_threshold_and_security(yaml, 1024, two_provider_ctx()) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("expected compile error for unknown provider"),
        };
        assert!(err.contains("saml"), "got: {err}");
        assert!(err.contains("native"), "got: {err}");
        assert!(err.contains("oidc"), "got: {err}");
    }

    #[test]
    fn named_provider_compiles() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      roles: ["admin"]
      provider: "native"
    steps:
      - to: log:info
"#;
        let native_arc = test_authenticator("native-user");
        let ctx = SecurityCompileContext::default()
            .with_named_authenticator("native", native_arc.clone())
            .with_named_authenticator("oidc", test_authenticator("oidc-user"));
        let defs = parse_yaml_with_threshold_and_security(yaml, 1024, ctx).unwrap();
        assert_eq!(defs.len(), 1);
        assert!(defs[0].security_authenticator().is_some());
        assert!(defs[0].security_policy_config().is_some());
        assert!(Arc::ptr_eq(
            &native_arc,
            defs[0].security_authenticator().unwrap()
        ));
    }

    #[test]
    fn provider_on_non_authenticating_variant_rejected() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      ref: "my-custom-policy"
      provider: "native"
    steps:
      - to: log:info
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(err.contains("provider"), "got: {err}");
        assert!(err.contains("security_policy"), "got: {err}");
    }

    // ── Task 2.10: rest-block security_policy load-time validation ──
    //
    // The block policy is validated by the shared route conversion
    // (`route_dsl_to_declarative_route`): lowering copies it onto every
    // lowered route, so the route-level rules apply verbatim. These tests
    // pin that mirror for the rest: entry point.

    #[test]
    fn rest_block_policy_without_form_fails_at_load() {
        let yaml = r#"
rest:
  - host: 127.0.0.1
    port: 18080
    path: /api/users
    security_policy:
      all_required: false
    operations:
      - method: GET
        operation_id: listUsers
        to: direct:listUsers
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(
            err.contains("exactly one of: roles, scopes, ref, wasm, permission"),
            "got: {err}"
        );
    }

    #[test]
    fn rest_block_policy_provider_on_ref_form_fails_at_load() {
        let yaml = r#"
rest:
  - host: 127.0.0.1
    port: 18080
    path: /api/users
    security_policy:
      ref: "my-custom-policy"
      provider: "idp-a"
    operations:
      - method: GET
        operation_id: listUsers
        to: direct:listUsers
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(
            err.contains("provider is only valid with the roles or scopes form"),
            "got: {err}"
        );
    }

    #[test]
    fn dsl_route_audiences_validated_like_provider() {
        let yaml = r#"
routes:
  - id: r-sec
    from: direct:start
    security_policy:
      ref: "my-custom-policy"
      audiences: ["api-2"]
    steps:
      - to: log:info
"#;
        let err = parse_yaml_to_declarative(yaml).unwrap_err().to_string();
        assert!(err.contains("audiences"), "got: {err}");
        assert!(err.contains("security_policy"), "got: {err}");
    }
}

#[cfg(test)]
mod yaml_stream_classifier {
    use super::*;

    #[test]
    fn yaml_stream_has_non_printable_rejects_each_prohibited_class() {
        for s in [
            "\u{0}", "\u{8}", "\u{b}", "\u{c}", "\u{e}", "\u{1f}", "\u{7f}", "\u{80}", "\u{84}",
            "\u{86}", "\u{9f}", "\u{fffe}", "\u{ffff}",
        ] {
            assert!(
                yaml_stream_has_non_printable(s),
                "expected non-printable for {s:?}"
            );
        }
    }

    #[test]
    fn yaml_stream_has_non_printable_allows_printable_and_line_breaks() {
        for s in ["", "a\tb", "a\nb", "a\rb", "a\u{85}b", "di*rect:e\\u007fnd"] {
            assert!(
                !yaml_stream_has_non_printable(s),
                "expected printable for {s:?}"
            );
        }
    }
}

#[cfg(test)]
mod step_diagnostics_quiet_tests {
    use super::*;

    /// Malformed `script` step (unknown field `lang`) — the quiet probe path
    /// must keep today's opaque message byte-identical after any diagnostics
    /// wiring.
    const QUIET_YAML_DOC: &str = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - script:\n          lang: rhai\n";

    const QUIET_YAML_MESSAGE: &str = "Route error: YAML DSL error: YAML parse error: routes[0].steps: data did not match any variant of untagged enum RouteDslStep at line 5 column 7";

    #[test]
    fn quiet_probe_keeps_baseline_message() {
        let err = match parse_yaml_for_probe(QUIET_YAML_DOC, &ScriptLoadContext::new(None)) {
            Ok(_) => panic!("malformed script step must fail"),
            Err(err) => err,
        };
        assert_eq!(err.to_string(), QUIET_YAML_MESSAGE);
    }
}

#[cfg(test)]
mod trace_attribute_shape_tests {
    use super::*;
    use crate::route_ast::RouteDslRawValue as Raw;

    #[test]
    fn non_string_trace_key_names_route_and_trace_path() {
        let raw = Raw::Map(vec![(
            Raw::Seq(vec![Raw::String("a".into())]),
            Raw::String("x".into()),
        )]);
        let err = parse_trace_block("r", Some(raw))
            .expect_err("non-string trace key must reject")
            .to_string();
        assert!(err.contains("r") && err.contains("trace"), "got: {err}");
    }

    #[test]
    fn non_string_attribute_key_names_route_and_attributes_path() {
        let attrs = Raw::Map(vec![(
            Raw::Seq(vec![Raw::String("a".into())]),
            Raw::String("x".into()),
        )]);
        let raw = Raw::Map(vec![(Raw::String("attributes".into()), attrs)]);
        let err = parse_trace_block("r", Some(raw))
            .expect_err("non-string attribute key must reject")
            .to_string();
        assert!(
            err.contains("r") && err.contains("trace.attributes"),
            "got: {err}"
        );
    }
}
