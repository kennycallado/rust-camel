//! # rust-camel API
//!
//! Core Camel abstractions: exchanges, messages, body, errors, processors.
//!
//! Note: Component, Endpoint, Consumer, Producer traits are defined in
//! `camel-component-api`. This crate focuses on data types and EIP abstractions.

pub mod aggregator;
pub mod backoff;
pub mod body;
pub mod body_converter;
pub mod branch_concurrency;
pub mod cache;
pub mod circuit_breaker;
pub mod claim_check;
pub mod clock;
pub mod component_metadata;
pub mod component_metrics;
pub mod config_instruments;
pub mod data_format;
pub mod datasource;
pub mod declarative;
pub mod delayer;
pub mod dynamic_router;
pub mod endpoint_pipeline;
pub mod endpoint_uri;
pub mod error;
pub mod error_handler;
pub mod error_projection;
pub mod exchange;
pub mod exchange_lookup;
pub mod filter;
pub mod from_body;
pub mod function;
pub mod health;
pub mod host_capability;
pub mod http_error_mapping;

pub mod idempotent;
pub mod in_flight;
mod layer;
pub mod lifecycle;
pub mod load_balancer;
pub mod loop_eip;
pub mod message;
pub mod metrics;
pub mod multicast;
pub mod outcome_pipeline;
pub mod outcome_segment;
pub mod pipeline_outcome;
pub mod platform;
pub mod processor;
pub mod producer;
pub mod recipient_list;
pub mod redact;
pub mod resequencer;
pub mod reserved_suffix;
pub mod route_controller;
pub mod routing_slip;
pub mod runtime;
mod script_source;
pub mod security_policy;
pub mod span_kind;
pub mod splitter;
pub mod ssrf;
pub mod step_lifecycle;
pub mod stream_cache;
pub mod supervision;
pub mod template;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod throttler;
pub mod trace_attributes;
pub mod transaction;
pub mod unit_of_work;
pub mod user_metrics;
pub mod value;
pub mod xml_convert;

// Re-export core types at crate root for convenience.
pub use aggregator::{AggregationFn, AggregatorConfig, CompletionCondition};
pub use backoff::{BackoffConfig, BackoffState};
pub use body::{Body, BoxAsyncRead, StreamBody, StreamMetadata, body_type_name};
pub use body_converter::{BodyType, convert as convert_body};
pub use branch_concurrency::BranchConcurrency;
pub use cache::{CacheEntry, CacheRepository, CacheStats, ContentType};
pub use circuit_breaker::CircuitBreakerConfig;
pub use claim_check::ClaimCheckRepository;
pub use clock::{Elapsed, now, sleep, timeout, wall_now};
pub use component_metrics::ComponentMetrics;
pub use component_metrics::ComponentMetricsLevers;
pub use config_instruments::{
    ConfigInstrumentError, ConfigInstrumentKind, ConfigInstrumentSpec, ConfigLabelSpec,
    DeclaredInstrument, MAX_CONFIG_LABEL_VALUES, MAX_CONFIG_LABELS, MetricUnit,
};
pub use data_format::DataFormat;
pub use datasource::{
    DatasourceCatalog, DatasourceConfig, DatasourceHandle, PoolFactory, ResourceRef,
};
pub use declarative::{LanguageExpressionDef, ValueSourceDef};
pub use delayer::{DEFAULT_MAX_DELAY_MS, DelayConfig};
pub use dynamic_router::DynamicRouterConfig;
pub use endpoint_pipeline::{CAMEL_SLIP_ENDPOINT, EndpointPipelineConfig, EndpointResolver};
pub use endpoint_uri::EndpointUri;
pub use error::{
    BoxError, CIRCUIT_OPEN, CamelError, ConfigValidationError, ConversionDetail, EndpointUriError,
    ErrorPosition, ExpressionErrorClass, OpaqueErrorSource, RedactedJson,
};
pub use error_handler::{
    BoundaryKind, ErrorHandlerConfig, ExceptionDisposition, ExceptionPolicy,
    ExceptionPolicyBuilder, HEADER_REDELIVERED, HEADER_REDELIVERY_COUNTER,
    HEADER_REDELIVERY_MAX_COUNTER, PolicyId, RedeliveryPolicy, RetryOutcome, RetryableStep,
    StepDisposition,
};
pub use exchange::{
    CAMEL_STOP, DISPATCH_CANCEL_EXTENSION, DispatchCancellation, Exchange, ExchangePattern,
    ORIGINAL_CONTENT_TYPE_INHERITED_EXTENSION, ORIGINAL_MESSAGE_EXTENSION,
    OriginalContentTypeInherited, PROPERTY_HTTP_CONTENT_TYPE_INHERITED, is_camel_stop,
};
pub use exchange_lookup::{ExchangeLookupPath, LookupPathError, PathSegment};
pub use filter::{
    BoxBoolFuture, BoxValueFuture, FilterPredicate, PredicateSource, RecipientSource, TargetSource,
    ValueSource,
};
pub use from_body::FromBody;
pub use function::{
    ExchangePatch, FunctionDefinition, FunctionDiff, FunctionId, FunctionInvocationError,
    FunctionInvoker, FunctionInvokerSync, PatchBody,
};
pub use health::{AsyncHealthCheck, CheckResult, HealthReport, HealthSource, ServiceHealth};
pub use host_capability::{
    ClassifiedProcessor, HostCapability, HostCapabilityError, HostCapabilityViolation,
    HostRequirement, HostRequirements, Unavailability,
};
pub use http_error_mapping::{
    DEFAULT_BUSINESS_STATUS, HttpErrorMapping, HttpErrorMappingError, MAX_MAPPED_STATUS,
    MIN_MAPPED_STATUS, MappingTable, business_status, default_kind_status, is_mapped_status,
    validate_key, validate_status,
};
pub use idempotent::{
    ClaimOutcome, CommitOutcome, IdempotentRepository, ReleaseOutcome, ReservationToken,
    TakeOverOutcome, validate_reservation_ttl,
};
pub use in_flight::{InFlightClaim, InFlightGauge};
pub use layer::{CamelErrorAdapter, LayerFactory, ProcessorLayer, SegmentProcessor};
pub use lifecycle::{HealthStatus, Lifecycle, ServiceStatus};
pub use load_balancer::{LoadBalanceStrategy, LoadBalancerConfig};
pub use message::Message;
pub use metrics::{CompositeMetricsCollector, MetricsCollector, MetricsHandle, NoOpMetrics};
pub use multicast::{MulticastAggregationFn, MulticastConfig, MulticastStrategy};
pub use outcome_pipeline::OutcomePipeline;
pub use outcome_segment::OutcomeSegment;
pub use pipeline_outcome::PipelineOutcome;
pub use platform::{
    LeadershipEvent, LeadershipHandle, LeadershipService, NoopLeadershipService,
    NoopPlatformService, NoopReadinessGate, PlatformError, PlatformIdentity, PlatformService,
    ReadinessGate,
};
pub use processor::{
    BoxProcessor, BoxProcessorExt, IdentityProcessor, OpaqueProcessor, Processor, ProcessorFn,
    SyncBoxProcessor,
};
pub use producer::ProducerContext;
pub use resequencer::{
    BatchCompletion, CapacityPolicy, GapPolicy, ResequenceMode, ResequencePolicyConfig,
};
pub use route_controller::{RouteAction, RouteController, RouteStatus};
pub use routing_slip::RoutingSlipConfig;
pub use runtime::{
    CANONICAL_CONTRACT_DECLARATIVE_ONLY_STEPS, CANONICAL_CONTRACT_EXCLUDED_DECLARATIVE_STEPS,
    CANONICAL_CONTRACT_NAME, CANONICAL_CONTRACT_RUST_ONLY_STEPS,
    CANONICAL_CONTRACT_SUPPORTED_STEPS, CANONICAL_CONTRACT_VERSION, CanonicalConcurrencySpec,
    CanonicalFieldLoss, CanonicalLossReport, CanonicalRouteSpec, RuntimeCommand, RuntimeCommandBus,
    RuntimeCommandResult, RuntimeEvent, RuntimeHandle, RuntimeQuery, RuntimeQueryBus,
    RuntimeQueryResult, canonical_contract_rejection_reason, canonical_contract_supports_step,
};
pub use script_source::{infer_script_language, read_script_source};
pub use security_policy::{
    AccessMode, AudienceBinding, AuthContext, AuthPrincipal, AuthorizationDecision,
    PRINCIPAL_AUDIENCE_KEY, PRINCIPAL_CLAIMS_KEY, PRINCIPAL_ISSUER_KEY, PRINCIPAL_KEY,
    PRINCIPAL_ROLES_KEY, PRINCIPAL_SCOPES_KEY, PRINCIPAL_SUBJECT_KEY, Principal, RouteSecurityPlan,
    SecurityPolicy, SecurityPolicyConfig, TransportId, store_principal_properties,
};
pub use span_kind::SpanKindHint;
pub use splitter::{
    AggregationStrategy, SplitExpression, SplitSource, SplitterConfig, StreamSplitConfig,
    StreamSplitFormat, StreamingSplitExpression, fragment_exchange, split_body,
    split_body_json_array, split_body_lines, streaming_split_type_error,
};
pub use ssrf::{SsrfPolicy, is_ssrf_blocked_ip};
pub use step_lifecycle::{StepLifecycle, StepShutdownReason};
pub use supervision::SupervisionConfig;
pub use throttler::{ThrottleStrategy, ThrottlerConfig};
pub use trace_attributes::{
    MAX_TRACE_ATTRIBUTE_KEY_LEN, MAX_TRACE_ATTRIBUTE_VALUE_LEN, MAX_TRACE_ATTRIBUTES,
    TraceAttributeError, TraceAttributeValue, is_reserved_trace_attribute_key,
    is_valid_trace_attribute_key, validate_trace_attributes,
};
pub use transaction::{
    TransactionError, TransactionManager, TransactionOutcome, TransactionSession, TransactionState,
};
pub use unit_of_work::UnitOfWorkConfig;
pub use user_metrics::{
    CounterSpec, HistogramSpec, HistogramValueSpec, LabelExpr, MAX_HISTOGRAM_BUCKETS,
    MetricInstrument, MetricProcessor, MetricStepError, MetricStepSpec, OpenLabel, ProjectedLabel,
};
pub use value::{Headers, Value, cmp_values, value_type_name};

// Template types
pub use template::{
    RouteTemplateSpec, TemplateError, TemplateInstanceRecord, TemplateParameterSpec,
    TemplatedRouteSpec,
};
