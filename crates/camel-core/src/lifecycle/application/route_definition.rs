// lifecycle/application/route_definition.rs
// Route definition and builder-step types. Route (compiled artifact) lives in adapters.

use std::collections::BTreeMap;
use std::sync::Arc;

use camel_api::HostRequirements;
use camel_api::UnitOfWorkConfig;
use camel_api::circuit_breaker::CircuitBreakerConfig;
use camel_api::error_handler::ErrorHandlerConfig;
use camel_api::loop_eip::LoopConfig;
use camel_api::security_policy::SecurityPolicyConfig;
use camel_api::{
    AggregatorConfig, FilterPredicate, LayerFactory, MulticastConfig, OpaqueProcessor,
    ResequencePolicyConfig, SpanKindHint, SplitterConfig,
};
use camel_auth::TokenAuthenticator;
use camel_component_api::ConcurrencyModel;

/// An unresolved when-clause: predicate + nested steps for the sub-pipeline.
#[derive(Clone)]
pub struct WhenStep {
    pub predicate: FilterPredicate,
    pub steps: Vec<BuilderStep>,
}

impl std::fmt::Debug for WhenStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WhenStep")
            .field("predicate", &self.predicate)
            .field("steps", &self.steps)
            .finish()
    }
}

pub use camel_api::declarative::{LanguageExpressionDef, ValueSourceDef};

/// Declarative `when` clause resolved later by the runtime.
#[derive(Debug, Clone)]
pub struct DeclarativeWhenStep {
    pub predicate: LanguageExpressionDef,
    pub steps: Vec<BuilderStep>,
}

/// Builder struct for a single `doCatch` clause in the declarative pipeline.
#[derive(Debug, Clone)]
pub struct DoTryCatchClauseBuilder {
    pub exception: Option<Vec<String>>,
    pub when: Option<LanguageExpressionDef>,
    /// Match a `CamelError::Business` whose `code` equals this value.
    pub code: Option<String>,
    /// Match a `CamelError::Business` whose `kind` equals this value.
    pub business_kind: Option<String>,
    pub on_when: Option<LanguageExpressionDef>,
    pub disposition: camel_api::error_handler::ExceptionDisposition,
    pub steps: Vec<BuilderStep>,
}

/// Builder struct for the `doFinally` block in the declarative pipeline.
#[derive(Debug, Clone)]
pub struct DoTryFinallyBuilder {
    pub on_when: Option<LanguageExpressionDef>,
    pub steps: Vec<BuilderStep>,
}

/// A single `doCatch` clause in the programmatic (builder) pipeline.
#[derive(Clone)]
pub struct DoTryCatchClause {
    pub matcher: camel_processor::CatchMatcher,
    pub on_when: Option<camel_api::PredicateSource>,
    pub disposition: camel_api::error_handler::ExceptionDisposition,
    pub steps: Vec<BuilderStep>,
}

impl std::fmt::Debug for DoTryCatchClause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DoTryCatchClause")
            .field("matcher", &"<compiled>")
            .field("on_when", &self.on_when.is_some())
            .field("disposition", &self.disposition)
            .field("steps", &self.steps)
            .finish()
    }
}

/// The `doFinally` block in the programmatic (builder) pipeline.
#[derive(Clone)]
pub struct DoTryFinallyClause {
    pub on_when: Option<camel_api::PredicateSource>,
    pub steps: Vec<BuilderStep>,
}

impl std::fmt::Debug for DoTryFinallyClause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DoTryFinallyClause")
            .field("on_when", &self.on_when.is_some())
            .field("steps", &self.steps)
            .finish()
    }
}

/// Opaque wrapper for a programmatic streaming-split expression.
///
/// `camel_api::StreamingSplitExpression` is a bare `Arc<dyn Fn …>` and has no
/// `Debug` implementation; wrapping it keeps `BuilderStep`'s derived `Debug`
/// while rendering the closure as opaque, mirroring `OpaqueProcessor`.
#[derive(Clone)]
pub struct StreamSplitExpression(pub camel_api::StreamingSplitExpression);

impl std::fmt::Debug for StreamSplitExpression {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StreamingSplitExpression(...)")
    }
}

impl From<camel_api::StreamingSplitExpression> for StreamSplitExpression {
    fn from(expression: camel_api::StreamingSplitExpression) -> Self {
        Self(expression)
    }
}

/// A step in an unresolved route definition.
#[derive(Debug, Clone)]
pub enum BuilderStep {
    /// A pre-built Tower processor service.
    Processor(OpaqueProcessor),
    /// A pre-built processor with declared requirements.
    ///
    /// The classified sibling of [`Self::Processor`]: built-in lowerings that
    /// build a processor from literal inputs (log with a literal message,
    /// content negotiation, `stream_cache`, `convert_body_to`) classify at the
    /// point they construct it, so every authoring entry point (YAML, JSON,
    /// canonical routes, the Rust builder) yields the same classification for
    /// the same step. [`Self::Processor`] keeps meaning "unknown": its needs
    /// were never stated.
    ///
    /// `marshal`/`unmarshal` stay [`Self::Processor`] even when their input is
    /// literal: data formats load descriptors through code the lowering cannot
    /// see into, so they are never vouched pure (SPEC R3/R6). `set_body`,
    /// `set_header` and `throw` stay declarative carriers
    /// ([`Self::DeclarativeSetBody`] and siblings) whose literal values need
    /// nothing when the walk visits them.
    Classified(camel_api::ClassifiedProcessor),
    /// A destination URI — resolved at start time by CamelContext.
    To(String),
    /// A stop step that halts processing immediately.
    Stop,
    /// A static log step.
    Log {
        level: camel_processor::LogLevel,
        message: String,
    },
    /// Declarative set_header (literal or language-based value), resolved at route-add time.
    DeclarativeSetHeader {
        key: String,
        value: ValueSourceDef,
    },
    /// Declarative set_header_if_absent (internal-only), resolved at route-add time.
    DeclarativeSetHeaderIfAbsent {
        key: String,
        value: ValueSourceDef,
    },
    /// Declarative throw: raises `CamelError::Business` at route-add time.
    /// `message` and the string leaves of `data` are evaluated per exchange.
    DeclarativeThrow {
        /// Stable machine-readable business code (required, non-blank).
        code: String,
        /// Optional business kind; `None` means `failed`.
        kind: Option<String>,
        /// Optional message template; defaults to the `code` value.
        message: Option<ValueSourceDef>,
        /// Optional diagnostics object; its string leaves are templates.
        data: Option<serde_json::Value>,
    },
    /// Declarative remove_header, resolved at route-add time.
    DeclarativeRemoveHeader {
        key: String,
    },
    DeclarativeSetProperty {
        key: String,
        value_source: ValueSourceDef,
    },
    /// Declarative set_body (literal or language-based value), resolved at route-add time.
    DeclarativeSetBody {
        value: ValueSourceDef,
    },
    /// Declarative filter using a language predicate, resolved at route-add time.
    DeclarativeFilter {
        predicate: LanguageExpressionDef,
        steps: Vec<BuilderStep>,
    },
    /// Declarative choice/when/otherwise using language predicates, resolved at route-add time.
    DeclarativeChoice {
        whens: Vec<DeclarativeWhenStep>,
        otherwise: Option<Vec<BuilderStep>>,
    },
    /// Declarative script step. The language must support mutating expressions,
    /// and the step writes the Exchange back.
    DeclarativeScript {
        expression: LanguageExpressionDef,
    },
    DeclarativeFunction {
        definition: camel_api::FunctionDefinition,
    },
    /// Declarative split using a language expression, resolved at route-add time.
    DeclarativeSplit {
        expression: LanguageExpressionDef,
        aggregation: camel_api::splitter::AggregationStrategy,
        parallel: bool,
        parallel_limit: Option<usize>,
        /// Threshold above which split fragments start new traces (None =
        /// `DEFAULT_TRACE_ITEM_THRESHOLD` applies at compile time).
        trace_item_threshold: Option<usize>,
        stop_on_exception: bool,
        steps: Vec<BuilderStep>,
    },
    /// Declarative stream split using a streaming split expression, resolved at route-add time.
    DeclarativeStreamSplit {
        stream_config: camel_api::StreamSplitConfig,
        aggregation: camel_api::splitter::AggregationStrategy,
        stop_on_exception: bool,
        steps: Vec<BuilderStep>,
    },
    /// Programmatic stream split: the caller supplies the fragment expression directly
    /// (e.g. built from `camel_processor::stream_codec` or `zip_splitter`). The expression
    /// encapsulates the stream configuration; the compiled segment applies the same
    /// aggregation and stop-on-exception semantics as the declarative form.
    StreamSplit {
        expression: StreamSplitExpression,
        aggregation: camel_api::splitter::AggregationStrategy,
        stop_on_exception: bool,
        steps: Vec<BuilderStep>,
    },
    DeclarativeDynamicRouter {
        expression: LanguageExpressionDef,
        uri_delimiter: String,
        cache_size: i32,
        ignore_invalid_endpoints: bool,
        max_iterations: usize,
    },
    DeclarativeRoutingSlip {
        expression: LanguageExpressionDef,
        uri_delimiter: String,
        cache_size: i32,
        ignore_invalid_endpoints: bool,
        max_hops: usize,
    },
    /// A Splitter sub-pipeline: config + nested steps to execute per fragment.
    Split {
        config: SplitterConfig,
        steps: Vec<BuilderStep>,
    },
    /// An Aggregator step: collects exchanges by correlation key, emits when complete.
    Aggregate {
        config: AggregatorConfig,
    },
    /// A Filter sub-pipeline: predicate + nested steps executed only when predicate is true.
    Filter {
        predicate: FilterPredicate,
        steps: Vec<BuilderStep>,
    },
    /// A Choice step: evaluates when-clauses in order, routes to the first match.
    /// If no when matches, the optional otherwise branch is used.
    Choice {
        whens: Vec<WhenStep>,
        otherwise: Option<Vec<BuilderStep>>,
    },
    /// A WireTap step: sends a clone of the exchange to a tap endpoint (fire-and-forget).
    WireTap {
        uri: String,
    },
    /// A Multicast step: sends the same exchange to multiple destinations.
    Multicast {
        steps: Vec<BuilderStep>,
        config: MulticastConfig,
    },
    /// Declarative log step with a language-evaluated message, resolved at route-add time.
    DeclarativeLog {
        level: camel_processor::LogLevel,
        message: ValueSourceDef,
    },
    /// Bean invocation step — resolved at route-add time.
    Bean {
        name: String,
        method: String,
    },
    /// Script step: executes a script that can mutate the exchange.
    /// The script has access to `headers`, `properties`, and `body`.
    Script {
        language: String,
        script: String,
    },
    /// Throttle step: rate limiting with configurable behavior when limit exceeded.
    Throttle {
        config: camel_api::ThrottlerConfig,
        steps: Vec<BuilderStep>,
    },
    /// LoadBalance step: distributes exchanges across multiple endpoints using a strategy.
    LoadBalance {
        config: camel_api::LoadBalancerConfig,
        steps: Vec<BuilderStep>,
    },
    /// DynamicRouter step: routes exchanges dynamically based on expression evaluation.
    DynamicRouter {
        config: camel_api::DynamicRouterConfig,
    },
    RoutingSlip {
        config: camel_api::RoutingSlipConfig,
    },
    RecipientList {
        config: camel_api::recipient_list::RecipientListConfig,
    },
    DeclarativeRecipientList {
        expression: LanguageExpressionDef,
        delimiter: String,
        parallel: bool,
        parallel_limit: Option<usize>,
        stop_on_exception: bool,
        aggregation: String,
    },
    Delay {
        config: camel_api::DelayConfig,
    },
    /// Runtime loop with closure-based predicate (programmatic DSL).
    Loop {
        config: LoopConfig,
        steps: Vec<BuilderStep>,
    },
    /// Declarative loop with optional language-based while predicate (YAML DSL).
    DeclarativeLoop {
        count: Option<usize>,
        while_predicate: Option<LanguageExpressionDef>,
        steps: Vec<BuilderStep>,
        max_iterations: Option<usize>,
    },
    /// EIP-7 enrich: synchronous content enrichment via a resolved producer.
    Enrich {
        uri: String,
        strategy: Option<String>,
        timeout_ms: Option<u64>,
    },
    /// EIP-7 pollEnrich: blocking poll of a PollingConsumer with timeout.
    PollEnrich {
        uri: String,
        strategy: Option<String>,
        timeout_ms: Option<u64>,
    },
    /// Validate step: evaluates a language expression as predicate.
    /// Exchange passes if predicate returns true; else CamelError::ValidationError.
    Validate {
        predicate: LanguageExpressionDef,
    },
    /// Claim Check step (EIP). Transforms the exchange body to/from a
    /// `ClaimCheckRepository` by key. Process-mode, no child pipeline.
    /// `filter` enables selective merge-back of body/headers during checkout.
    ClaimCheck {
        repository: String,
        operation: String,
        key: LanguageExpressionDef,
        filter: Option<String>,
    },
    /// Sampling step (EIP). Passes 1 of every N exchanges (counter-based,
    /// deterministic). Non-sampled exchanges get CamelStop=true (drop semantics).
    /// Process-mode, stateless. No StepLifecycle — counter is route-scoped.
    Sampling {
        period: usize,
    },
    /// Sort step (EIP). Orders a body array by extracting a sort key
    /// from each element via a language expression. Process-mode, stateless.
    Sort {
        expression: LanguageExpressionDef,
        reverse: bool,
    },
    /// Idempotent Consumer step (EIP). Wraps a child sub-pipeline that runs
    /// only when the message-id is NOT present in the named repository.
    /// Compiled to a `IdempotentConsumerSegment` (OutcomePipeline, segment-mode).
    IdempotentConsumer {
        repository: String,
        expression: LanguageExpressionDef,
        steps: Vec<BuilderStep>,
        eager: bool,
        remove_on_failure: bool,
        /// Missing-key policy (`fail` default, or `process`); see ADR-0099.
        on_missing_key: camel_processor::OnMissingKey,
        /// Optional namespace prefix composed as `{namespace}:{key}` before
        /// every repository operation; validated at DSL compile and re-checked
        /// by the segment constructor (bd rc-xmqo2).
        namespace: Option<String>,
        /// Reservation TTL for the eager claim/commit lifecycle (ADR-0105), as
        /// a humantime duration string (`"30s"`, `"5m"`). Absent → 300 s. The
        /// step compiler validates it via `camel_processor::parse_reservation_ttl`;
        /// compile-time rejection is the load-time validation.
        reservation_ttl: Option<String>,
    },
    /// Cache step (EIP). Wraps a child sub-pipeline that runs only on cache
    /// miss; on hit the stored body is reconstructed and the child is skipped.
    /// Compiled to a `CacheService` (OutcomePipeline, segment-mode).
    Cache {
        repository: Option<String>,
        key: LanguageExpressionDef,
        ttl: Option<String>,
        max_entry_bytes: Option<usize>,
        /// Coalesce concurrent misses on the same key into one `on_miss` run.
        coalesce_misses: bool,
        on_miss: Vec<BuilderStep>,
    },
    /// Cache Invalidate step (EIP). Removes a single cache entry by exact key
    /// (`key`) or every entry under a namespace prefix (`key_prefix`) — exactly
    /// one of the two. Compiled to a `CacheInvalidateService` (OutcomePipeline,
    /// segment-mode).
    CacheInvalidate {
        repository: Option<String>,
        key: Option<LanguageExpressionDef>,
        key_prefix: Option<LanguageExpressionDef>,
    },
    /// Cache Clear step (EIP). Removes all entries from the repository.
    /// Compiled to a `CacheClearService` (OutcomePipeline, segment-mode).
    CacheClear {
        repository: Option<String>,
    },
    /// Cache Stats step (EIP). Emits the repository stats as a JSON body.
    /// Compiled to a `CacheStatsService` (OutcomePipeline, segment-mode).
    CacheStats {
        repository: Option<String>,
    },
    /// Cache Peek Stale step (EIP). Serves a stale (post-expiry) cache entry.
    /// Compiled to a `CachePeekStaleService` (OutcomePipeline, segment-mode).
    CachePeekStale {
        repository: Option<String>,
        key: LanguageExpressionDef,
        on_miss: camel_processor::PeekStaleMissPolicy,
    },
    /// Declarative doTry/doCatch/doFinally, resolved at route-add time.
    DeclarativeDoTry {
        try_steps: Vec<BuilderStep>,
        catch: Vec<DoTryCatchClauseBuilder>,
        finally: Option<DoTryFinallyBuilder>,
    },
    /// Programmatic doTry/doCatch/doFinally EIP, compiled to a `DoTrySegment`
    /// (outcome-aware).
    DoTry {
        try_steps: Vec<BuilderStep>,
        catches: Vec<DoTryCatchClause>,
        finally: Option<DoTryFinallyClause>,
    },
    /// Resequencer EIP: resequences exchanges by sequence number.
    /// Must be a top-level step (not nested inside structural EIPs).
    Resequence {
        policy_config: ResequencePolicyConfig,
    },
    /// A `to(uri)` send wrapped in a Tower middleware layer. The layer wraps
    /// the resolved producer at route-add time; the step is still a send, so
    /// span and latency metadata mirror `To`.
    LayeredTo {
        /// Authored destination URI — resolved like `To` at route-add time,
        /// then wrapped with `factory`.
        uri: String,
        /// Type-erased tower layer applied around the resolved producer.
        factory: LayerFactory,
    },
    /// A middleware layer wrapping a nested sub-pipeline (`layered`).
    Layered {
        /// Type-erased tower layer applied around the compiled section.
        factory: LayerFactory,
        /// Section steps compiled into one outcome-aware segment, wrapped
        /// with `factory`.
        steps: Vec<BuilderStep>,
    },
    /// A transacted route block: the nested steps run inside one
    /// block-owned transaction on `datasource`.
    ///
    /// Both DSL load fan-ins build this variant today (sqltrans-exec step 3):
    /// the declarative and canonical lowering arms emit it after the ONE load
    /// walk (`crate::transacted_walk`) passes the block, so the variant
    /// carries a walk-checked subtree. The executor slice (bd rc-ggo3d)
    /// compiles it to a running segment on both lowering paths; the
    /// `JoinSessionMissing` compile backstop is gone, and a joined step
    /// outside a block still fails closed with that error.
    Transacted {
        /// Datasource name, resolved against the
        /// [`crate::TransactionManagerRegistry`] at load time.
        datasource: String,
        /// Block body, compiled as one transacted section.
        steps: Vec<BuilderStep>,
    },
    /// A user-defined metric step: the validated instrument declarations
    /// emitted per exchange through the route's late-bound
    /// `MetricsCollector` (see `openspec/changes/dsl-metric-step`).
    ///
    /// The collector cannot be captured at DSL compile time (routes compile
    /// before a context exists), so the variant carries only the validated
    /// instrument; the compiler arm in `step_compilers/core.rs` builds the
    /// `MetricProcessor` with `ctx.rt.metrics()`.
    Metric {
        /// The validated counter/histogram declarations.
        instrument: camel_api::user_metrics::MetricInstrument,
    },
}

impl BuilderStep {
    /// Stable span name for this step (span-name-enrichment, task 1.2).
    ///
    /// `To` and its middleware-wrapped twin `LayeredTo` yield `to:{scheme}`
    /// where scheme is the AUTHORED URI before the first `:` — a pure string
    /// split, no endpoint resolution, so a `SkipTo` interception never
    /// rewrites the label. EIP variants yield their
    /// kebab-case EIP name; declarative twins share the label of their
    /// programmatic sibling (`DeclarativeSplit` and `Split` are both
    /// `"split"`). Genuinely anonymous variants (opaque processors, the Stop
    /// marker) yield `None` — spans fall back to the positional
    /// `step-{index}` name.
    ///
    /// The match is exhaustive by design (no catch-all) so a future variant
    /// forces a label decision here.
    pub(crate) fn span_label(&self) -> Option<String> {
        match self {
            // Anonymous.
            Self::Processor(_) | Self::Classified(_) | Self::Stop => None,

            Self::To(uri) => uri.contains(':').then(|| {
                let scheme = uri.split(':').next().unwrap_or_default();
                format!("to:{scheme}")
            }),

            // A layered send is still a send: same authored-scheme label.
            Self::LayeredTo { uri, .. } => uri.contains(':').then(|| {
                let scheme = uri.split(':').next().unwrap_or_default();
                format!("to:{scheme}")
            }),

            Self::Log { .. } | Self::DeclarativeLog { .. } => Some("log".into()),

            Self::DeclarativeSetHeader { .. } => Some("set-header".into()),
            Self::DeclarativeSetHeaderIfAbsent { .. } => Some("set-header-if-absent".into()),
            Self::DeclarativeThrow { .. } => Some("throw".into()),
            Self::DeclarativeRemoveHeader { .. } => Some("remove-header".into()),
            Self::DeclarativeSetProperty { .. } => Some("set-property".into()),
            Self::DeclarativeSetBody { .. } => Some("set-body".into()),

            Self::DeclarativeFilter { .. } | Self::Filter { .. } => Some("filter".into()),
            Self::DeclarativeChoice { .. } | Self::Choice { .. } => Some("choice".into()),
            Self::DeclarativeScript { .. } | Self::Script { .. } => Some("script".into()),
            Self::DeclarativeFunction { .. } => Some("function".into()),

            Self::DeclarativeSplit { .. }
            | Self::DeclarativeStreamSplit { .. }
            | Self::StreamSplit { .. }
            | Self::Split { .. } => Some("split".into()),

            Self::DeclarativeDynamicRouter { .. } | Self::DynamicRouter { .. } => {
                Some("dynamic-router".into())
            }
            Self::DeclarativeRoutingSlip { .. } | Self::RoutingSlip { .. } => {
                Some("routing-slip".into())
            }
            Self::DeclarativeRecipientList { .. } | Self::RecipientList { .. } => {
                Some("recipient-list".into())
            }

            Self::Aggregate { .. } => Some("aggregate".into()),
            Self::WireTap { .. } => Some("wire-tap".into()),
            Self::Multicast { .. } => Some("multicast".into()),
            Self::Bean { .. } => Some("bean".into()),
            Self::Throttle { .. } => Some("throttle".into()),
            Self::LoadBalance { .. } => Some("load-balance".into()),
            Self::Delay { .. } => Some("delay".into()),
            Self::Loop { .. } | Self::DeclarativeLoop { .. } => Some("loop".into()),
            Self::Enrich { .. } => Some("enrich".into()),
            Self::PollEnrich { .. } => Some("poll-enrich".into()),
            Self::Validate { .. } => Some("validate".into()),
            Self::ClaimCheck { .. } => Some("claim-check".into()),
            Self::Sampling { .. } => Some("sampling".into()),
            Self::Sort { .. } => Some("sort".into()),
            Self::IdempotentConsumer { .. } => Some("idempotent-consumer".into()),
            Self::Cache { .. } => Some("cache".into()),
            Self::CacheInvalidate { .. } => Some("cache-invalidate".into()),
            Self::CacheClear { .. } => Some("cache-clear".into()),
            Self::CacheStats { .. } => Some("cache-stats".into()),
            Self::CachePeekStale { .. } => Some("cache-peek-stale".into()),
            Self::DeclarativeDoTry { .. } | Self::DoTry { .. } => Some("do-try".into()),
            Self::Resequence { .. } => Some("resequence".into()),
            Self::Layered { .. } => Some("layered".into()),
            Self::Transacted { .. } => Some("transacted".into()),
            Self::Metric { .. } => Some("metric".into()),
        }
    }

    /// Declared send URI retained on the compiled step for step-latency
    /// attribution (steplatency task 1.1). Only `To` and `LayeredTo` carry
    /// one: the RAW AUTHORED URI, extracted as a pure string copy with no
    /// endpoint
    /// resolution, so a `SkipTo` interception never rewrites it — the
    /// compiled step keeps the URI the route author wrote, not the
    /// intercept target. Stored as shared immutable text (`Arc<str>`).
    /// Every other variant yields `None`.
    ///
    /// The match is exhaustive by design (no catch-all) so a future
    /// variant forces a declared-URI decision here.
    pub(crate) fn to_uri_metadata(&self) -> Option<Arc<str>> {
        match self {
            Self::To(uri) => Some(Arc::from(uri.as_str())),
            Self::LayeredTo { uri, .. } => Some(Arc::from(uri.as_str())),

            // rc-4mz7: every remaining variant is named explicitly — no
            // wildcard. A new BuilderStep variant fails to compile until it
            // is classified here.
            Self::Processor(..)
            | Self::Classified(..)
            | Self::Stop
            | Self::Log { .. }
            | Self::DeclarativeSetHeader { .. }
            | Self::DeclarativeSetHeaderIfAbsent { .. }
            | Self::DeclarativeThrow { .. }
            | Self::DeclarativeRemoveHeader { .. }
            | Self::DeclarativeSetProperty { .. }
            | Self::DeclarativeSetBody { .. }
            | Self::DeclarativeFilter { .. }
            | Self::DeclarativeChoice { .. }
            | Self::DeclarativeScript { .. }
            | Self::DeclarativeFunction { .. }
            | Self::DeclarativeSplit { .. }
            | Self::DeclarativeStreamSplit { .. }
            | Self::StreamSplit { .. }
            | Self::DeclarativeDynamicRouter { .. }
            | Self::DeclarativeRoutingSlip { .. }
            | Self::Split { .. }
            | Self::Aggregate { .. }
            | Self::Filter { .. }
            | Self::Choice { .. }
            | Self::Multicast { .. }
            | Self::DeclarativeLog { .. }
            | Self::Bean { .. }
            | Self::Script { .. }
            | Self::Throttle { .. }
            | Self::LoadBalance { .. }
            | Self::DynamicRouter { .. }
            | Self::RoutingSlip { .. }
            | Self::RecipientList { .. }
            | Self::DeclarativeRecipientList { .. }
            | Self::Delay { .. }
            | Self::Loop { .. }
            | Self::DeclarativeLoop { .. }
            | Self::Enrich { .. }
            | Self::PollEnrich { .. }
            | Self::WireTap { .. }
            | Self::Validate { .. }
            | Self::ClaimCheck { .. }
            | Self::Sampling { .. }
            | Self::Sort { .. }
            | Self::IdempotentConsumer { .. }
            | Self::Cache { .. }
            | Self::CacheInvalidate { .. }
            | Self::CacheClear { .. }
            | Self::CacheStats { .. }
            | Self::CachePeekStale { .. }
            | Self::DeclarativeDoTry { .. }
            | Self::DoTry { .. }
            | Self::Layered { .. }
            | Self::Resequence { .. }
            | Self::Transacted { .. }
            | Self::Metric { .. } => None,
        }
    }

    /// Span kind hint for this step's step span (span-kind-hint, task 1.2).
    ///
    /// Endpoint-bearing variants (`To`, `LayeredTo`, `Enrich`, `PollEnrich`,
    /// `WireTap`) classify the AUTHORED URI scheme — the text before the
    /// first `:`,
    /// compared with `eq_ignore_ascii_case`, no endpoint resolution — so a
    /// `SkipTo` interception never rewrites the kind. Messaging broker
    /// schemes map to `Producer` (async, one-way send) and synchronous
    /// outbound protocols to `Client`; every other scheme and scheme-less
    /// URIs stay `Internal` route processing.
    ///
    /// Every non-endpoint variant is internal route processing. The match is
    /// exhaustive by design (no `_` wildcard): adding a `BuilderStep` variant
    /// without an explicit span-kind decision here is a compile error
    /// (rc-4mz7). `BuilderStep` is defined in this crate and carries no
    /// `#[non_exhaustive]`, so same-crate exhaustiveness holds.
    pub(crate) fn span_kind_hint(&self) -> SpanKindHint {
        match self {
            // A layered send classifies exactly like `To`: authored scheme only.
            Self::To(uri)
            | Self::LayeredTo { uri, .. }
            | Self::Enrich { uri, .. }
            | Self::PollEnrich { uri, .. }
            | Self::WireTap { uri, .. } => uri_span_kind(uri),

            // rc-4mz7: every remaining variant is named explicitly — no
            // wildcard. A new BuilderStep variant fails to compile until it
            // is classified here.
            Self::Processor(..)
            | Self::Classified(..)
            | Self::Stop
            | Self::Log { .. }
            | Self::DeclarativeSetHeader { .. }
            | Self::DeclarativeSetHeaderIfAbsent { .. }
            | Self::DeclarativeThrow { .. }
            | Self::DeclarativeRemoveHeader { .. }
            | Self::DeclarativeSetProperty { .. }
            | Self::DeclarativeSetBody { .. }
            | Self::DeclarativeFilter { .. }
            | Self::DeclarativeChoice { .. }
            | Self::DeclarativeScript { .. }
            | Self::DeclarativeFunction { .. }
            | Self::DeclarativeSplit { .. }
            | Self::DeclarativeStreamSplit { .. }
            | Self::StreamSplit { .. }
            | Self::DeclarativeDynamicRouter { .. }
            | Self::DeclarativeRoutingSlip { .. }
            | Self::Split { .. }
            | Self::Aggregate { .. }
            | Self::Filter { .. }
            | Self::Choice { .. }
            | Self::Multicast { .. }
            | Self::DeclarativeLog { .. }
            | Self::Bean { .. }
            | Self::Script { .. }
            | Self::Throttle { .. }
            | Self::LoadBalance { .. }
            | Self::DynamicRouter { .. }
            | Self::RoutingSlip { .. }
            | Self::RecipientList { .. }
            | Self::DeclarativeRecipientList { .. }
            | Self::Delay { .. }
            | Self::Loop { .. }
            | Self::DeclarativeLoop { .. }
            | Self::Validate { .. }
            | Self::ClaimCheck { .. }
            | Self::Sampling { .. }
            | Self::Sort { .. }
            | Self::IdempotentConsumer { .. }
            | Self::Cache { .. }
            | Self::CacheInvalidate { .. }
            | Self::CacheClear { .. }
            | Self::CacheStats { .. }
            | Self::CachePeekStale { .. }
            | Self::DeclarativeDoTry { .. }
            | Self::DoTry { .. }
            | Self::Layered { .. }
            | Self::Resequence { .. }
            | Self::Transacted { .. }
            | Self::Metric { .. } => SpanKindHint::Internal,
        }
    }
}

/// Broker-style destinations: an async, fire-and-forget send.
///
/// Shared by [`uri_span_kind`] and [`is_async_producer_scheme`]. `seda` is
/// deliberately absent: an in-process queue handoff is checked by its own
/// dedicated rule (it is not an external broker send).
const PRODUCER_SCHEMES: [&str; 5] = ["kafka", "jms", "activemq", "artemis", "mqtt"];

/// Classify an AUTHORED endpoint URI by its scheme — the text before the
/// first `:`, compared with `eq_ignore_ascii_case`, no endpoint resolution.
///
/// Messaging broker schemes map to `Producer` (async, one-way send) and
/// synchronous outbound protocols to `Client`; every other scheme and
/// scheme-less URIs stay `Internal` — the kind is never guessed.
fn uri_span_kind(uri: &str) -> SpanKindHint {
    /// Synchronous outbound request/response protocols.
    const CLIENT_SCHEMES: [&str; 12] = [
        "http",
        "https",
        "grpc",
        "grpcs",
        "ws",
        "redis",
        "opensearch",
        "sql",
        "surrealdb",
        "cxf",
        "llm",
        "mcp",
    ];

    let scheme = uri.split(':').next().unwrap_or_default();
    if is_async_producer_scheme(scheme) {
        SpanKindHint::Producer
    } else if CLIENT_SCHEMES
        .iter()
        .any(|s| s.eq_ignore_ascii_case(scheme))
    {
        SpanKindHint::Client
    } else {
        SpanKindHint::Internal
    }
}

/// Whether `scheme` is an async (fire-and-forget) producer scheme.
///
/// Wraps the span-kind producer table so `camel-dsl` can ask the same question
/// camel-core asks when it classifies an authored send URI. The comparison is
/// case-insensitive, mirroring `uri_span_kind`.
///
/// `seda` is deliberately NOT in the table — in-process queue handoffs get
/// their own dedicated check in transacted-block validation (Task 4.1). Do not
/// route `seda` through this function.
pub fn is_async_producer_scheme(scheme: &str) -> bool {
    PRODUCER_SCHEMES
        .iter()
        .any(|s| s.eq_ignore_ascii_case(scheme))
}

/// An unresolved route definition. "to" URIs have not been resolved to producers yet.
pub struct RouteDefinition {
    pub(crate) from_uri: String,
    pub(crate) steps: Vec<BuilderStep>,
    /// Optional per-route error handler config. Takes precedence over the global one.
    pub(crate) error_handler: Option<ErrorHandlerConfig>,
    /// Optional circuit breaker config. Applied between error handler and step pipeline.
    pub(crate) circuit_breaker: Option<CircuitBreakerConfig>,
    /// Circuit breaker fallback sub-pipeline, as UNRESOLVED steps.
    ///
    /// Sibling of [`RouteDefinition::circuit_breaker`]: the DSL layers thread
    /// `Vec<BuilderStep>` here (same rule as `cache_peek_stale.on_miss`) and
    /// camel-core compiles it via the `StepCompilerRegistry` when the route is
    /// compiled. The resolved `CircuitBreakerConfig.fallback` (`BoxProcessor`)
    /// stays `None` until that compile — the DSL never constructs processors.
    pub(crate) circuit_breaker_fallback: Vec<BuilderStep>,
    pub(crate) security_policy: Option<SecurityPolicyConfig>,
    /// Optional token authenticator for validating JWT/OAuth tokens.
    pub(crate) security_authenticator: Option<Arc<dyn TokenAuthenticator>>,
    /// Named authentication providers for this route, injected into the
    /// consumer `SecurityContext` so Phase-2 transports can resolve them.
    pub(crate) provider_registry: Option<Arc<camel_auth::ProviderRegistry>>,
    /// Declared provider name for plan compilation (`security_policy.provider`
    /// in the DSL). Resolved against the provider registry at staging time;
    /// a missing name fails compilation instead of downgrading to `Public`.
    pub(crate) security_provider: Option<String>,
    /// Route-level audience override for plan compilation. When present the
    /// compiled `RouteSecurityPlan.audience_binding` uses these audiences
    /// (issuers still come from the provider); when absent the resolved
    /// provider's binding is copied verbatim.
    pub(crate) security_audiences: Option<Vec<String>>,
    /// Optional Unit of Work config for in-flight tracking and completion hooks.
    pub(crate) unit_of_work: Option<UnitOfWorkConfig>,
    /// Route-level business error to HTTP status mapping
    /// ([`camel_api::HttpErrorMapping`], business-error-model Task 2.2).
    /// Set ONLY by the rest-lowering seam (via the DSL compile); camel-core
    /// installs it as an immutable snapshot on the consumer registration
    /// ([`camel_component_api::ConsumerContext`]) at start AND resume so the
    /// transport's reply finalizer maps business errors per route.
    pub(crate) http_error_mapping: Option<camel_api::HttpErrorMapping>,
    /// User override for the consumer's concurrency model. `None` means
    /// "use whatever the consumer declares".
    pub(crate) concurrency: Option<ConcurrencyModel>,
    /// Unique identifier for this route. Required.
    pub(crate) route_id: String,
    /// Whether this route should start automatically when the context starts.
    pub(crate) auto_startup: bool,
    /// Order in which routes are started. Lower values start first.
    pub(crate) startup_order: i32,
    pub(crate) source_hash: Option<u64>,
    /// What the route's opaque extension points need from the host.
    ///
    /// Error-handler matchers and `on_steps`, a pre-resolved circuit-breaker
    /// fallback, the security policy and the authenticator are not
    /// `BuilderStep`s, so the static walk cannot inspect them; the route
    /// author states their requirements here instead. [`HostRequirements::Unknown`]
    /// is the safe default: a restricted host rejects it.
    pub(crate) extension_requirements: HostRequirements,
    /// Declared route metadata validated at route load and stored on the
    /// route definition; inert until consumed by the tracing layer.
    ///
    /// `None` means the route declares no trace attributes. Staging validates
    /// the map through [`camel_api::validate_trace_attributes`] and rejects
    /// invalid keys or values with [`camel_api::CamelError::TraceAttribute`].
    pub(crate) trace_attributes: Option<BTreeMap<String, camel_api::TraceAttributeValue>>,
}

impl RouteDefinition {
    /// Create a new route definition with the required route ID.
    pub fn new(from_uri: impl Into<String>, steps: Vec<BuilderStep>) -> Self {
        Self {
            from_uri: from_uri.into(),
            steps,
            error_handler: None,
            circuit_breaker: None,
            circuit_breaker_fallback: Vec::new(),
            security_policy: None,
            security_authenticator: None,
            provider_registry: None,
            security_provider: None,
            security_audiences: None,
            unit_of_work: None,
            http_error_mapping: None,
            concurrency: None,
            route_id: String::new(), // Will be set by with_route_id()
            auto_startup: true,
            startup_order: 1000,
            source_hash: None,
            extension_requirements: HostRequirements::Unknown,
            trace_attributes: None,
        }
    }

    /// The source endpoint URI.
    pub fn from_uri(&self) -> &str {
        &self.from_uri
    }

    /// The steps in this route definition.
    pub fn steps(&self) -> &[BuilderStep] {
        &self.steps
    }

    pub fn circuit_breaker_fallback(&self) -> &[BuilderStep] {
        &self.circuit_breaker_fallback
    }

    /// Transform the step list, consuming and returning self.
    /// Used for post-parse instrumentation (e.g. benchmark timing injection
    /// around `To` steps). The field stays private; callers rebuild via this
    /// consuming method rather than holding a `&mut` alias.
    pub fn map_steps(mut self, f: impl FnOnce(Vec<BuilderStep>) -> Vec<BuilderStep>) -> Self {
        self.steps = f(self.steps);
        self
    }

    /// Set a per-route error handler, overriding the global one.
    ///
    /// The handler's matchers and `on_steps` processors are code the static
    /// walk cannot see, so this resets the declared
    /// `extension_requirements` to unknown;
    /// call [`with_extension_requirements`](Self::with_extension_requirements)
    /// afterwards if the handler was built by code that knows what it needs.
    pub fn with_error_handler(mut self, config: ErrorHandlerConfig) -> Self {
        self.error_handler = Some(config);
        self.extension_requirements = HostRequirements::Unknown;
        self
    }

    /// Get the route-level error handler config, if set.
    pub fn error_handler_config(&self) -> Option<&ErrorHandlerConfig> {
        self.error_handler.as_ref()
    }

    /// Set a circuit breaker for this route.
    ///
    /// A pre-resolved fallback processor in `config` is code the walk cannot
    /// see, so it resets the declared
    /// `extension_requirements` to unknown. A
    /// config without one leaves them as they were.
    pub fn with_circuit_breaker(mut self, config: CircuitBreakerConfig) -> Self {
        if config.fallback.is_some() {
            self.extension_requirements = HostRequirements::Unknown;
        }
        self.circuit_breaker = Some(config);
        self
    }

    /// Set the circuit breaker fallback sub-pipeline (unresolved steps).
    ///
    /// Mirror of [`RouteDefinition::with_circuit_breaker`]: the steps are
    /// compiled by camel-core at route-compile time (registry monopoly) and
    /// attached to the resolved `CircuitBreakerConfig.fallback`. Empty when no
    /// CB is configured or the CB has no fallback.
    ///
    /// A replaced fallback is new code from the walk's point of view, so this
    /// lapses the declared
    /// `extension_requirements` to unknown;
    /// call [`with_extension_requirements`](Self::with_extension_requirements)
    /// afterwards if the steps were built by code that knows what they need.
    pub fn with_circuit_breaker_fallback(mut self, steps: Vec<BuilderStep>) -> Self {
        self.circuit_breaker_fallback = steps;
        self.extension_requirements = HostRequirements::Unknown;
        self
    }

    /// Set a security policy for this route.
    ///
    /// The policy runs on every exchange and is code the static walk cannot
    /// see inside, so this resets the declared
    /// `extension_requirements` to unknown;
    /// call [`with_extension_requirements`](Self::with_extension_requirements)
    /// afterwards if the policy was built by code that knows what it needs.
    pub fn with_security_policy(mut self, config: SecurityPolicyConfig) -> Self {
        self.security_policy = Some(config);
        self.extension_requirements = HostRequirements::Unknown;
        self
    }

    /// Set a token authenticator for this route.
    ///
    /// An authenticator may do I/O (key-set fetches, introspection), so like
    /// [`with_security_policy`](Self::with_security_policy) this resets the
    /// declared
    /// `extension_requirements` to unknown.
    pub fn with_security_authenticator(
        mut self,
        authenticator: Arc<dyn TokenAuthenticator>,
    ) -> Self {
        self.security_authenticator = Some(authenticator);
        self.extension_requirements = HostRequirements::Unknown;
        self
    }

    /// Set the named authentication providers for this route.
    ///
    /// The registry is injected into the consumer `SecurityContext` so
    /// Phase-2 transports can resolve providers without holding their own
    /// authenticator.
    pub fn with_provider_registry(mut self, registry: Arc<camel_auth::ProviderRegistry>) -> Self {
        self.provider_registry = Some(registry);
        self
    }

    /// Set the declared provider name used by plan compilation.
    pub fn with_security_provider(mut self, name: impl Into<String>) -> Self {
        self.security_provider = Some(name.into());
        self
    }

    /// Set the route-level audience override used by plan compilation.
    pub fn with_security_audiences(mut self, audiences: Vec<String>) -> Self {
        self.security_audiences = Some(audiences);
        self
    }

    /// The declared provider name, if any.
    pub fn security_provider(&self) -> Option<&str> {
        self.security_provider.as_deref()
    }

    /// The route-level audience override, if any.
    pub fn security_audiences(&self) -> Option<&[String]> {
        self.security_audiences.as_deref()
    }

    /// Set a unit of work config for this route.
    pub fn with_unit_of_work(mut self, config: UnitOfWorkConfig) -> Self {
        self.unit_of_work = Some(config);
        self
    }

    /// Set the route-level business error to HTTP status mapping
    /// (business-error-model Task 2.2). Produced by the rest-lowering seam;
    /// camel-core snapshots it onto the consumer registration at start and
    /// resume so suspend/resume preserves it.
    pub fn with_http_error_mapping(mut self, mapping: camel_api::HttpErrorMapping) -> Self {
        self.http_error_mapping = Some(mapping);
        self
    }

    /// The route-level business error mapping, if set.
    pub fn http_error_mapping(&self) -> Option<&camel_api::HttpErrorMapping> {
        self.http_error_mapping.as_ref()
    }

    /// Get the unit of work config, if set.
    pub fn unit_of_work_config(&self) -> Option<&UnitOfWorkConfig> {
        self.unit_of_work.as_ref()
    }

    /// Get the circuit breaker config, if set.
    pub fn circuit_breaker_config(&self) -> Option<&CircuitBreakerConfig> {
        self.circuit_breaker.as_ref()
    }

    pub fn security_policy_config(&self) -> Option<&SecurityPolicyConfig> {
        self.security_policy.as_ref()
    }

    pub fn security_authenticator(&self) -> Option<&Arc<dyn TokenAuthenticator>> {
        self.security_authenticator.as_ref()
    }

    /// What this route's opaque extension points need from the host.
    pub(crate) fn extension_requirements(&self) -> &HostRequirements {
        &self.extension_requirements
    }

    /// Declare what this route's opaque extension points need from the host.
    ///
    /// The error handler's matchers and `on_steps`, a pre-resolved
    /// circuit-breaker fallback, the security policy and the authenticator are
    /// code the static walk cannot inspect. The layer that built them states
    /// their requirements here; the DSL layers are the production authors. Call
    /// it after the setters that reset the declaration (those install code the
    /// later call vouches for).
    pub fn with_extension_requirements(mut self, requirements: HostRequirements) -> Self {
        self.extension_requirements = requirements;
        self
    }

    /// User-specified concurrency override, if any.
    pub fn concurrency_override(&self) -> Option<&ConcurrencyModel> {
        self.concurrency.as_ref()
    }

    /// Override the consumer's concurrency model for this route.
    pub fn with_concurrency(mut self, model: ConcurrencyModel) -> Self {
        self.concurrency = Some(model);
        self
    }

    /// Get the route ID.
    pub fn route_id(&self) -> &str {
        &self.route_id
    }

    /// Whether this route should start automatically when the context starts.
    pub fn auto_startup(&self) -> bool {
        self.auto_startup
    }

    /// Order in which routes are started. Lower values start first.
    pub fn startup_order(&self) -> i32 {
        self.startup_order
    }

    /// Set a unique identifier for this route.
    pub fn with_route_id(mut self, id: impl Into<String>) -> Self {
        self.route_id = id.into();
        self
    }

    /// Set whether this route should start automatically.
    pub fn with_auto_startup(mut self, auto: bool) -> Self {
        self.auto_startup = auto;
        self
    }

    /// Set the startup order. Lower values start first.
    pub fn with_startup_order(mut self, order: i32) -> Self {
        self.startup_order = order;
        self
    }

    pub fn with_source_hash(mut self, hash: u64) -> Self {
        self.source_hash = Some(hash);
        self
    }

    pub fn source_hash(&self) -> Option<u64> {
        self.source_hash
    }

    /// Set the route's literal trace attributes.
    ///
    /// Staging validates the map through
    /// [`camel_api::validate_trace_attributes`] before any route is installed;
    /// an invalid key or value rejects registration with
    /// `CamelError::TraceAttribute`.
    pub fn with_trace_attributes(
        mut self,
        attributes: BTreeMap<String, camel_api::TraceAttributeValue>,
    ) -> Self {
        self.trace_attributes = Some(attributes);
        self
    }

    /// The route's declared trace attributes, if any.
    pub fn trace_attributes(&self) -> Option<&BTreeMap<String, camel_api::TraceAttributeValue>> {
        self.trace_attributes.as_ref()
    }

    /// Extract the metadata fields needed for introspection.
    /// This is used by RouteController to store route info without the non-Sync steps.
    pub fn to_info(&self) -> RouteDefinitionInfo {
        RouteDefinitionInfo {
            route_id: self.route_id.clone(),
            auto_startup: self.auto_startup,
            startup_order: self.startup_order,
            source_hash: self.source_hash,
        }
    }
}

/// Minimal route definition metadata for introspection.
///
/// This struct contains only the metadata fields from [`RouteDefinition`]
/// that are needed for route lifecycle management, without the `steps` field
/// (which contains non-Sync types and cannot be stored in a Sync struct).
#[derive(Clone)]
pub struct RouteDefinitionInfo {
    route_id: String,
    auto_startup: bool,
    startup_order: i32,
    pub(crate) source_hash: Option<u64>,
}

impl RouteDefinitionInfo {
    /// Get the route ID.
    pub fn route_id(&self) -> &str {
        &self.route_id
    }

    /// Whether this route should start automatically when the context starts.
    pub fn auto_startup(&self) -> bool {
        self.auto_startup
    }

    /// Order in which routes are started. Lower values start first.
    pub fn startup_order(&self) -> i32 {
        self.startup_order
    }

    pub fn source_hash(&self) -> Option<u64> {
        self.source_hash
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camel_api::{RecipientSource, TargetSource};

    /// The `Transacted` block variant carries its datasource and body for the
    /// lowering layer to reject; `Debug` must name both so fail-closed errors
    /// and test diffs stay diagnosable.
    #[test]
    fn builder_step_transacted_constructs() {
        let step = BuilderStep::Transacted {
            datasource: "pg".into(),
            steps: vec![BuilderStep::To("sql:select 1?datasource=pg".into())],
        };
        let rendered = format!("{step:?}");
        assert!(
            rendered.contains("Transacted"),
            "debug must name the Transacted variant: {rendered}"
        );
        assert!(
            rendered.contains(r#"datasource: "pg""#),
            "derived Debug must render the block datasource field: {rendered}"
        );
    }

    /// The async-producer table is shared with `camel-dsl`: brokers are
    /// async, `seda` is deliberately excluded (own dedicated check), and
    /// synchronous components such as `sql` are not async producers.
    #[test]
    fn is_async_producer_scheme_table() {
        assert!(is_async_producer_scheme("kafka"));
        assert!(!is_async_producer_scheme("seda"));
        assert!(!is_async_producer_scheme("sql"));
    }

    /// Task 1.2 (span-name-enrichment): `BuilderStep::span_label` mapping.
    ///
    /// `To` labels carry the authored URI scheme (before the first `:`, no
    /// interception resolution); EIP variants map to kebab-case EIP names
    /// (declarative twins share the label of their programmatic sibling);
    /// anonymous variants (opaque processors) carry no label.
    #[test]
    fn builder_step_span_label_mapping() {
        use camel_api::declarative::LanguageExpressionDef;
        use camel_api::splitter::AggregationStrategy;
        use camel_api::{BoxProcessor, IdentityProcessor, OpaqueProcessor};

        let expr = LanguageExpressionDef {
            language: "simple".into(),
            source: "${body}".into(),
        };

        // To: scheme is the authored URI before the first ':'.
        assert_eq!(
            BuilderStep::To("direct:tree-sub".into())
                .span_label()
                .as_deref(),
            Some("to:direct")
        );
        assert_eq!(
            BuilderStep::To("http://api.example/x".into())
                .span_label()
                .as_deref(),
            Some("to:http")
        );
        // Scheme-less URI: no label — never leak the full text.
        assert_eq!(BuilderStep::To("garbage".into()).span_label(), None);

        // EIP variants → kebab-case EIP name.
        assert_eq!(
            BuilderStep::Log {
                level: camel_processor::LogLevel::Info,
                message: "m".into(),
            }
            .span_label()
            .as_deref(),
            Some("log")
        );
        assert_eq!(
            BuilderStep::Split {
                config: camel_api::splitter::SplitterConfig::new(
                    camel_api::splitter::split_body_lines()
                ),
                steps: vec![BuilderStep::Stop],
            }
            .span_label()
            .as_deref(),
            Some("split")
        );
        assert_eq!(
            BuilderStep::DeclarativeSplit {
                expression: expr.clone(),
                aggregation: AggregationStrategy::Original,
                parallel: false,
                parallel_limit: None,
                trace_item_threshold: None,
                stop_on_exception: true,
                steps: vec![BuilderStep::Stop],
            }
            .span_label()
            .as_deref(),
            Some("split")
        );
        assert_eq!(
            BuilderStep::DeclarativeStreamSplit {
                stream_config: camel_api::StreamSplitConfig::default(),
                aggregation: AggregationStrategy::Original,
                stop_on_exception: true,
                steps: vec![BuilderStep::Stop],
            }
            .span_label()
            .as_deref(),
            Some("split")
        );
        assert_eq!(BuilderStep::Stop.span_label(), None);

        // Anonymous variants → None.
        assert_eq!(
            BuilderStep::Processor(OpaqueProcessor(BoxProcessor::new(IdentityProcessor)))
                .span_label(),
            None
        );
    }

    /// Task 1.2 (span-kind-hint): `BuilderStep::span_kind_hint` mapping.
    ///
    /// Endpoint-bearing variants (`To`, `Enrich`, `PollEnrich`, `WireTap`)
    /// classify the AUTHORED URI scheme (text before the first `:`,
    /// compared case-insensitively, no endpoint resolution): messaging
    /// brokers map to `Producer`, synchronous outbound protocols to
    /// `Client`. Every other scheme, scheme-less URIs, and every
    /// non-endpoint variant stay `Internal` route processing. The
    /// exhaustive match (no wildcard) in `span_kind_hint` is the rc-4mz7
    /// contract: a new `BuilderStep` variant cannot compile without a
    /// classification here.
    #[test]
    fn builder_step_span_kind_hint_mapping() {
        use camel_api::splitter::split_body_lines;
        use camel_api::{Exchange, FilterPredicate, SpanKindHint};

        let kind = |uri: &str| BuilderStep::To(uri.into()).span_kind_hint();

        // Messaging brokers → Producer.
        assert_eq!(kind("kafka:orders"), SpanKindHint::Producer);
        assert_eq!(kind("jms:q"), SpanKindHint::Producer);
        assert_eq!(kind("activemq:q"), SpanKindHint::Producer);
        assert_eq!(kind("artemis:q"), SpanKindHint::Producer);
        assert_eq!(kind("mqtt:t"), SpanKindHint::Producer);
        // Scheme comparison is case-insensitive.
        assert_eq!(kind("KAFKA:orders"), SpanKindHint::Producer);

        // Synchronous outbound protocols → Client.
        assert_eq!(kind("http://x"), SpanKindHint::Client);
        assert_eq!(kind("https://x"), SpanKindHint::Client);
        assert_eq!(kind("grpc://x"), SpanKindHint::Client);
        assert_eq!(kind("grpcs://x"), SpanKindHint::Client);
        assert_eq!(kind("ws://x"), SpanKindHint::Client);
        assert_eq!(kind("redis://x"), SpanKindHint::Client);
        assert_eq!(kind("opensearch://x"), SpanKindHint::Client);
        assert_eq!(kind("sql:db"), SpanKindHint::Client);
        assert_eq!(kind("surrealdb://x"), SpanKindHint::Client);
        assert_eq!(kind("cxf://x"), SpanKindHint::Client);
        assert_eq!(kind("llm://x"), SpanKindHint::Client);
        assert_eq!(kind("mcp://x"), SpanKindHint::Client);

        // In-process and unknown schemes → Internal.
        assert_eq!(kind("direct:y"), SpanKindHint::Internal);
        assert_eq!(kind("timer:z"), SpanKindHint::Internal);
        // Scheme-less URI: the kind is never guessed.
        assert_eq!(kind("garbage"), SpanKindHint::Internal);

        // Non-`To` variants are internal route processing.
        assert_eq!(
            BuilderStep::Log {
                level: camel_processor::LogLevel::Info,
                message: "m".into(),
            }
            .span_kind_hint(),
            SpanKindHint::Internal
        );
        assert_eq!(
            BuilderStep::Filter {
                predicate: FilterPredicate::new(|_: &Exchange| true),
                steps: vec![BuilderStep::Stop],
            }
            .span_kind_hint(),
            SpanKindHint::Internal
        );
        assert_eq!(
            BuilderStep::Split {
                config: camel_api::splitter::SplitterConfig::new(split_body_lines()),
                steps: vec![BuilderStep::Stop],
            }
            .span_kind_hint(),
            SpanKindHint::Internal
        );

        // rc-2heu: endpoint-bearing EIP steps share the `To` scheme
        // classification. Each covers a Client scheme, a Producer scheme,
        // and an Internal (in-process) scheme.
        let enrich = |uri: &str| BuilderStep::Enrich {
            uri: uri.into(),
            strategy: None,
            timeout_ms: None,
        };
        let poll_enrich = |uri: &str| BuilderStep::PollEnrich {
            uri: uri.into(),
            strategy: None,
            timeout_ms: None,
        };
        let wire_tap = |uri: &str| BuilderStep::WireTap { uri: uri.into() };

        // Client scheme.
        assert_eq!(enrich("http://x").span_kind_hint(), SpanKindHint::Client);
        assert_eq!(
            poll_enrich("http://x").span_kind_hint(),
            SpanKindHint::Client
        );
        assert_eq!(wire_tap("http://x").span_kind_hint(), SpanKindHint::Client);
        // Producer scheme.
        assert_eq!(
            enrich("kafka:orders").span_kind_hint(),
            SpanKindHint::Producer
        );
        assert_eq!(
            poll_enrich("kafka:orders").span_kind_hint(),
            SpanKindHint::Producer
        );
        assert_eq!(
            wire_tap("kafka:orders").span_kind_hint(),
            SpanKindHint::Producer
        );
        // Internal (in-process) scheme.
        assert_eq!(enrich("direct:y").span_kind_hint(), SpanKindHint::Internal);
        assert_eq!(
            poll_enrich("seda:q").span_kind_hint(),
            SpanKindHint::Internal
        );
        assert_eq!(
            wire_tap("direct:y").span_kind_hint(),
            SpanKindHint::Internal
        );
    }

    /// Golden debug output for EVERY BuilderStep variant.
    ///
    /// Before refactoring the manual `Debug` impl to `#[derive(Debug)]`, this test
    /// locks the exact output of every variant so the refactor can be verified.
    #[test]
    fn golden_debug_output_all_variants() {
        use camel_api::declarative::LanguageExpressionDef;
        use camel_api::loop_eip::LoopMode;
        use camel_api::recipient_list::RecipientListConfig;
        use camel_api::splitter::{AggregationStrategy, StreamSplitConfig, StreamSplitFormat};
        use camel_api::{
            BoxProcessor, DynamicRouterConfig, Exchange, FilterPredicate, FunctionDefinition,
            FunctionId, IdentityProcessor, MulticastConfig, OpaqueProcessor, RoutingSlipConfig,
            Value,
        };
        use std::sync::Arc;

        let expr = LanguageExpressionDef {
            language: "simple".into(),
            source: "${body}".into(),
        };

        // -- group A: trivial / non-recursive ----------------------------------
        // derive(Debug) emits the variant without the enum name for unit/tuple variants.
        assert_eq!(format!("{:?}", BuilderStep::Stop), "Stop");
        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::Processor(OpaqueProcessor(BoxProcessor::new(IdentityProcessor)))
            ),
            "Processor(BoxProcessor(...))"
        );
        assert_eq!(
            format!("{:?}", BuilderStep::To("mock:out".into())),
            "To(\"mock:out\")"
        );

        // -- group B: variant with named fields (no sub-steps) -----------------
        // derive(Debug) emits ALL fields, not the redacted `..` form.
        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::Log {
                    level: camel_processor::LogLevel::Info,
                    message: "hello".into(),
                }
            ),
            "Log { level: Info, message: \"hello\" }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DeclarativeSetHeader {
                    key: "k".into(),
                    value: ValueSourceDef::Literal(Value::String("v".into())),
                }
            ),
            "DeclarativeSetHeader { key: \"k\", value: Literal(String(\"v\")) }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DeclarativeSetHeaderIfAbsent {
                    key: "k".into(),
                    value: ValueSourceDef::Literal(Value::String("v".into())),
                }
            ),
            "DeclarativeSetHeaderIfAbsent { key: \"k\", value: Literal(String(\"v\")) }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DeclarativeSetBody {
                    value: ValueSourceDef::Literal(Value::String("v".into())),
                }
            ),
            "DeclarativeSetBody { value: Literal(String(\"v\")) }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DeclarativeSetProperty {
                    key: "prop".into(),
                    value_source: ValueSourceDef::Literal(Value::String("v".into())),
                }
            ),
            "DeclarativeSetProperty { key: \"prop\", value_source: Literal(String(\"v\")) }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DeclarativeScript {
                    expression: expr.clone(),
                }
            ),
            "DeclarativeScript { expression: LanguageExpressionDef { language: \"simple\", source: \"${body}\" } }"
        );

        // DeclarativeFunction needs a FunctionDefinition
        let func_def = FunctionDefinition {
            id: FunctionId("test-id".into()),
            runtime: "my_runtime".into(),
            source: "${body}".into(),
            timeout_ms: 5000,
            route_id: None,
            step_index: None,
        };
        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DeclarativeFunction {
                    definition: func_def,
                }
            ),
            "DeclarativeFunction { definition: FunctionDefinition { id: FunctionId(\"test-id\"), runtime: \"my_runtime\", source: \"${body}\", timeout_ms: 5000, route_id: None, step_index: None } }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::WireTap {
                    uri: "mock:tap".into(),
                }
            ),
            "WireTap { uri: \"mock:tap\" }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DeclarativeLog {
                    level: camel_processor::LogLevel::Info,
                    message: ValueSourceDef::Expression(expr.clone()),
                }
            ),
            "DeclarativeLog { level: Info, message: Expression(LanguageExpressionDef { language: \"simple\", source: \"${body}\" }) }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::Bean {
                    name: "myBean".into(),
                    method: "process".into(),
                }
            ),
            "Bean { name: \"myBean\", method: \"process\" }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::Script {
                    language: "js".into(),
                    script: "body".into(),
                }
            ),
            "Script { language: \"js\", script: \"body\" }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::Aggregate {
                    config: camel_api::AggregatorConfig::correlate_by("id")
                        .complete_when_size(1)
                        .build()
                        .unwrap(),
                }
            ),
            "Aggregate { config: AggregatorConfig { header_name: \"id\", completion: Single(Size(1)), correlation: HeaderName(\"id\"), strategy: CollectAll, max_buckets: Some(10000), max_bucket_size: Some(10000), bucket_ttl: Some(300s), force_completion_on_stop: false, discard_on_timeout: false, max_timeout_tasks: 1024 } }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DynamicRouter {
                    config: DynamicRouterConfig::new(TargetSource::Sync(Arc::new(
                        |_: &Exchange| Some("mock:dr".into())
                    ))),
                }
            ),
            "DynamicRouter { config: DynamicRouterConfig { uri_delimiter: \",\", cache_size: 1000, ignore_invalid_endpoints: false, max_iterations: 1000, timeout: Some(60s) } }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::RoutingSlip {
                    config: RoutingSlipConfig::new(TargetSource::Sync(Arc::new(|_: &Exchange| {
                        Some("mock:rs".into())
                    }))),
                }
            ),
            "RoutingSlip { config: RoutingSlipConfig { uri_delimiter: \",\", cache_size: 1000, ignore_invalid_endpoints: false, max_hops: 1000 } }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::RecipientList {
                    config: RecipientListConfig::new(RecipientSource::Sync(Arc::new(
                        |_: &Exchange| String::new()
                    ))),
                }
            ),
            "RecipientList { config: RecipientListConfig { delimiter: \",\", parallel: false, parallel_limit: None, stop_on_exception: false, max_recipients: 1000 } }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::Enrich {
                    uri: "mock:enrich".into(),
                    strategy: Some("agg".into()),
                    timeout_ms: Some(1000),
                }
            ),
            "Enrich { uri: \"mock:enrich\", strategy: Some(\"agg\"), timeout_ms: Some(1000) }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::PollEnrich {
                    uri: "mock:poll".into(),
                    strategy: None,
                    timeout_ms: None,
                }
            ),
            "PollEnrich { uri: \"mock:poll\", strategy: None, timeout_ms: None }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::Validate {
                    predicate: expr.clone(),
                }
            ),
            "Validate { predicate: LanguageExpressionDef { language: \"simple\", source: \"${body}\" } }"
        );

        assert_eq!(
            format!("{:?}", BuilderStep::Sampling { period: 100 }),
            "Sampling { period: 100 }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::Resequence {
                    policy_config: Default::default(),
                }
            ),
            "Resequence { policy_config: ResequencePolicyConfig { mode: Batch { correlation: \"header.id\", sort: \"header.id\", completion: SizeOrTimeout(100, 30000) } } }"
        );

        // -- group C: variants with named fields (sub-steps is Vec) ------------
        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DeclarativeFilter {
                    predicate: expr.clone(),
                    steps: vec![BuilderStep::Stop],
                }
            ),
            "DeclarativeFilter { predicate: LanguageExpressionDef { language: \"simple\", source: \"${body}\" }, steps: [Stop] }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DeclarativeSplit {
                    expression: expr.clone(),
                    aggregation: AggregationStrategy::Original,
                    parallel: false,
                    parallel_limit: Some(2),
                    trace_item_threshold: None,
                    stop_on_exception: true,
                    steps: vec![BuilderStep::Stop],
                }
            ),
            "DeclarativeSplit { expression: LanguageExpressionDef { language: \"simple\", source: \"${body}\" }, aggregation: Original, parallel: false, parallel_limit: Some(2), trace_item_threshold: None, stop_on_exception: true, steps: [Stop] }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::Split {
                    config: camel_api::splitter::SplitterConfig::new(
                        camel_api::splitter::split_body_lines()
                    ),
                    steps: vec![BuilderStep::Stop],
                }
            ),
            "Split { config: SplitterConfig { expression: \"<split-expression>\", aggregation: LastWins, parallel: false, parallel_limit: None, stop_on_exception: true, max_fragments: 100000, trace_item_threshold: 100, expression_requirements: Unknown }, steps: [Stop] }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::Filter {
                    predicate: FilterPredicate::new(|_: &Exchange| true),
                    steps: vec![BuilderStep::Stop],
                }
            ),
            "Filter { predicate: FilterPredicate(..), steps: [Stop] }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::Throttle {
                    config: camel_api::ThrottlerConfig::new(
                        10,
                        std::time::Duration::from_millis(10)
                    ),
                    steps: vec![BuilderStep::Stop],
                }
            ),
            "Throttle { config: ThrottlerConfig { max_requests: 10, period: 10ms, strategy: Delay }, steps: [Stop] }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::LoadBalance {
                    config: camel_api::LoadBalancerConfig::round_robin(),
                    steps: vec![BuilderStep::To("mock:l1".into())],
                }
            ),
            "LoadBalance { config: LoadBalancerConfig { strategy: RoundRobin }, steps: [To(\"mock:l1\")] }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::Delay {
                    config: camel_api::DelayConfig::new(500),
                }
            ),
            "Delay { config: DelayConfig { delay_ms: 500, dynamic_header: None, max_delay_ms: 3600000 } }"
        );

        // -- group D: Choice / DeclarativeChoice --------------------------------
        // derive(Debug) emits full field enumeration; WhenStep Debug is a
        // full struct listing; nested BuilderStep::Stop stays as `Stop`.
        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::Choice {
                    whens: vec![WhenStep {
                        predicate: FilterPredicate::new(|_: &Exchange| true),
                        steps: vec![BuilderStep::To("mock:a".into())],
                    }],
                    otherwise: None,
                }
            ),
            "Choice { whens: [WhenStep { predicate: FilterPredicate(..), steps: [To(\"mock:a\")] }], otherwise: None }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DeclarativeChoice {
                    whens: vec![DeclarativeWhenStep {
                        predicate: expr.clone(),
                        steps: vec![BuilderStep::Stop],
                    }],
                    otherwise: Some(vec![BuilderStep::Stop]),
                }
            ),
            "DeclarativeChoice { whens: [DeclarativeWhenStep { predicate: LanguageExpressionDef { language: \"simple\", source: \"${body}\" }, steps: [Stop] }], otherwise: Some([Stop]) }"
        );

        // -- group E: Multicast -------------------------------------------------
        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::Multicast {
                    steps: vec![BuilderStep::To("direct:a".into())],
                    config: MulticastConfig::new(),
                }
            ),
            "Multicast { steps: [To(\"direct:a\")], config: MulticastConfig { parallel: false, parallel_limit: None, stop_on_exception: false, timeout: None, aggregation: LastWins } }"
        );

        // -- group F: DeclarativeDynamicRouter / DeclarativeRoutingSlip --------
        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DeclarativeDynamicRouter {
                    expression: expr.clone(),
                    uri_delimiter: ",".into(),
                    cache_size: 1000,
                    ignore_invalid_endpoints: false,
                    max_iterations: 1000,
                }
            ),
            "DeclarativeDynamicRouter { expression: LanguageExpressionDef { language: \"simple\", source: \"${body}\" }, uri_delimiter: \",\", cache_size: 1000, ignore_invalid_endpoints: false, max_iterations: 1000 }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DeclarativeRoutingSlip {
                    expression: expr.clone(),
                    uri_delimiter: ",".into(),
                    cache_size: 1000,
                    ignore_invalid_endpoints: false,
                    max_hops: 1000,
                }
            ),
            "DeclarativeRoutingSlip { expression: LanguageExpressionDef { language: \"simple\", source: \"${body}\" }, uri_delimiter: \",\", cache_size: 1000, ignore_invalid_endpoints: false, max_hops: 1000 }"
        );

        // -- group G: DeclarativeRecipientList ---------------------------------
        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DeclarativeRecipientList {
                    expression: expr.clone(),
                    delimiter: ",".into(),
                    parallel: false,
                    parallel_limit: None,
                    stop_on_exception: false,
                    aggregation: "original".into(),
                }
            ),
            "DeclarativeRecipientList { expression: LanguageExpressionDef { language: \"simple\", source: \"${body}\" }, delimiter: \",\", parallel: false, parallel_limit: None, stop_on_exception: false, aggregation: \"original\" }"
        );

        // -- group H: Loop / DeclarativeLoop -----------------------------------
        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::Loop {
                    config: camel_api::loop_eip::LoopConfig::new(LoopMode::Count(3)),
                    steps: vec![],
                }
            ),
            "Loop { config: LoopConfig { mode: Count(3), max_iterations: 10000 }, steps: [] }"
        );

        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DeclarativeLoop {
                    count: Some(5),
                    while_predicate: None,
                    steps: vec![],
                    max_iterations: Some(100),
                }
            ),
            "DeclarativeLoop { count: Some(5), while_predicate: None, steps: [], max_iterations: Some(100) }"
        );

        // -- group I: ClaimCheck -----------------------------------------------
        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::ClaimCheck {
                    repository: "myRepo".into(),
                    operation: "checkout".into(),
                    key: expr.clone(),
                    filter: None,
                }
            ),
            "ClaimCheck { repository: \"myRepo\", operation: \"checkout\", key: LanguageExpressionDef { language: \"simple\", source: \"${body}\" }, filter: None }"
        );

        // -- group J: Sort -----------------------------------------------------
        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::Sort {
                    expression: expr.clone(),
                    reverse: false,
                }
            ),
            "Sort { expression: LanguageExpressionDef { language: \"simple\", source: \"${body}\" }, reverse: false }"
        );

        // -- group K: IdempotentConsumer ---------------------------------------
        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::IdempotentConsumer {
                    repository: "myRepo".into(),
                    expression: expr.clone(),
                    steps: vec![],
                    eager: true,
                    remove_on_failure: false,
                    on_missing_key: camel_processor::OnMissingKey::Fail,
                    namespace: None,
                    reservation_ttl: None,
                }
            ),
            "IdempotentConsumer { repository: \"myRepo\", expression: LanguageExpressionDef { language: \"simple\", source: \"${body}\" }, steps: [], eager: true, remove_on_failure: false, on_missing_key: Fail, namespace: None, reservation_ttl: None }"
        );

        // -- group L: DeclarativeDoTry -----------------------------------------
        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DeclarativeDoTry {
                    try_steps: vec![BuilderStep::Stop],
                    catch: vec![],
                    finally: None,
                }
            ),
            "DeclarativeDoTry { try_steps: [Stop], catch: [], finally: None }"
        );

        // -- group M: DeclarativeStreamSplit -----------------------------------
        assert_eq!(
            format!(
                "{:?}",
                BuilderStep::DeclarativeStreamSplit {
                    stream_config: StreamSplitConfig {
                        format: StreamSplitFormat::Ndjson,
                        max_record_bytes: 1024 * 1024,
                        batch_size: 1,
                        chunk_size: None,
                        max_parts: None,
                        max_part_size: None,
                        content_types: None,
                        include_origin: true,
                    },
                    aggregation: AggregationStrategy::Original,
                    stop_on_exception: true,
                    steps: vec![BuilderStep::Stop],
                }
            ),
            "DeclarativeStreamSplit { stream_config: StreamSplitConfig { format: Ndjson, max_record_bytes: 1048576, batch_size: 1, chunk_size: None, max_parts: None, max_part_size: None, content_types: None, include_origin: true }, aggregation: Original, stop_on_exception: true, steps: [Stop] }"
        );
    }

    #[test]
    fn test_builder_step_multicast_variant() {
        use camel_api::MulticastConfig;

        let step = BuilderStep::Multicast {
            steps: vec![BuilderStep::To("direct:a".into())],
            config: MulticastConfig::new(),
        };

        assert!(matches!(step, BuilderStep::Multicast { .. }));
    }

    #[test]
    fn test_route_definition_defaults() {
        let def = RouteDefinition::new("direct:test", vec![]).with_route_id("test-route");
        assert_eq!(def.route_id(), "test-route");
        assert!(def.auto_startup());
        assert_eq!(def.startup_order(), 1000);
    }

    #[test]
    fn test_route_definition_builders() {
        let def = RouteDefinition::new("direct:test", vec![])
            .with_route_id("my-route")
            .with_auto_startup(false)
            .with_startup_order(50);
        assert_eq!(def.route_id(), "my-route");
        assert!(!def.auto_startup());
        assert_eq!(def.startup_order(), 50);
    }

    #[test]
    fn test_route_definition_accessors_cover_core_fields() {
        let def = RouteDefinition::new("direct:in", vec![BuilderStep::To("mock:out".into())])
            .with_route_id("accessor-route");

        assert_eq!(def.from_uri(), "direct:in");
        assert_eq!(def.steps().len(), 1);
        assert!(matches!(def.steps()[0], BuilderStep::To(_)));
    }

    #[test]
    fn test_route_definition_error_handler_circuit_breaker_and_concurrency_accessors() {
        use camel_api::circuit_breaker::CircuitBreakerConfig;
        use camel_api::error_handler::ErrorHandlerConfig;
        use camel_component_api::ConcurrencyModel;

        let def = RouteDefinition::new("direct:test", vec![])
            .with_route_id("eh-route")
            .with_error_handler(ErrorHandlerConfig::dead_letter_channel("log:dlc"))
            .with_circuit_breaker(CircuitBreakerConfig::new())
            .with_concurrency(ConcurrencyModel::Concurrent { max: Some(4) });

        let eh = def
            .error_handler_config()
            .expect("error handler should be set");
        assert_eq!(eh.dlc_uri.as_deref(), Some("log:dlc"));
        assert!(def.circuit_breaker_config().is_some());
        assert!(matches!(
            def.concurrency_override(),
            Some(ConcurrencyModel::Concurrent { max: Some(4) })
        ));
    }

    #[test]
    fn test_builder_step_debug_covers_many_variants() {
        use camel_api::splitter::{AggregationStrategy, SplitterConfig, split_body_lines};
        use camel_api::{
            BoxProcessor, DynamicRouterConfig, Exchange, FilterPredicate, IdentityProcessor,
            OpaqueProcessor, RoutingSlipConfig, Value,
        };
        use std::sync::Arc;

        let expr = LanguageExpressionDef {
            language: "simple".into(),
            source: "${body}".into(),
        };

        let steps = vec![
            BuilderStep::Processor(OpaqueProcessor(BoxProcessor::new(IdentityProcessor))),
            BuilderStep::To("mock:out".into()),
            BuilderStep::Stop,
            BuilderStep::Log {
                level: camel_processor::LogLevel::Info,
                message: "hello".into(),
            },
            BuilderStep::DeclarativeSetHeader {
                key: "k".into(),
                value: ValueSourceDef::Literal(Value::String("v".into())),
            },
            BuilderStep::DeclarativeSetBody {
                value: ValueSourceDef::Expression(expr.clone()),
            },
            BuilderStep::DeclarativeFilter {
                predicate: expr.clone(),
                steps: vec![BuilderStep::Stop],
            },
            BuilderStep::DeclarativeChoice {
                whens: vec![DeclarativeWhenStep {
                    predicate: expr.clone(),
                    steps: vec![BuilderStep::Stop],
                }],
                otherwise: Some(vec![BuilderStep::Stop]),
            },
            BuilderStep::DeclarativeScript {
                expression: expr.clone(),
            },
            BuilderStep::DeclarativeSplit {
                expression: expr.clone(),
                aggregation: AggregationStrategy::Original,
                parallel: false,
                parallel_limit: Some(2),
                trace_item_threshold: None,
                stop_on_exception: true,
                steps: vec![BuilderStep::Stop],
            },
            BuilderStep::Split {
                config: SplitterConfig::new(split_body_lines()),
                steps: vec![BuilderStep::Stop],
            },
            BuilderStep::Aggregate {
                config: camel_api::AggregatorConfig::correlate_by("id")
                    .complete_when_size(1)
                    .build()
                    .unwrap(),
            },
            BuilderStep::Filter {
                predicate: FilterPredicate::new(|_: &Exchange| true),
                steps: vec![BuilderStep::Stop],
            },
            BuilderStep::WireTap {
                uri: "mock:tap".into(),
            },
            BuilderStep::DeclarativeLog {
                level: camel_processor::LogLevel::Info,
                message: ValueSourceDef::Expression(expr.clone()),
            },
            BuilderStep::Bean {
                name: "bean".into(),
                method: "call".into(),
            },
            BuilderStep::Script {
                language: "rhai".into(),
                script: "body".into(),
            },
            BuilderStep::Throttle {
                config: camel_api::ThrottlerConfig::new(10, std::time::Duration::from_millis(10)),
                steps: vec![BuilderStep::Stop],
            },
            BuilderStep::LoadBalance {
                config: camel_api::LoadBalancerConfig::round_robin(),
                steps: vec![BuilderStep::To("mock:l1".into())],
            },
            BuilderStep::DynamicRouter {
                config: DynamicRouterConfig::new(TargetSource::Sync(Arc::new(|_| {
                    Some("mock:dr".into())
                }))),
            },
            BuilderStep::RoutingSlip {
                config: RoutingSlipConfig::new(TargetSource::Sync(Arc::new(|_| {
                    Some("mock:rs".into())
                }))),
            },
        ];

        for step in steps {
            let dbg = format!("{step:?}");
            assert!(!dbg.is_empty());
        }
    }

    #[test]
    fn test_route_definition_to_info_preserves_metadata() {
        let info = RouteDefinition::new("direct:test", vec![])
            .with_route_id("meta-route")
            .with_auto_startup(false)
            .with_startup_order(7)
            .to_info();

        assert_eq!(info.route_id(), "meta-route");
        assert!(!info.auto_startup());
        assert_eq!(info.startup_order(), 7);
    }

    #[test]
    fn test_choice_builder_step_debug() {
        use camel_api::FilterPredicate;

        fn always_true(_: &camel_api::Exchange) -> bool {
            true
        }

        let step = BuilderStep::Choice {
            whens: vec![WhenStep {
                predicate: FilterPredicate::new(always_true),
                steps: vec![BuilderStep::To("mock:a".into())],
            }],
            otherwise: None,
        };
        let debug = format!("{step:?}");
        assert!(debug.contains("Choice"));
    }

    #[test]
    fn test_route_definition_unit_of_work() {
        use camel_api::UnitOfWorkConfig;
        let config = UnitOfWorkConfig {
            on_complete: Some("log:complete".into()),
            on_failure: Some("log:failed".into()),
        };
        let def = RouteDefinition::new("direct:test", vec![])
            .with_route_id("uow-test")
            .with_unit_of_work(config.clone());
        assert_eq!(
            def.unit_of_work_config().unwrap().on_complete.as_deref(),
            Some("log:complete")
        );
        assert_eq!(
            def.unit_of_work_config().unwrap().on_failure.as_deref(),
            Some("log:failed")
        );

        let def_no_uow = RouteDefinition::new("direct:test", vec![]).with_route_id("no-uow");
        assert!(def_no_uow.unit_of_work_config().is_none());
    }

    #[test]
    fn test_route_definition_security_policy_accessor() {
        use async_trait::async_trait;
        use camel_api::CamelError;
        use camel_api::Exchange;
        use camel_api::security_policy::{
            AuthContext, AuthorizationDecision, Principal, SecurityPolicy, SecurityPolicyConfig,
        };

        struct StubPolicy;
        #[async_trait]
        impl SecurityPolicy for StubPolicy {
            async fn evaluate(
                &self,
                _exchange: &mut Exchange,
                _auth: &AuthContext<'_>,
            ) -> Result<AuthorizationDecision, CamelError> {
                Ok(AuthorizationDecision::Granted {
                    principal: Principal {
                        subject: "test".into(),
                        issuer: "test".into(),
                        audience: vec![],
                        scopes: vec![],
                        roles: vec![],
                        claims: serde_json::Value::Null,
                    },
                })
            }
        }

        let def_no_sp = RouteDefinition::new("direct:test", vec![]).with_route_id("no-sp");
        assert!(def_no_sp.security_policy_config().is_none());

        let def = RouteDefinition::new("direct:test", vec![])
            .with_route_id("sp-test")
            .with_security_policy(SecurityPolicyConfig::new(StubPolicy));
        assert!(def.security_policy_config().is_some());
    }

    #[test]
    fn test_route_definition_security_authenticator_accessor() {
        use camel_api::security_policy::Principal;

        struct TestAuth;
        #[async_trait::async_trait]
        impl TokenAuthenticator for TestAuth {
            async fn authenticate_bearer(
                &self,
                _token: &str,
            ) -> Result<Principal, camel_api::CamelError> {
                Ok(Principal {
                    subject: "test".into(),
                    issuer: "test".into(),
                    audience: vec![],
                    scopes: vec![],
                    roles: vec![],
                    claims: serde_json::Value::Null,
                })
            }
        }

        let def_no_auth = RouteDefinition::new("direct:test".to_string(), vec![]);
        assert!(def_no_auth.security_authenticator().is_none());

        let auth = Arc::new(TestAuth);
        let def = RouteDefinition::new("direct:test".to_string(), vec![])
            .with_security_authenticator(auth);
        assert!(def.security_authenticator().is_some());
    }

    #[test]
    fn test_map_steps_swaps_steps_and_preserves_other_fields() {
        let original = RouteDefinition::new(
            "direct:test".to_string(),
            vec![BuilderStep::To("mock:a".into()), BuilderStep::Stop],
        )
        .with_route_id("my-route");

        let mapped = original.map_steps(|steps| {
            let mut out = Vec::with_capacity(steps.len() + 1);
            out.push(BuilderStep::To("mock:prefix".into()));
            out.extend(steps);
            out
        });

        // Steps were transformed.
        assert_eq!(mapped.steps().len(), 3);
        assert!(matches!(mapped.steps()[0], BuilderStep::To(ref s) if s == "mock:prefix"));
        assert!(matches!(mapped.steps()[1], BuilderStep::To(ref s) if s == "mock:a"));
        // Other fields preserved.
        assert_eq!(mapped.route_id(), "my-route");
    }

    #[test]
    fn circuit_breaker_fallback_accessor_returns_steps() {
        let def = RouteDefinition::new("direct:start", vec![])
            .with_circuit_breaker_fallback(vec![BuilderStep::To("mock:out".into())]);
        assert_eq!(def.circuit_breaker_fallback().len(), 1);
    }

    /// `with_error_handler` installs matchers and `on_steps` the static walk
    /// cannot inspect, so a declaration made before the handler was known is
    /// stale and must lapse back to unknown.
    #[test]
    fn replacing_the_handler_resets_the_extension_declaration() {
        use camel_api::error_handler::ErrorHandlerConfig;

        let def = RouteDefinition::new("direct:start", vec![])
            .with_extension_requirements(HostRequirements::none())
            .with_error_handler(ErrorHandlerConfig::dead_letter_channel("log:dlc"));

        assert!(def.extension_requirements().is_unknown());
    }

    /// A breaker whose config already carries a resolved fallback processor
    /// hides code the walk cannot see; configuring it resets the declaration.
    #[test]
    fn fallback_carrying_breaker_resets() {
        use camel_api::BoxProcessor;
        use camel_api::IdentityProcessor;
        use camel_api::circuit_breaker::CircuitBreakerConfig;

        let with_fallback =
            CircuitBreakerConfig::new().fallback(BoxProcessor::new(IdentityProcessor));

        let def = RouteDefinition::new("direct:start", vec![])
            .with_extension_requirements(HostRequirements::none())
            .with_circuit_breaker(with_fallback);

        assert!(def.extension_requirements().is_unknown());
    }

    /// The DSL threads a fallback as unresolved `BuilderStep`s after
    /// configuring the breaker, so replacing the sidecar must lapse the claim
    /// made for the bare breaker; a breaker without a fallback keeps it.
    #[test]
    fn fallback_sidecar_replacement_resets_and_lapses_a_stale_claim() {
        use camel_api::circuit_breaker::CircuitBreakerConfig;

        let declared_bare_breaker = RouteDefinition::new("direct:start", vec![])
            .with_extension_requirements(HostRequirements::none())
            .with_circuit_breaker(CircuitBreakerConfig::new());
        assert!(
            !declared_bare_breaker.extension_requirements().is_unknown(),
            "a breaker without a fallback must keep the declaration"
        );

        let replaced_sidecar = declared_bare_breaker
            .with_circuit_breaker_fallback(vec![BuilderStep::To("mock:fallback".into())]);
        assert!(replaced_sidecar.extension_requirements().is_unknown());
    }

    /// Security policies and authenticators run opaque code on every exchange,
    /// so both setters reset the declaration.
    #[test]
    fn security_settings_reset() {
        use async_trait::async_trait;
        use camel_api::CamelError;
        use camel_api::Exchange;
        use camel_api::security_policy::{
            AuthContext, AuthorizationDecision, Principal, SecurityPolicy, SecurityPolicyConfig,
        };

        struct StubPolicy;
        #[async_trait]
        impl SecurityPolicy for StubPolicy {
            async fn evaluate(
                &self,
                _exchange: &mut Exchange,
                _auth: &AuthContext<'_>,
            ) -> Result<AuthorizationDecision, CamelError> {
                Ok(AuthorizationDecision::Granted {
                    principal: Principal {
                        subject: "test".into(),
                        issuer: "test".into(),
                        audience: vec![],
                        scopes: vec![],
                        roles: vec![],
                        claims: serde_json::Value::Null,
                    },
                })
            }
        }

        struct TestAuth;
        #[async_trait]
        impl TokenAuthenticator for TestAuth {
            async fn authenticate_bearer(&self, _token: &str) -> Result<Principal, CamelError> {
                Ok(Principal {
                    subject: "test".into(),
                    issuer: "test".into(),
                    audience: vec![],
                    scopes: vec![],
                    roles: vec![],
                    claims: serde_json::Value::Null,
                })
            }
        }

        let with_policy = RouteDefinition::new("direct:start", vec![])
            .with_extension_requirements(HostRequirements::none())
            .with_security_policy(SecurityPolicyConfig::new(StubPolicy));
        assert!(with_policy.extension_requirements().is_unknown());

        let with_authenticator = RouteDefinition::new("direct:start", vec![])
            .with_extension_requirements(HostRequirements::none())
            .with_security_authenticator(Arc::new(TestAuth));
        assert!(with_authenticator.extension_requirements().is_unknown());
    }

    /// Task 2.1 (builder-layer-middleware): a layered send is still a send.
    ///
    /// `LayeredTo` must expose the same span label, declared send URI, and
    /// span-kind classification as the equivalent plain `To` — the middleware
    /// layer never changes the authored endpoint metadata.
    #[test]
    fn builder_step_layered_to_metadata_parity() {
        let layered = BuilderStep::LayeredTo {
            uri: "kafka:topic".into(),
            factory: LayerFactory::new(tower::limit::ConcurrencyLimitLayer::new(2)),
        };
        let plain = BuilderStep::To("kafka:topic".into());

        assert_eq!(layered.span_label(), Some("to:kafka".to_string()));
        assert_eq!(layered.to_uri_metadata(), Some(Arc::from("kafka:topic")));
        assert_eq!(layered.span_kind_hint(), SpanKindHint::Producer);

        // Parity with the plain send on all three accessors.
        assert_eq!(layered.span_label(), plain.span_label());
        assert_eq!(layered.to_uri_metadata(), plain.to_uri_metadata());
        assert_eq!(layered.span_kind_hint(), plain.span_kind_hint());
    }

    /// Task 2.1 (builder-layer-middleware): a wrapping layer is not a send.
    ///
    /// `Layered` carries no endpoint of its own: it labels `layered`, exposes
    /// no declared URI, and is internal route processing.
    #[test]
    fn builder_step_layered_label_and_internal_hint() {
        let step = BuilderStep::Layered {
            factory: LayerFactory::new(tower::limit::ConcurrencyLimitLayer::new(2)),
            steps: vec![],
        };

        assert_eq!(step.span_label(), Some("layered".to_string()));
        assert_eq!(step.to_uri_metadata(), None);
        assert_eq!(step.span_kind_hint(), SpanKindHint::Internal);
    }

    /// Task 2.1 (dsl-metric-step): a `metric` step is a labelled, internal,
    /// non-send step.
    ///
    /// The instrument is validated at load; the compiler arm injects the
    /// collector, so the variant itself carries no URI. It labels `metric`
    /// and stays `Internal` route processing.
    #[test]
    fn builder_step_metric_span_label() {
        use std::collections::BTreeMap;

        use camel_api::user_metrics::{CounterSpec, MetricInstrument, MetricStepSpec};

        let instrument = MetricInstrument::from_spec(MetricStepSpec {
            inc: Some(CounterSpec {
                name: "orders_total".into(),
                by: 1,
                labels: BTreeMap::new(),
            }),
            record: None,
        })
        .expect("counter-only metric spec must validate");

        let step = BuilderStep::Metric { instrument };

        assert_eq!(step.span_label(), Some("metric".to_string()));
        assert_eq!(step.span_kind_hint(), camel_api::SpanKindHint::Internal);
        assert!(step.to_uri_metadata().is_none());
    }
}
