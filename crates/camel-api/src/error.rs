use std::fmt;
use std::sync::Arc;
use thiserror::Error;

use crate::transaction::{TransactionError, TransactionOutcome};

/// Typed security-validation error for fail-closed config/startup checks (ADR-0033).
///
/// Each variant corresponds to a specific Batch 1+ security validation that refuses
/// to start with a misconfigured or dangerous default. Operators can `match` on
/// these variants for programmatic error handling.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum ConfigValidationError {
    #[error(
        "aggregator config requires at least one completion bound (size, timeout, predicate, or interval)"
    )]
    AggregatorMissingCompletionBound,

    /// Raised when an Aggregator has none of: max_buckets, a Timeout completion
    /// condition, or a bucket_ttl. At least one memory-release bound is mandatory
    /// (R3-M2) so a unique-correlation-key flood cannot grow the bucket map
    /// without limit.
    #[error("aggregator requires at least one of max_buckets, completionTimeout, or bucket_ttl")]
    AggregatorMissingMemoryBound,

    /// Raised when an Aggregator has a Timeout completion condition but no
    /// `bucket_ttl`. The R3-M3 timeout-task cap may skip spawning a dedicated
    /// timeout task under flood; without `bucket_ttl` there is no fallback
    /// eviction path and the bucket leaks until shutdown. Requiring `bucket_ttl`
    /// whenever Timeout is present makes the cap-skip degradation safe by
    /// construction.
    #[error(
        "aggregator Timeout completion requires bucket_ttl (memory-release bound for the timeout-task cap fallback)"
    )]
    AggregatorTimeoutRequiresTtl,

    #[error("throttler max_requests must be > 0")]
    ThrottlerMaxRequestsZero,

    #[error("loop step must specify either 'count' or 'while', not both")]
    LoopConflictingCountAndWhile,

    #[error("on_exceptions clause cannot set both steps and handled_by (delegation is exclusive)")]
    OnExceptionStepsHandledByConflict,

    #[error("loop step must specify either 'count' or 'while'")]
    LoopMissingCountOrWhile,

    #[error("SQL use_message_body_for_sql requires allow_dynamic_query=true")]
    SqlDynamicQueryWithoutAllowDynamic,
}

/// Typed error for constructing an [`EndpointUri`](crate::EndpointUri) from a base URI
/// plus a `parameters:` map.
///
/// Every variant names the offending key or input in its `Display` text so failures
/// are diagnosable without losing the context of what was rejected.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum EndpointUriError {
    /// A `parameters:` key collides with a key already present in the base URI query.
    #[error(
        "endpoint URI parameter `{key}` duplicates a key already present in the base URI query"
    )]
    DuplicateKey { key: String },

    /// The base URI has no non-empty scheme (no `:` before the path).
    #[error("endpoint URI is missing a scheme (expected `scheme:path`)")]
    MissingScheme,

    /// The base URI query contains a pair with an empty key (e.g. `?=value`).
    #[error("endpoint URI query contains a pair with an empty key")]
    EmptyQueryKey,

    /// A `parameters:` key is empty or contains a reserved/unsafe character.
    #[error("endpoint URI parameter key `{key}` is empty or contains a reserved character")]
    InvalidParamKey { key: String },
}

/// Classification of a language-expression evaluation failure.
///
/// Matchable class attached to [`CamelError::ExpressionFailed`] so route-level
/// error handlers can discriminate failure kinds programmatically without
/// parsing message text. Variants carry no data — diagnostics that need detail
/// live on the `ExpressionFailed` variant itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExpressionErrorClass {
    /// Evaluation failed at runtime (engine error not covered by a finer class).
    Runtime,
    /// Arithmetic failure (overflow, division by zero, NaN rejection, ...).
    Arithmetic,
    /// Value type does not match the expected type.
    TypeMismatch,
    /// Referenced function is not registered with the language engine.
    FunctionNotFound,
    /// A configured evaluation limit was exceeded.
    Limit,
    /// Evaluation exceeded its time budget.
    Timeout,
    /// The result or input body could not be converted to the declared destination type.
    Conversion,
    /// The expression or document source could not be parsed.
    Parse,
}

impl ExpressionErrorClass {
    /// Stable lowercase kebab-case name used in diagnostic messages.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Runtime => "runtime",
            Self::Arithmetic => "arithmetic",
            Self::TypeMismatch => "type-mismatch",
            Self::FunctionNotFound => "function-not-found",
            Self::Limit => "limit",
            Self::Timeout => "timeout",
            Self::Conversion => "conversion",
            Self::Parse => "parse",
        }
    }
}

impl fmt::Display for ExpressionErrorClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 1-based position inside the expression source text, as reported by the
/// language engine. Not a route-definition position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ErrorPosition {
    /// 1-based line inside the expression source.
    pub line: u32,
    /// 1-based column inside the expression source.
    pub column: u32,
}

impl fmt::Display for ErrorPosition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.column)
    }
}

/// Source and destination type names for a failed result conversion.
///
/// Both fields are TYPE NAMES (trusted config strings, e.g. `f64`,
/// `property p`); runtime values never enter this struct.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversionDetail {
    /// Type name of the value the engine produced.
    pub source_type: String,
    /// Type name (or destination description) the value was converted to.
    pub target: String,
}

/// Position suffix: `" at {line}:{column}"` when present, empty otherwise.
fn expression_position_suffix(position: &Option<ErrorPosition>) -> String {
    match position {
        Some(pos) => format!(" at {pos}"),
        None => String::new(),
    }
}

/// Conversion suffix: `" while converting {source_type} to {target}"` when
/// present, empty otherwise.
fn expression_conversion_suffix(conversion: &Option<ConversionDetail>) -> String {
    match conversion {
        Some(detail) => format!(
            " while converting {} to {}",
            detail.source_type, detail.target
        ),
        None => String::new(),
    }
}

/// Opaque handle to an underlying error, preserving its source chain without
/// exposing the concrete type.
///
/// The opacity contract: the pointee is reachable only through
/// [`std::error::Error::source()`] (returned directly — no `Arc` wrapper hop),
/// the inner handle is private, there is no public `Clone`, and provenance
/// cannot be extracted outside camel-api (short of `unsafe`). Crate internals
/// duplicate the handle via `OpaqueErrorSource::clone_handle` when cloning a
/// [`CamelError`].
///
/// # Examples
///
/// The inner handle cannot be destructured out of the wrapper (private field):
///
/// ```compile_fail
/// use camel_api::OpaqueErrorSource;
///
/// #[derive(Debug)]
/// struct MyError;
///
/// impl std::fmt::Display for MyError {
///     fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
///         f.write_str("my error")
///     }
/// }
///
/// impl std::error::Error for MyError {}
///
/// let OpaqueErrorSource(inner) = OpaqueErrorSource::new(std::sync::Arc::new(MyError));
/// ```
///
/// The wrapper is deliberately not `Clone`, so callers cannot copy the handle
/// out of camel-api:
///
/// ```compile_fail
/// use camel_api::OpaqueErrorSource;
///
/// #[derive(Debug)]
/// struct MyError;
///
/// impl std::fmt::Display for MyError {
///     fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
///         f.write_str("my error")
///     }
/// }
///
/// impl std::error::Error for MyError {}
///
/// let s = OpaqueErrorSource::new(std::sync::Arc::new(MyError));
/// let _ = s.clone();
/// ```
#[derive(Debug)]
pub struct OpaqueErrorSource(Arc<dyn std::error::Error + Send + Sync>);

impl OpaqueErrorSource {
    /// Wrap an existing error as an opaque source.
    pub fn new(source: Arc<dyn std::error::Error + Send + Sync>) -> Self {
        Self(source)
    }

    /// Duplicate the inner handle for the manual `Clone` impl on
    /// [`CamelError`]. Crate-private by design: the wrapper itself is not
    /// `Clone`, so external code cannot duplicate provenance out of camel-api.
    fn clone_handle(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl fmt::Display for OpaqueErrorSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for OpaqueErrorSource {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        // Pointee directly — NO Arc wrapper hop, so `downcast_ref` on the
        // returned trait object reaches the wrapped error itself.
        Some(self.0.as_ref())
    }
}

/// Structured diagnostics payload whose `Debug` never prints its contents.
///
/// Wraps a [`serde_json::Value`] while redacting it from every `Debug`
/// rendering, so accidental structured logging of a [`CamelError::Business`]
/// cannot leak exchange data. Structural comparison (`PartialEq`/`Eq`) and
/// cloning still go through the wrapped value; the payload is reachable only
/// through the explicit [`RedactedJson::as_value`] accessor.
///
/// # Examples
///
/// ```
/// use camel_api::RedactedJson;
///
/// let data = RedactedJson::new(serde_json::json!({"secret": "hunter2"}));
/// assert_eq!(format!("{data:?}"), "[redacted]");
/// assert_eq!(data.as_value()["secret"], "hunter2");
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct RedactedJson(serde_json::Value);

impl RedactedJson {
    /// Wrap a JSON value as redacted diagnostics.
    pub fn new(value: serde_json::Value) -> Self {
        Self(value)
    }

    /// Borrow the wrapped value for internal consumers (Simple evaluator,
    /// HTTP error mapping), which must not render it through `Debug`.
    pub fn as_value(&self) -> &serde_json::Value {
        &self.0
    }
}

impl fmt::Debug for RedactedJson {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

/// Core error type for the Camel framework.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum CamelError {
    #[error("Component not found: {0}")]
    ComponentNotFound(String),

    #[error("Endpoint creation failed: {0}")]
    EndpointCreationFailed(String),

    /// Like `EndpointCreationFailed` but preserves the source error chain
    /// for downstream inspection (e.g. typed gate-rejection classification).
    #[error("Endpoint creation failed: {0}")]
    EndpointCreationFailedWithSource(String, #[source] OpaqueErrorSource),

    #[error("Processor error: {0}")]
    ProcessorError(String),

    /// Like `ProcessorError` but preserves the source error chain
    /// for downstream inspection (e.g. via `std::error::Error::source()`).
    #[error("Processor error: {0}")]
    ProcessorErrorWithSource(String, #[source] Arc<dyn std::error::Error + Send + Sync>),

    #[error("Type conversion failed: {0}")]
    TypeConversionFailed(String),

    #[error("Invalid URI: {0}")]
    InvalidUri(String),

    #[error("Channel closed")]
    ChannelClosed,

    #[error("Route error: {0}")]
    RouteError(String),

    #[error("IO error: {0}")]
    Io(String),

    #[error("Dead letter channel failed: {0}")]
    DeadLetterChannelFailed(String),

    #[error("Circuit breaker open: {0}")]
    CircuitOpen(String),

    #[error("HTTP {method} {url} failed: {status_code} {status_text}")]
    HttpOperationFailed {
        method: String,
        url: String,
        status_code: u16,
        status_text: String,
        response_body: Option<String>,
    },

    /// Producer `call()` failed on a shutdown signal — the consumer/semaphore
    /// is closing and the producer cannot acquire a permit. Distinct from Stop EIP
    /// (which is successful control flow). Used by JMS/OpenSearch producers. See ADR-0024.
    #[error("Consumer stopping: semaphore closed during call")]
    ConsumerStopping,

    #[error("Configuration error: {0}")]
    Config(String),

    /// Typed security-validation error (ADR-0033). Promotes Batch 1+ config/startup
    /// failure modes from stringly-typed `Config(_)` to a matchable enum so
    /// operators can discriminate programmatically.
    #[error("Configuration validation error: {0}")]
    ConfigValidation(ConfigValidationError),

    #[error("Body stream has already been consumed")]
    AlreadyConsumed,

    #[error("Stream size exceeded limit: {0}")]
    StreamLimitExceeded(usize),

    #[error("Unauthenticated: {0}")]
    Unauthenticated(String),

    #[error("Unauthorized: {0}")]
    Unauthorized(String),

    /// Auth provider (JWKS/introspection/token endpoint) is unreachable or failing.
    /// Promotes the auth-provider-down signal from a stringly-typed ProcessorError to
    /// a matchable variant; WebSocket and gRPC transports map it to 503 / UNAVAILABLE.
    #[error("Auth provider unavailable: {0}")]
    AuthProviderUnavailable(String),

    #[error("Validation failed: {0}")]
    ValidationError(String),

    #[error("Template reload failed: {0}")]
    TemplateReload(String),

    /// Typed endpoint-URI construction error (see [`EndpointUriError`]). Promotes the
    /// fail-closed `EndpointUri` merge failures from stringly-typed errors to a matchable
    /// variant so operators can discriminate programmatically.
    #[error("Endpoint URI error: {0}")]
    EndpointUri(EndpointUriError),

    /// The request body media type does not match the declared/consumed type
    /// (REST DSL default-strict content negotiation, HTTP 415).
    #[error("Unsupported media type: consumed {consumed}, declared {declared}")]
    UnsupportedMediaType { consumed: String, declared: String },

    /// The response representation cannot satisfy the client's Accept header
    /// (REST DSL default-strict content negotiation, HTTP 406).
    #[error("Not acceptable: accept {accept}, produced {produced}")]
    NotAcceptable { accept: String, produced: String },

    /// Evaluation of a language expression failed during a route step
    /// (language-value-boundary spec). All fields are route metadata and typed
    /// diagnostics — no exchange data enters any field or the Display output.
    #[error(
        "expression failed: {class} in {language} `{verb}` step `{step_id}` (route `{route_id}`){}{}",
        expression_position_suffix(.position),
        expression_conversion_suffix(.conversion),
    )]
    ExpressionFailed {
        /// Language the failing expression was written in (e.g. `rhai`).
        language: String,
        /// Id of the route that owned the failing step.
        route_id: String,
        /// Id of the failing step.
        step_id: String,
        /// DSL verb that evaluated the expression (e.g. `set_property`).
        verb: String,
        /// Typed failure classification.
        class: ExpressionErrorClass,
        /// Position inside the expression source, when the engine reports one.
        position: Option<ErrorPosition>,
        /// Failed result-conversion detail, when the failure was a conversion.
        conversion: Option<ConversionDetail>,
        /// Chained underlying error, when the failure wraps another
        /// [`CamelError`] (e.g. a catch predicate failure chaining the
        /// original route error).
        #[source]
        cause: Option<Box<CamelError>>,
    },

    /// Business (domain) failure raised by the `throw` step or a component that
    /// classifies a failure as a client/domain fault.
    ///
    /// # Constructor contract
    ///
    /// - `code` and `kind` must be non-blank. Validation happens at the
    ///   builders' boundaries (route load for the `throw` step); the variant
    ///   itself makes no runtime guarantee.
    /// - `message` is log-and-diagnostics only: it never reaches a client
    ///   through any mapping, disposition, or configuration, and it is
    ///   deliberately absent from the `Display` rendering.
    /// - `data` holds optional structured diagnostics as a [`RedactedJson`]:
    ///   its `Debug` prints `[redacted]`, so accidental structured logging
    ///   cannot leak the payload.
    #[error("business error {code} ({kind})")]
    Business {
        /// Stable machine-readable error code (e.g. `ORDER_NOT_FOUND`).
        code: String,
        /// Business kind used by `on_exceptions` / catch matchers (default
        /// `failed` at the `throw` boundary).
        kind: String,
        /// Human-readable log-only summary; never sent to a client.
        message: String,
        /// Redacted structured diagnostics; never rendered by `Debug`.
        data: Option<RedactedJson>,
    },

    /// Typed transaction failure from the `transacted { datasource }` port
    /// (sql-transactions capability). Carries the offender and datasource so
    /// operators can discriminate programmatically.
    #[error(transparent)]
    Transaction(#[from] crate::transaction::TransactionError),

    /// Typed load-time failure from the `metric` step grammar
    /// (user-telemetry-metrics capability). Carries the offending instrument
    /// name and, where one exists, the label or value so operators can
    /// discriminate programmatically.
    #[error(transparent)]
    UserMetric(#[from] crate::user_metrics::MetricStepError),

    /// Typed load-time failure from the context instrument declaration
    /// grammar (`[[observability.metrics.instruments]]`,
    /// config-metrics-instruments capability). Carries the rule and the
    /// offending instrument so operators can discriminate programmatically.
    #[error(transparent)]
    ConfigInstrument(#[from] crate::config_instruments::ConfigInstrumentError),

    /// Typed load-time failure: a route needs host capabilities the deployment
    /// profile does not provide (host-capability-contracts capability).
    /// Carries the profile name and every violation so operators can
    /// discriminate programmatically instead of parsing text.
    #[error(transparent)]
    HostCapability(#[from] crate::host_capability::HostCapabilityError),

    /// Typed load-time failure from the route-level `trace.attributes` grammar
    /// (route-trace-attributes capability). Carries the route id and offending
    /// key so operators can discriminate programmatically.
    #[error(transparent)]
    TraceAttribute(#[from] crate::trace_attributes::TraceAttributeError),

    /// Cleanup-context carry: a primary pipeline failure plus the typed
    /// finalization uncertainty observed after it.
    ///
    /// The carry contract is:
    ///
    /// - `primary` is the failure that actually stopped the route; it is kept
    ///   as the error's `#[source]`.
    /// - Classification and matching delegate to it
    ///   ([`CamelError::classify`], [`CamelError::variant_name`] and every
    ///   primary-sensitive consumer), so a wrapped `Timeout` is still handled
    ///   and projected as a `Timeout`.
    /// - The cleanup context is additive diagnostics; it is never a substitute
    ///   for the primary and never changes which handler runs.
    /// - `std::error::Error::source()` exposes the boxed primary as
    ///   `Box<CamelError>` (thiserror keeps the box), so a nested carry remains
    ///   reachable through the source chain.
    #[error("{primary} (cleanup: {cleanup})")]
    WithCleanup {
        /// The primary failure, boxed so the wrapper stays small; kept as the
        /// error's `#[source]`.
        #[source]
        primary: Box<CamelError>,
        /// Typed finalization uncertainty observed after the primary failed.
        cleanup: TransactionError,
        /// Finalization result that accompanied the cleanup uncertainty.
        outcome: TransactionOutcome,
    },
}

/// Manual `Clone` impl: every arm clones its fields normally, except
/// `EndpointCreationFailedWithSource`, which duplicates the opaque source
/// handle via the crate-private `OpaqueErrorSource::clone_handle` (the wrapper
/// itself is deliberately not `Clone`). `WithCleanup` is cloned field by field
/// on purpose; delegating to the primary would silently drop the cleanup
/// context on clone/redelivery/DLQ paths. Exhaustive like `variant_name()` — a
/// new variant without an arm fails compilation.
impl Clone for CamelError {
    fn clone(&self) -> Self {
        match self {
            Self::ComponentNotFound(msg) => Self::ComponentNotFound(msg.clone()),
            Self::EndpointCreationFailed(msg) => Self::EndpointCreationFailed(msg.clone()),
            Self::EndpointCreationFailedWithSource(msg, source) => {
                Self::EndpointCreationFailedWithSource(msg.clone(), source.clone_handle())
            }
            Self::ProcessorError(msg) => Self::ProcessorError(msg.clone()),
            Self::ProcessorErrorWithSource(msg, source) => {
                Self::ProcessorErrorWithSource(msg.clone(), Arc::clone(source))
            }
            Self::TypeConversionFailed(msg) => Self::TypeConversionFailed(msg.clone()),
            Self::InvalidUri(msg) => Self::InvalidUri(msg.clone()),
            Self::ChannelClosed => Self::ChannelClosed,
            Self::RouteError(msg) => Self::RouteError(msg.clone()),
            Self::Io(msg) => Self::Io(msg.clone()),
            Self::DeadLetterChannelFailed(msg) => Self::DeadLetterChannelFailed(msg.clone()),
            Self::CircuitOpen(msg) => Self::CircuitOpen(msg.clone()),
            Self::HttpOperationFailed {
                method,
                url,
                status_code,
                status_text,
                response_body,
            } => Self::HttpOperationFailed {
                method: method.clone(),
                url: url.clone(),
                status_code: *status_code,
                status_text: status_text.clone(),
                response_body: response_body.clone(),
            },
            Self::ConsumerStopping => Self::ConsumerStopping,
            Self::Config(msg) => Self::Config(msg.clone()),
            Self::ConfigValidation(e) => Self::ConfigValidation(e.clone()),
            Self::AlreadyConsumed => Self::AlreadyConsumed,
            Self::StreamLimitExceeded(limit) => Self::StreamLimitExceeded(*limit),
            Self::Unauthenticated(msg) => Self::Unauthenticated(msg.clone()),
            Self::Unauthorized(msg) => Self::Unauthorized(msg.clone()),
            Self::AuthProviderUnavailable(msg) => Self::AuthProviderUnavailable(msg.clone()),
            Self::ValidationError(msg) => Self::ValidationError(msg.clone()),
            Self::TemplateReload(msg) => Self::TemplateReload(msg.clone()),
            Self::EndpointUri(e) => Self::EndpointUri(e.clone()),
            Self::UnsupportedMediaType { consumed, declared } => Self::UnsupportedMediaType {
                consumed: consumed.clone(),
                declared: declared.clone(),
            },
            Self::NotAcceptable { accept, produced } => Self::NotAcceptable {
                accept: accept.clone(),
                produced: produced.clone(),
            },
            Self::ExpressionFailed {
                language,
                route_id,
                step_id,
                verb,
                class,
                position,
                conversion,
                cause,
            } => Self::ExpressionFailed {
                language: language.clone(),
                route_id: route_id.clone(),
                step_id: step_id.clone(),
                verb: verb.clone(),
                class: *class,
                position: *position,
                conversion: conversion.clone(),
                cause: cause.clone(),
            },
            Self::Business {
                code,
                kind,
                message,
                data,
            } => Self::Business {
                code: code.clone(),
                kind: kind.clone(),
                message: message.clone(),
                data: data.clone(),
            },
            Self::Transaction(e) => Self::Transaction(e.clone()),
            Self::UserMetric(e) => Self::UserMetric(e.clone()),
            Self::ConfigInstrument(e) => Self::ConfigInstrument(e.clone()),
            Self::HostCapability(e) => Self::HostCapability(e.clone()),
            Self::TraceAttribute(e) => Self::TraceAttribute(e.clone()),
            Self::WithCleanup {
                primary,
                cleanup,
                outcome,
            } => Self::WithCleanup {
                primary: primary.clone(),
                cleanup: cleanup.clone(),
                outcome: *outcome,
            },
        }
    }
}

/// Classification marker for `CamelError::CircuitOpen`.
///
/// Shared named constant so the pipeline tracer's circuit-open exclusion
/// (skip `increment_errors` — the breaker already recorded the rejection)
/// and `classify` itself cannot drift apart (dashboard-observability D2).
pub const CIRCUIT_OPEN: &str = "circuit_open";

impl CamelError {
    pub fn classify(&self) -> &'static str {
        #[allow(unreachable_patterns)]
        match self {
            Self::ComponentNotFound(_) => "component",
            Self::EndpointCreationFailed(_)
            | Self::EndpointCreationFailedWithSource(_, _)
            | Self::InvalidUri(_)
            | Self::EndpointUri(_) => "endpoint",
            Self::ProcessorError(_)
            | Self::ProcessorErrorWithSource(_, _)
            | Self::AuthProviderUnavailable(_) => "processor",
            Self::TypeConversionFailed(_) | Self::AlreadyConsumed => "type_conversion",
            Self::Io(_) => "io",
            Self::RouteError(_) => "route",
            Self::CircuitOpen(_) => CIRCUIT_OPEN,
            Self::HttpOperationFailed { .. } => "http",
            Self::Config(_) | Self::ConfigValidation(_) => "config",
            Self::DeadLetterChannelFailed(_) => "dead_letter",
            Self::ConsumerStopping => "consumer_stop",
            Self::StreamLimitExceeded(_) => "stream",
            Self::ChannelClosed => "channel",
            Self::Unauthenticated(_) => "unauthenticated",
            Self::Unauthorized(_) => "unauthorized",
            Self::ValidationError(_) => "validation",
            Self::TemplateReload(_) => "template",
            Self::UnsupportedMediaType { .. } => "unsupported_media_type",
            Self::NotAcceptable { .. } => "not_acceptable",
            Self::Business { .. } => "business",
            Self::Transaction(_) => "transaction",
            Self::UserMetric(_) => "config",
            Self::ConfigInstrument(_) => "config",
            Self::HostCapability(_) => "host_capability",
            Self::TraceAttribute(_) => "config",
            Self::WithCleanup { .. } => self.primary().classify(),
            _ => "unknown",
        }
    }

    /// Stable variant name used by `doTry` catch-by-variant matchers.
    ///
    /// `ProcessorErrorWithSource` and `AuthProviderUnavailable` alias to
    /// `"ProcessorError"`, and `EndpointCreationFailedWithSource` aliases to
    /// `"EndpointCreationFailed"` — the aliased variants are not distinguishable
    /// by name in MVP (see spec §5.4), so existing `doTry` catch handlers keep
    /// matching.
    ///
    /// The enum is `#[non_exhaustive]`; this match lives in the defining crate (camel-api),
    /// so internal exhaustive matching is allowed. Adding a new variant without updating
    /// this method will fail to compile, surfaced by `variant_name_tests`.
    pub fn variant_name(&self) -> &'static str {
        match self {
            Self::ComponentNotFound(_) => "ComponentNotFound",
            Self::EndpointCreationFailed(_) => "EndpointCreationFailed",
            Self::EndpointCreationFailedWithSource(_, _) => "EndpointCreationFailed",
            Self::ProcessorError(_) => "ProcessorError",
            Self::ProcessorErrorWithSource(_, _) => "ProcessorError",
            Self::AuthProviderUnavailable(_) => "ProcessorError",
            Self::TypeConversionFailed(_) => "TypeConversionFailed",
            Self::InvalidUri(_) => "InvalidUri",
            Self::ChannelClosed => "ChannelClosed",
            Self::RouteError(_) => "RouteError",
            Self::Io(_) => "Io",
            Self::DeadLetterChannelFailed(_) => "DeadLetterChannelFailed",
            Self::CircuitOpen(_) => "CircuitOpen",
            Self::HttpOperationFailed { .. } => "HttpOperationFailed",
            Self::ConsumerStopping => "ConsumerStopping",
            Self::Config(_) => "Config",
            Self::ConfigValidation(_) => "ConfigValidation",
            Self::AlreadyConsumed => "AlreadyConsumed",
            Self::StreamLimitExceeded(_) => "StreamLimitExceeded",
            Self::Unauthenticated(_) => "Unauthenticated",
            Self::Unauthorized(_) => "Unauthorized",
            Self::ValidationError(_) => "ValidationError",
            Self::TemplateReload(_) => "TemplateReload",
            Self::EndpointUri(_) => "EndpointUri",
            Self::UnsupportedMediaType { .. } => "UnsupportedMediaType",
            Self::NotAcceptable { .. } => "NotAcceptable",
            Self::ExpressionFailed { .. } => "ExpressionFailed",
            Self::Business { .. } => "Business",
            Self::Transaction(_) => "Transaction",
            Self::UserMetric(_) => "UserMetric",
            Self::ConfigInstrument(_) => "ConfigInstrument",
            Self::HostCapability(_) => "HostCapability",
            Self::TraceAttribute(_) => "TraceAttribute",
            Self::WithCleanup { .. } => self.primary().variant_name(),
        }
    }

    /// Attach typed cleanup context to this failure.
    ///
    /// Boxes `self` as the carry's primary and keeps `cleanup` / `outcome` as
    /// additive diagnostics. Classification, matching and `std::error::Error::source`
    /// all continue to resolve to the primary; see [`CamelError::WithCleanup`].
    #[must_use]
    pub fn with_cleanup(
        self,
        cleanup: TransactionError,
        outcome: TransactionOutcome,
    ) -> CamelError {
        CamelError::WithCleanup {
            primary: Box::new(self),
            cleanup,
            outcome,
        }
    }

    /// The innermost non-[`CamelError::WithCleanup`] failure.
    ///
    /// A bare variant returns itself; every carry wrapper is skipped, so a
    /// nested carry resolves to the underlying failure.
    #[must_use]
    pub fn primary(&self) -> &CamelError {
        let mut current = self;
        while let Self::WithCleanup { primary, .. } = current {
            current = primary.as_ref();
        }
        current
    }

    /// The cleanup pair carried by this error, if it is a
    /// [`CamelError::WithCleanup`].
    ///
    /// Returns `Some` for the carry's own (outermost) pair only; a bare variant
    /// returns `None`. An inner carry of a nested construction is reachable
    /// through `std::error::Error::source()`.
    #[must_use]
    pub fn cleanup(&self) -> Option<(&TransactionError, TransactionOutcome)> {
        match self {
            Self::WithCleanup {
                cleanup, outcome, ..
            } => Some((cleanup, *outcome)),
            _ => None,
        }
    }
}

impl From<std::io::Error> for CamelError {
    fn from(err: std::io::Error) -> Self {
        CamelError::Io(err.to_string())
    }
}

impl From<crate::template::TemplateError> for CamelError {
    fn from(err: crate::template::TemplateError) -> Self {
        match err {
            crate::template::TemplateError::TraceAttribute(e) => CamelError::TraceAttribute(e),
            other => CamelError::Config(other.to_string()),
        }
    }
}

impl From<ConfigValidationError> for CamelError {
    fn from(e: ConfigValidationError) -> Self {
        CamelError::ConfigValidation(e)
    }
}

impl From<EndpointUriError> for CamelError {
    fn from(e: EndpointUriError) -> Self {
        CamelError::EndpointUri(e)
    }
}

/// Boxed trait-object error used by Tower middleware (`Service::Error`).
pub type BoxError = std::boxed::Box<dyn std::error::Error + Send + Sync + 'static>;

/// Returns `true` when an [`tower::timeout::error::Elapsed`] appears anywhere
/// in the source chain rooted at `err`.
///
/// The walk starts at `err` itself: `TimeoutLayer` boxes a bare `Elapsed` with
/// no wrapper, so skipping the root would miss the common timeout case.
fn source_chain_contains_elapsed(err: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = Some(err);
    while let Some(source) = current {
        if source
            .downcast_ref::<tower::timeout::error::Elapsed>()
            .is_some()
        {
            return true;
        }
        current = std::error::Error::source(source);
    }
    false
}

/// Converts a boxed middleware error into a [`CamelError`].
///
/// A boxed [`CamelError`] passes through unchanged. This keeps native exception
/// matching and fault classification intact after a middleware hop instead of
/// double-wrapping it as a processor error.
///
/// Any other boxed error becomes [`CamelError::ProcessorErrorWithSource`] with
/// the original error preserved as the source, so the chain stays inspectable.
/// A Tower timeout anywhere in the chain (not only at its root) is reported as
/// a middleware timeout.
///
/// The payload is an [`OpaqueErrorSource`] around the `Arc`, not a bare `Arc`.
/// With a bare `Arc` the chain would skip the pointee: thiserror's generated
/// `source()` delegates through std's forwarding `Error for Arc<T>` impl to the
/// pointee's own `source()`. The wrapper instead returns the pointee DIRECTLY
/// from its own `source()`, with no `Arc` hop, so the concrete error is the
/// FIRST node of the public chain — `err.source()` already yields it, and
/// `downcast_ref` reaches it at hop 1 (e.g.
/// `tower::timeout::error::Elapsed`).
///
/// # Examples
///
/// A boxed [`CamelError`] is returned unchanged:
///
/// ```
/// use std::error::Error;
///
/// use camel_api::error::CamelError;
///
/// let boxed: Box<dyn Error + Send + Sync> = Box::new(CamelError::InvalidUri("u".into()));
/// match CamelError::from(boxed) {
///     CamelError::InvalidUri(uri) => assert_eq!(uri, "u"),
///     other => panic!("expected pass-through, got {other:?}"),
/// }
/// ```
///
/// A timeout nested in the source chain is classified as a middleware timeout,
/// and the source is preserved:
///
/// ```
/// use std::error::Error;
///
/// use camel_api::error::CamelError;
/// use tower::timeout::error::Elapsed;
///
/// #[derive(Debug)]
/// struct TimedOut(Elapsed);
///
/// impl std::fmt::Display for TimedOut {
///     fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
///         f.write_str("middleware call timed out")
///     }
/// }
///
/// impl Error for TimedOut {
///     fn source(&self) -> Option<&(dyn Error + 'static)> {
///         Some(&self.0)
///     }
/// }
///
/// let boxed: Box<dyn Error + Send + Sync> = Box::new(TimedOut(Elapsed::new()));
/// let err = CamelError::from(boxed);
/// assert!(err.to_string().contains("middleware timeout elapsed"));
///
/// let mut source = err.source();
/// let mut reached_elapsed = false;
/// while let Some(inner) = source {
///     if inner.downcast_ref::<Elapsed>().is_some() {
///         reached_elapsed = true;
///         break;
///     }
///     source = inner.source();
/// }
/// assert!(reached_elapsed, "source chain must reach the original Elapsed");
/// ```
impl From<BoxError> for CamelError {
    fn from(err: BoxError) -> Self {
        // Pass a native CamelError through untouched: double-wrapping it would
        // break doTry catch-by-variant matching and fault classification.
        match err.downcast::<CamelError>() {
            Ok(camel_error) => *camel_error,
            Err(err) => {
                let message = if source_chain_contains_elapsed(err.as_ref()) {
                    "middleware timeout elapsed"
                } else {
                    "middleware error"
                };
                CamelError::ProcessorErrorWithSource(
                    message.to_string(),
                    Arc::new(OpaqueErrorSource::new(Arc::from(err))),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // `super::*` brings in thiserror's `Error` derive macro; import the trait
    // anonymously so `source()` is callable in tests.
    use std::error::Error as _;

    /// Minimal source error for opaque-provenance tests.
    #[derive(Debug)]
    struct SampleSource;

    impl fmt::Display for SampleSource {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("sample source")
        }
    }

    impl std::error::Error for SampleSource {}

    /// Wrapper whose only source is a tower timeout [`Elapsed`], used to prove
    /// the `BoxError` conversion walks the whole source chain.
    ///
    /// [`Elapsed`]: tower::timeout::error::Elapsed
    #[derive(Debug)]
    struct ElapsedSourcedError(tower::timeout::error::Elapsed);

    impl fmt::Display for ElapsedSourcedError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("wrapped middleware failure")
        }
    }

    impl std::error::Error for ElapsedSourcedError {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.0)
        }
    }

    #[test]
    fn boxed_camel_error_passthrough_unchanged() {
        let boxed: Box<dyn std::error::Error + Send + Sync> =
            Box::<dyn std::error::Error + Send + Sync>::from(CamelError::InvalidUri(
                "u".to_string(),
            ));
        let err = CamelError::from(boxed);
        match err {
            CamelError::InvalidUri(uri) => assert_eq!(uri, "u"),
            other => panic!("expected InvalidUri passthrough, got {other:?}"),
        }
    }

    /// Asserts a tower [`Elapsed`] is reachable through the public
    /// [`std::error::Error::source`] chain within `max_hops` hops.
    ///
    /// This is the real consumer path: the `ProcessorErrorWithSource` payload is
    /// opaque, so callers can only walk `source()` and `downcast_ref`.
    ///
    /// [`Elapsed`]: tower::timeout::error::Elapsed
    fn assert_elapsed_within_source_hops(err: &CamelError, max_hops: usize) {
        let mut current = err.source();
        for _ in 0..max_hops {
            let Some(node) = current else { break };
            if node
                .downcast_ref::<tower::timeout::error::Elapsed>()
                .is_some()
            {
                return;
            }
            current = node.source();
        }
        panic!("source chain does not reach tower Elapsed within {max_hops} hops: {err:?}");
    }

    #[test]
    fn timeout_error_classified_through_source_chain() {
        let boxed: Box<dyn std::error::Error + Send + Sync> =
            Box::new(ElapsedSourcedError(tower::timeout::error::Elapsed::new()));
        let err = CamelError::from(boxed);
        assert!(
            err.to_string().contains("middleware timeout elapsed"),
            "unexpected display: {err}"
        );
        assert_elapsed_within_source_hops(&err, 3);
    }

    #[test]
    fn bare_elapsed_root_error_classified_as_timeout() {
        // Mirrors probe P4: `TimeoutLayer` boxes a bare `Elapsed` at the chain
        // root, with no wrapper error to walk through. The `OpaqueErrorSource`
        // payload still surfaces it as a downcastable chain node (hop 1).
        let boxed: Box<dyn std::error::Error + Send + Sync> =
            Box::new(tower::timeout::error::Elapsed::new());
        let err = CamelError::from(boxed);
        assert!(
            err.to_string().contains("middleware timeout elapsed"),
            "unexpected display: {err}"
        );
        assert_elapsed_within_source_hops(&err, 3);
    }

    #[test]
    #[allow(clippy::io_other_error)]
    fn plain_box_error_preserves_source() {
        let boxed: Box<dyn std::error::Error + Send + Sync> =
            Box::new(std::io::Error::new(std::io::ErrorKind::Other, "boom"));
        let err = CamelError::from(boxed);
        match &err {
            CamelError::ProcessorErrorWithSource(message, _) => {
                assert!(
                    message.contains("middleware error"),
                    "unexpected message: {message}"
                );
            }
            other => panic!("expected ProcessorErrorWithSource, got {other:?}"),
        }
        let source = err
            .source()
            .expect("ProcessorErrorWithSource carries a source");
        assert_eq!(source.to_string(), "boom");
    }

    fn all_error_samples() -> Vec<CamelError> {
        vec![
            CamelError::ComponentNotFound("x".to_string()),
            CamelError::EndpointCreationFailed("x".to_string()),
            CamelError::EndpointCreationFailedWithSource(
                "x".to_string(),
                OpaqueErrorSource::new(Arc::new(SampleSource)),
            ),
            CamelError::ProcessorError("x".to_string()),
            CamelError::ProcessorErrorWithSource(
                "x".to_string(),
                Arc::new(std::io::Error::other("inner")),
            ),
            CamelError::TypeConversionFailed("x".to_string()),
            CamelError::InvalidUri("x".to_string()),
            CamelError::ChannelClosed,
            CamelError::RouteError("x".to_string()),
            CamelError::Io("x".to_string()),
            CamelError::DeadLetterChannelFailed("x".to_string()),
            CamelError::CircuitOpen("x".to_string()),
            CamelError::HttpOperationFailed {
                method: "GET".to_string(),
                url: "https://example.com".to_string(),
                status_code: 500,
                status_text: "Internal Server Error".to_string(),
                response_body: Some("error".to_string()),
            },
            CamelError::ConsumerStopping,
            CamelError::Config("x".to_string()),
            CamelError::ConfigValidation(ConfigValidationError::ThrottlerMaxRequestsZero),
            CamelError::AlreadyConsumed,
            CamelError::StreamLimitExceeded(42),
            CamelError::Unauthenticated("token expired".to_string()),
            CamelError::Unauthorized("missing admin role".to_string()),
            CamelError::AuthProviderUnavailable("jwks down".to_string()),
            CamelError::ValidationError("body does not match schema".to_string()),
            CamelError::TemplateReload("reload failed".to_string()),
            CamelError::EndpointUri(EndpointUriError::MissingScheme),
            CamelError::UnsupportedMediaType {
                consumed: "text/plain".to_string(),
                declared: "application/json".to_string(),
            },
            CamelError::NotAcceptable {
                accept: "application/xml".to_string(),
                produced: "application/json".to_string(),
            },
        ]
    }

    #[test]
    fn test_http_operation_failed_display() {
        let err = CamelError::HttpOperationFailed {
            method: "GET".to_string(),
            url: "https://example.com/test".to_string(),
            status_code: 404,
            status_text: "Not Found".to_string(),
            response_body: Some("page not found".to_string()),
        };
        let msg = format!("{err}");
        assert!(msg.contains("404"));
        assert!(msg.contains("Not Found"));
    }

    #[test]
    fn test_http_operation_failed_clone() {
        let err = CamelError::HttpOperationFailed {
            method: "POST".to_string(),
            url: "https://api.example.com/users".to_string(),
            status_code: 500,
            status_text: "Internal Server Error".to_string(),
            response_body: None,
        };
        let cloned = err.clone();
        assert!(matches!(
            cloned,
            CamelError::HttpOperationFailed {
                status_code: 500,
                ..
            }
        ));
    }

    #[test]
    fn test_classify_maps_all_variants() {
        assert_eq!(
            CamelError::ComponentNotFound("x".to_string()).classify(),
            "component"
        );
        assert_eq!(
            CamelError::EndpointCreationFailed("x".to_string()).classify(),
            "endpoint"
        );
        assert_eq!(
            CamelError::ProcessorError("x".to_string()).classify(),
            "processor"
        );
        assert_eq!(
            CamelError::TypeConversionFailed("x".to_string()).classify(),
            "type_conversion"
        );
        assert_eq!(
            CamelError::InvalidUri("x".to_string()).classify(),
            "endpoint"
        );
        assert_eq!(CamelError::ChannelClosed.classify(), "channel");
        assert_eq!(CamelError::RouteError("x".to_string()).classify(), "route");
        assert_eq!(CamelError::Io("x".to_string()).classify(), "io");
        assert_eq!(
            CamelError::DeadLetterChannelFailed("x".to_string()).classify(),
            "dead_letter"
        );
        assert_eq!(
            CamelError::CircuitOpen("x".to_string()).classify(),
            "circuit_open"
        );
        assert_eq!(
            CamelError::HttpOperationFailed {
                method: "GET".to_string(),
                url: "https://example.com".to_string(),
                status_code: 500,
                status_text: "Internal Server Error".to_string(),
                response_body: None,
            }
            .classify(),
            "http"
        );
        assert_eq!(CamelError::Config("x".to_string()).classify(), "config");
        assert_eq!(
            CamelError::ConfigValidation(ConfigValidationError::ThrottlerMaxRequestsZero)
                .classify(),
            "config"
        );
        assert_eq!(CamelError::AlreadyConsumed.classify(), "type_conversion");
        assert_eq!(CamelError::StreamLimitExceeded(42).classify(), "stream");
        assert_eq!(
            CamelError::ValidationError("bad".to_string()).classify(),
            "validation"
        );
    }

    #[test]
    fn test_classify_output_is_ascii_and_short() {
        for error in all_error_samples() {
            let class = error.classify();
            assert!(class.is_ascii());
            // "unsupported_media_type" (REST negotiation, L2) sets the floor at 22
            assert!(class.len() <= 22, "class too long: {class}");
        }
    }

    #[test]
    fn test_auth_variants_classify() {
        assert_eq!(
            CamelError::Unauthenticated("x".to_string()).classify(),
            "unauthenticated"
        );
        assert_eq!(
            CamelError::Unauthorized("x".to_string()).classify(),
            "unauthorized"
        );
    }

    #[test]
    fn test_validation_error_classify() {
        assert_eq!(
            CamelError::ValidationError("bad".to_string()).classify(),
            "validation"
        );
    }

    #[test]
    fn template_reload_classifies_as_template() {
        let err = CamelError::TemplateReload("boom".into());
        assert_eq!(err.classify(), "template");
    }

    #[test]
    fn template_reload_variant_name() {
        let err = CamelError::TemplateReload("boom".into());
        assert_eq!(err.variant_name(), "TemplateReload");
    }

    #[test]
    fn test_auth_variants_are_clone() {
        let err = CamelError::Unauthenticated("test".to_string());
        let cloned = err.clone();
        assert!(matches!(cloned, CamelError::Unauthenticated(_)));

        let err2 = CamelError::Unauthorized("test".to_string());
        let cloned2 = err2.clone();
        assert!(matches!(cloned2, CamelError::Unauthorized(_)));
    }

    #[test]
    fn classification_unchanged_for_callers() {
        // Pins the contract the pipeline-tracer circuit_open exclusion
        // relies on (dashboard-observability D2): CircuitOpen must keep
        // classifying as "circuit_open" — callers and the tracer skip
        // branch match on exactly this literal.
        assert_eq!(
            CamelError::CircuitOpen("breaker open".into()).classify(),
            "circuit_open"
        );
    }

    #[test]
    fn auth_provider_unavailable_display_carries_detail() {
        let err = CamelError::AuthProviderUnavailable("conn refused".into());
        let msg = err.to_string();
        assert!(msg.contains("conn refused"));
        assert!(
            msg.starts_with("Auth provider unavailable"),
            "display should start with 'Auth provider unavailable', got: {msg}"
        );
    }

    #[test]
    fn classify_negotiation_errors() {
        let unsupported = CamelError::UnsupportedMediaType {
            consumed: "text/plain".into(),
            declared: "application/json".into(),
        };
        let not_acceptable = CamelError::NotAcceptable {
            accept: "application/xml".into(),
            produced: "application/json".into(),
        };
        assert_eq!(unsupported.classify(), "unsupported_media_type");
        assert_eq!(not_acceptable.classify(), "not_acceptable");
    }

    #[test]
    fn variant_names_negotiation_errors() {
        let unsupported = CamelError::UnsupportedMediaType {
            consumed: "text/plain".into(),
            declared: "application/json".into(),
        };
        let not_acceptable = CamelError::NotAcceptable {
            accept: "application/xml".into(),
            produced: "application/json".into(),
        };
        assert_eq!(unsupported.variant_name(), "UnsupportedMediaType");
        assert_eq!(not_acceptable.variant_name(), "NotAcceptable");
    }

    #[test]
    fn error_classification_label_is_pinned() {
        // Pins `classify()` labels for every variant the ADR-0096 fault-blame
        // change touches, so a silent label move fails here first.
        let type_conversion = CamelError::TypeConversionFailed(String::new());
        let validation = CamelError::ValidationError(String::new());
        let unsupported = CamelError::UnsupportedMediaType {
            consumed: String::new(),
            declared: String::new(),
        };
        let not_acceptable = CamelError::NotAcceptable {
            accept: String::new(),
            produced: String::new(),
        };
        let unauthenticated = CamelError::Unauthenticated(String::new());
        let unauthorized = CamelError::Unauthorized(String::new());
        let processor_with_source = CamelError::ProcessorErrorWithSource(
            String::new(),
            Arc::new(std::io::Error::other("inner")),
        );
        let consumer_stopping = CamelError::ConsumerStopping;

        assert_eq!(
            type_conversion.classify(),
            "type_conversion",
            "TypeConversionFailed must classify as type_conversion (ADR-0096)"
        );
        assert_eq!(
            validation.classify(),
            "validation",
            "ValidationError must classify as validation"
        );
        assert_eq!(
            unsupported.classify(),
            "unsupported_media_type",
            "UnsupportedMediaType must classify as unsupported_media_type"
        );
        assert_eq!(
            not_acceptable.classify(),
            "not_acceptable",
            "NotAcceptable must classify as not_acceptable"
        );
        assert_eq!(
            unauthenticated.classify(),
            "unauthenticated",
            "Unauthenticated must classify as unauthenticated"
        );
        assert_eq!(
            unauthorized.classify(),
            "unauthorized",
            "Unauthorized must classify as unauthorized"
        );
        assert_eq!(
            processor_with_source.classify(),
            "processor",
            "ProcessorErrorWithSource must classify as processor"
        );
        assert_eq!(
            consumer_stopping.classify(),
            "consumer_stop",
            "ConsumerStopping must classify as consumer_stop"
        );
    }

    #[test]
    fn display_negotiation_errors() {
        let unsupported = CamelError::UnsupportedMediaType {
            consumed: "text/plain".into(),
            declared: "application/json".into(),
        };
        let not_acceptable = CamelError::NotAcceptable {
            accept: "application/xml".into(),
            produced: "application/json".into(),
        };
        let unsupported_msg = unsupported.to_string();
        assert!(unsupported_msg.contains("text/plain"));
        assert!(unsupported_msg.contains("application/json"));
        let not_acceptable_msg = not_acceptable.to_string();
        assert!(not_acceptable_msg.contains("application/xml"));
        assert!(not_acceptable_msg.contains("application/json"));
    }

    #[test]
    fn expression_failed_display_has_no_exchange_data() {
        let err = CamelError::ExpressionFailed {
            language: "rhai".to_string(),
            route_id: "r1".to_string(),
            step_id: "set_property#0".to_string(),
            verb: "set_property".to_string(),
            class: ExpressionErrorClass::Arithmetic,
            position: Some(ErrorPosition { line: 3, column: 8 }),
            conversion: None,
            cause: None,
        };
        let msg = err.to_string();
        assert!(msg.contains("arithmetic"), "missing class: {msg}");
        assert!(msg.contains("rhai"), "missing language: {msg}");
        assert!(msg.contains("set_property"), "missing verb/step: {msg}");
        assert!(msg.contains("3:8"), "missing position: {msg}");
        // Nothing beyond the metadata fields: the full rendering is pinned.
        assert_eq!(
            msg,
            "expression failed: arithmetic in rhai `set_property` step \
             `set_property#0` (route `r1`) at 3:8"
        );
    }

    #[test]
    fn expression_failed_variant_name() {
        let err = CamelError::ExpressionFailed {
            language: "rhai".to_string(),
            route_id: "r1".to_string(),
            step_id: "set_property#0".to_string(),
            verb: "set_property".to_string(),
            class: ExpressionErrorClass::Runtime,
            position: None,
            conversion: None,
            cause: None,
        };
        assert_eq!(err.variant_name(), "ExpressionFailed");
    }

    #[test]
    fn config_validation_error_on_exception_conflict_display() {
        let err = ConfigValidationError::OnExceptionStepsHandledByConflict;
        let msg = format!("{err}");
        assert!(msg.contains("steps"));
        assert!(msg.contains("handled_by"));
        assert!(msg.contains("exclusive"));
    }

    #[test]
    fn opaque_error_source_exposes_only_pointee() {
        let src = OpaqueErrorSource::new(Arc::new(SampleSource));
        let pointee = src.source().unwrap();
        assert!(pointee.downcast_ref::<SampleSource>().is_some());
    }

    #[test]
    fn endpoint_creation_failed_with_source_aliases_to_plain() {
        let e = CamelError::EndpointCreationFailedWithSource(
            "d".to_string(),
            OpaqueErrorSource::new(Arc::new(SampleSource)),
        );
        assert_eq!(e.variant_name(), "EndpointCreationFailed");
        assert_eq!(e.classify(), "endpoint");
        assert_eq!(e.to_string(), "Endpoint creation failed: d");
    }

    #[test]
    fn clone_preserves_variant_identity_for_all_error_samples() {
        for e in all_error_samples() {
            let c = e.clone();
            assert_eq!(c.variant_name(), e.variant_name());
            assert_eq!(c.classify(), e.classify());
            assert_eq!(c.to_string(), e.to_string());
        }
    }

    #[test]
    fn camel_error_clone_preserves_source_provenance() {
        let e = CamelError::EndpointCreationFailedWithSource(
            "d".to_string(),
            OpaqueErrorSource::new(Arc::new(SampleSource)),
        );
        let c = e.clone();
        // `CamelError::source()` (thiserror #[source]) yields the wrapper
        // itself; the pointee is one more `source()` hop away — that hop is
        // the pointee-only mechanism under test (no Arc wrapper in between).
        let wrapper = c.source().unwrap();
        let pointee = wrapper.source().unwrap();
        assert!(pointee.downcast_ref::<SampleSource>().is_some());
    }
}

#[cfg(test)]
mod variant_name_tests {
    use super::{
        CamelError, ConfigValidationError, EndpointUriError, ExpressionErrorClass,
        OpaqueErrorSource, RedactedJson,
    };
    use crate::trace_attributes::TraceAttributeError;
    use crate::transaction::{TransactionError, TransactionOutcome};
    use std::sync::Arc;

    /// Representative value for each enum variant. This test fails to compile
    /// when a new variant is added to CamelError without updating variant_name().
    /// The enum is `#[non_exhaustive]` but this match lives in the same crate, so internal
    /// exhaustive matching is allowed.
    ///
    /// The table must list every variant exactly once (`cases.len()` is asserted
    /// below). When adding a CamelError variant, also update
    /// `test_exception_kind_vocabulary_classification_guard` in
    /// crates/camel-dsl/src/compile.rs and make the register-or-document
    /// decision (bd rc-5u8co).
    #[test]
    fn variant_name_covers_all_variants() {
        let cases: Vec<(CamelError, &str)> = vec![
            (
                CamelError::ComponentNotFound("x".into()),
                "ComponentNotFound",
            ),
            (
                CamelError::EndpointCreationFailed("x".into()),
                "EndpointCreationFailed",
            ),
            (
                CamelError::EndpointCreationFailedWithSource(
                    "x".into(),
                    OpaqueErrorSource::new(Arc::new(std::io::Error::other("y"))),
                ),
                "EndpointCreationFailed", // aliased
            ),
            (CamelError::ProcessorError("x".into()), "ProcessorError"),
            (
                CamelError::ProcessorErrorWithSource(
                    "x".into(),
                    Arc::new(std::io::Error::other("y")),
                ),
                "ProcessorError", // aliased
            ),
            (
                CamelError::TypeConversionFailed("x".into()),
                "TypeConversionFailed",
            ),
            (CamelError::InvalidUri("x".into()), "InvalidUri"),
            (CamelError::ChannelClosed, "ChannelClosed"),
            (CamelError::RouteError("x".into()), "RouteError"),
            (CamelError::Io("x".into()), "Io"),
            (
                CamelError::DeadLetterChannelFailed("x".into()),
                "DeadLetterChannelFailed",
            ),
            (CamelError::CircuitOpen("x".into()), "CircuitOpen"),
            (
                CamelError::HttpOperationFailed {
                    method: "GET".into(),
                    url: "https://example.com".into(),
                    status_code: 500,
                    status_text: "Internal Server Error".into(),
                    response_body: None,
                },
                "HttpOperationFailed",
            ),
            (CamelError::ConsumerStopping, "ConsumerStopping"),
            (CamelError::Config("x".into()), "Config"),
            (
                CamelError::ConfigValidation(ConfigValidationError::ThrottlerMaxRequestsZero),
                "ConfigValidation",
            ),
            (CamelError::AlreadyConsumed, "AlreadyConsumed"),
            (CamelError::StreamLimitExceeded(42), "StreamLimitExceeded"),
            (CamelError::Unauthenticated("x".into()), "Unauthenticated"),
            (CamelError::Unauthorized("x".into()), "Unauthorized"),
            (CamelError::ValidationError("bad".into()), "ValidationError"),
            (CamelError::TemplateReload("x".into()), "TemplateReload"),
            (
                CamelError::EndpointUri(EndpointUriError::MissingScheme),
                "EndpointUri",
            ),
            (
                CamelError::UnsupportedMediaType {
                    consumed: "text/plain".into(),
                    declared: "application/json".into(),
                },
                "UnsupportedMediaType",
            ),
            (
                CamelError::NotAcceptable {
                    accept: "application/xml".into(),
                    produced: "application/json".into(),
                },
                "NotAcceptable",
            ),
            (
                CamelError::ExpressionFailed {
                    language: "rhai".into(),
                    route_id: "r1".into(),
                    step_id: "set_property#0".into(),
                    verb: "set_property".into(),
                    class: ExpressionErrorClass::Runtime,
                    position: None,
                    conversion: None,
                    cause: None,
                },
                "ExpressionFailed",
            ),
            (
                CamelError::AuthProviderUnavailable("x".into()),
                "ProcessorError",
            ),
            (
                CamelError::Business {
                    code: "ORDER_NOT_FOUND".into(),
                    kind: "not-found".into(),
                    message: "m".into(),
                    data: None,
                },
                "Business",
            ),
            (
                CamelError::Transaction(TransactionError::ManagerMissing {
                    datasource: "pg".into(),
                }),
                "Transaction",
            ),
            (
                CamelError::Transaction(TransactionError::Timeout {
                    datasource: "pg".into(),
                    elapsed_ms: 30,
                })
                .with_cleanup(
                    TransactionError::RollbackUncertain {
                        datasource: "pg".into(),
                    },
                    TransactionOutcome::Detached,
                ),
                "Transaction",
            ),
            (
                CamelError::UserMetric(crate::user_metrics::MetricStepError::InstrumentMissing),
                "UserMetric",
            ),
            (
                CamelError::ConfigInstrument(
                    crate::config_instruments::ConfigInstrumentError::DuplicateName {
                        name: "app_orders".into(),
                    },
                ),
                "ConfigInstrument",
            ),
            (
                CamelError::HostCapability(crate::host_capability::HostCapabilityError {
                    profile: "worker".into(),
                    violations: Vec::new(),
                }),
                "HostCapability",
            ),
            (
                CamelError::TraceAttribute(TraceAttributeError::ReservedKey {
                    route_id: "r".into(),
                    key: "duration_ms".into(),
                }),
                "TraceAttribute",
            ),
        ];

        assert_eq!(
            cases.len(),
            34,
            "variant_name_covers_all_variants must cover every CamelError variant; \
             extend this table and the camel-dsl classification guard"
        );

        for (err, expected) in cases {
            assert_eq!(
                err.variant_name(),
                expected,
                "variant_name mismatch for {:?}",
                err
            );
        }
    }

    #[test]
    fn classify_and_variant_name_business() {
        let err = CamelError::Business {
            code: "ORDER_NOT_FOUND".to_string(),
            kind: "not-found".to_string(),
            message: "m".to_string(),
            data: None,
        };

        assert_eq!(err.classify(), "business");
        assert_eq!(err.variant_name(), "Business");
    }

    #[test]
    fn debug_on_data_newtype_redacts() {
        let data = RedactedJson::new(serde_json::json!({"secret": "hunter2"}));
        let err = CamelError::Business {
            code: "ORDER_NOT_FOUND".to_string(),
            kind: "not-found".to_string(),
            message: "m".to_string(),
            data: Some(data.clone()),
        };

        let rendered = format!("{err:?}");
        assert!(
            rendered.contains("[redacted]"),
            "missing redaction marker: {rendered}"
        );
        assert!(!rendered.contains("hunter2"), "data leaked: {rendered}");
        assert_eq!(format!("{data:?}"), "[redacted]");
        // Redaction must not weaken structural equality of the payload.
        assert_eq!(
            data,
            RedactedJson::new(serde_json::json!({"secret": "hunter2"}))
        );
    }

    #[test]
    fn display_includes_code_and_kind_but_redacts_message_and_data() {
        let err = CamelError::Business {
            code: "ORDER_NOT_FOUND".to_string(),
            kind: "not-found".to_string(),
            message: "secret-message".to_string(),
            data: Some(RedactedJson::new(serde_json::json!({"secret": "hunter2"}))),
        };

        let rendered = format!("{err}");
        assert!(
            rendered.contains("ORDER_NOT_FOUND"),
            "Display must include the code: {rendered}"
        );
        assert!(
            rendered.contains("not-found"),
            "Display must include the kind: {rendered}"
        );
        assert!(
            !rendered.contains("secret-message"),
            "Display leaked the log-only message: {rendered}"
        );
        assert!(
            !rendered.contains("hunter2"),
            "Display leaked the data payload: {rendered}"
        );
    }

    #[test]
    fn auth_provider_unavailable_classifies_as_processor() {
        let err = CamelError::AuthProviderUnavailable("jwks down".into());
        assert_eq!(err.classify(), "processor");
    }

    #[test]
    fn auth_provider_unavailable_variant_name_aliases_processor_error() {
        let err = CamelError::AuthProviderUnavailable("jwks down".into());
        assert_eq!(err.variant_name(), "ProcessorError");
    }
}

#[cfg(test)]
mod cleanup_context_tests {
    use super::CamelError;
    use crate::transaction::{TransactionError, TransactionOutcome};

    /// Primary failure used by every carry test: a transaction timeout.
    fn timeout() -> CamelError {
        CamelError::Transaction(TransactionError::Timeout {
            datasource: "pg".into(),
            elapsed_ms: 30,
        })
    }

    /// Cleanup uncertainty used by every carry test.
    fn rollback_uncertain() -> TransactionError {
        TransactionError::RollbackUncertain {
            datasource: "pg".into(),
        }
    }

    #[test]
    fn with_cleanup_delegates_classify_to_the_primary() {
        let bare = timeout();
        let expected = bare.classify();
        let wrapped = bare.with_cleanup(rollback_uncertain(), TransactionOutcome::Detached);

        assert_eq!(wrapped.classify(), expected);
        assert_eq!(wrapped.classify(), "transaction");
        assert!(
            matches!(
                wrapped.primary(),
                CamelError::Transaction(TransactionError::Timeout { .. })
            ),
            "primary must resolve to the wrapped Timeout, got {:?}",
            wrapped.primary()
        );
    }

    #[test]
    fn with_cleanup_delegates_variant_name_to_the_primary() {
        let bare = timeout();
        let expected = bare.variant_name();
        let wrapped = bare.with_cleanup(rollback_uncertain(), TransactionOutcome::Detached);

        assert_eq!(wrapped.variant_name(), expected);
        assert_eq!(wrapped.variant_name(), "Transaction");
    }

    #[test]
    fn with_cleanup_clone_is_field_by_field() {
        let wrapped = timeout().with_cleanup(rollback_uncertain(), TransactionOutcome::Detached);
        let cloned = wrapped.clone();
        let expected_cleanup = rollback_uncertain();

        assert_eq!(
            cloned.cleanup(),
            Some((&expected_cleanup, TransactionOutcome::Detached)),
            "clone must keep the cleanup pair, not delegate to the primary"
        );
        assert!(
            matches!(
                cloned.primary(),
                CamelError::Transaction(TransactionError::Timeout { .. })
            ),
            "clone must keep the Timeout primary, got {:?}",
            cloned.primary()
        );
        assert_eq!(cloned.to_string(), wrapped.to_string());
    }

    #[test]
    fn with_cleanup_source_is_the_primary() {
        let wrapped = timeout().with_cleanup(rollback_uncertain(), TransactionOutcome::Detached);
        let source =
            std::error::Error::source(&wrapped).expect("the carry exposes the primary as source");
        let boxed = source
            .downcast_ref::<Box<CamelError>>()
            .expect("thiserror keeps the boxed primary as Box<CamelError>");

        assert!(
            matches!(
                **boxed,
                CamelError::Transaction(TransactionError::Timeout { .. })
            ),
            "boxed source must be the Timeout primary, got {:?}",
            **boxed
        );
    }

    #[test]
    fn cleanup_accessor_returns_payload_only_when_wrapped() {
        let wrapped = timeout().with_cleanup(rollback_uncertain(), TransactionOutcome::Detached);
        let expected_cleanup = rollback_uncertain();

        assert_eq!(
            wrapped.cleanup(),
            Some((&expected_cleanup, TransactionOutcome::Detached))
        );
        assert_eq!(timeout().cleanup(), None);
    }

    #[test]
    fn with_cleanup_display_includes_both() {
        let wrapped = timeout().with_cleanup(rollback_uncertain(), TransactionOutcome::Detached);
        let rendered = wrapped.to_string();

        assert!(
            rendered.contains("timed out after 30 ms"),
            "Display must keep the primary text: {rendered}"
        );
        assert!(
            rendered.contains("rollback on datasource 'pg' is uncertain"),
            "Display must keep the cleanup text: {rendered}"
        );
    }

    #[test]
    fn nested_carry_primary_skips_wrappers() {
        let inner = CamelError::ProcessorError("p".into())
            .with_cleanup(rollback_uncertain(), TransactionOutcome::Detached);
        let outer = inner.with_cleanup(
            TransactionError::CommitUncertain {
                datasource: "pg".into(),
            },
            TransactionOutcome::Detached,
        );

        assert!(
            matches!(outer.primary(), CamelError::ProcessorError(_)),
            "primary must skip every wrapper, got {:?}",
            outer.primary()
        );
        assert_eq!(outer.classify(), "processor");
        assert_eq!(outer.variant_name(), "ProcessorError");

        let expected_cleanup = TransactionError::CommitUncertain {
            datasource: "pg".into(),
        };
        assert_eq!(
            outer.cleanup(),
            Some((&expected_cleanup, TransactionOutcome::Detached)),
            "cleanup must report the outer pair only"
        );

        let source = std::error::Error::source(&outer)
            .expect("the outer carry exposes its primary as source");
        let boxed = source
            .downcast_ref::<Box<CamelError>>()
            .expect("the source is the boxed inner carry");
        assert!(
            matches!(**boxed, CamelError::WithCleanup { .. }),
            "the inner carry must stay reachable through the source chain, got {:?}",
            **boxed
        );
    }
}
