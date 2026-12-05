//! Load-time execution-capability validation of a [`RouteDefinition`].
//!
//! A route is a plan; the host that runs it may lack things the plan assumes:
//! a clock, timers, detached tasks, threads, durable state. Instead of
//! discovering that with a panic on the first exchange, the host declares an
//! [`ExecutionProfile`] and [`validate_route_capabilities`] rejects the route
//! before it runs, with a typed [`CapabilityError`] that names the step, the
//! missing capability and whose limit it is.
//!
//! # Two layers
//!
//! 1. A pure **collector** turns a route into a list of *needs*: capabilities
//!    the built-in steps need, endpoint schemes, and *unclassified extension
//!    points* (closures, pre-built processors, named beans, custom languages)
//!    whose needs nobody declared. It knows nothing about hosts.
//! 2. A **check** compares the needs with an [`ExecutionProfile`].
//!
//! The vocabulary ([`Capability`], [`Requirements`], [`CapabilityError`]) lives
//! in `camel-api`; this module only adds the walk over [`BuilderStep`] and the
//! host profile.
//!
//! # Unknown is not empty
//!
//! A step holding a processor whose author never said what it needs carries
//! [`Requirements::Unknown`]. A restricted profile rejects it; only
//! [`ExecutionProfile::accepting_unclassified`] (or a host-side
//! [`ExecutionProfile::classify_extension`]) lets it through. Built-in
//! lowerings classify at the point they build the processor
//! ([`BuilderStep::Classified`]), so YAML, JSON, canonical routes and the Rust
//! builder agree on the same step.
//!
//! # Restricted profiles list what they provide
//!
//! [`ExecutionProfile::native`] is open-world: everything is available unless
//! explicitly removed. [`ExecutionProfile::restricted`] is the opposite: only
//! the capabilities it provides are available, so a capability added to
//! `camel-api` later stays unavailable until a host provides it on purpose.
//!
//! The walk over [`BuilderStep`] has no catch-all arm: a new variant is a
//! compile error here, never an unchecked step.

use std::collections::{BTreeMap, BTreeSet};

use camel_api::LanguageExpressionDef;
use camel_api::MulticastStrategy;
use camel_api::aggregator::{CompletionCondition, CompletionMode, CorrelationStrategy};
use camel_api::branch_concurrency::BranchConcurrency;
use camel_api::declarative::ValueSourceDef;
use camel_api::error_handler::ErrorHandlerConfig;
use camel_api::load_balancer::LoadBalanceStrategy;
use camel_api::loop_eip::LoopMode;
use camel_api::splitter::{AggregationStrategy, StreamSplitFormat};
use camel_api::throttler::ThrottleStrategy;
use camel_processor::CatchMatcher;

pub use camel_api::capability::{
    Capability, CapabilityError, CapabilityViolation, Requirement, Requirements, Unavailability,
};

use crate::lifecycle::application::route_definition::{BuilderStep, RouteDefinition};

/// The kind of a host-registered, named extension point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum ExtensionKind {
    /// A bean registered in the bean registry (`bean:` steps).
    Bean,
    /// A language registered under a name other than the built-in ones.
    Language,
    /// A named strategy (for example an enrichment strategy).
    Strategy,
}

impl ExtensionKind {
    fn label(self) -> &'static str {
        match self {
            Self::Bean => "bean",
            Self::Language => "language",
            Self::Strategy => "strategy",
        }
    }
}

#[derive(Debug, Clone)]
enum Policy {
    /// Everything is available unless removed (native hosts).
    OpenWorld {
        unavailable: BTreeMap<Capability, (Unavailability, String)>,
    },
    /// Only what is listed is available (restricted hosts).
    Allowlist {
        provided: BTreeSet<Capability>,
        absent: BTreeMap<Capability, (Unavailability, String)>,
    },
}

/// What the host that will run the routes provides.
#[derive(Debug, Clone)]
pub struct ExecutionProfile {
    name: String,
    policy: Policy,
    accept_unclassified: bool,
    component_schemes: Option<BTreeSet<String>>,
    consumer_schemes: Option<BTreeSet<String>>,
    extensions: BTreeMap<(ExtensionKind, String), Requirements>,
    branch_concurrency: BranchConcurrency,
}

impl ExecutionProfile {
    /// Everything available, unclassified extension points accepted.
    /// Validation against this profile never rejects.
    pub fn native() -> Self {
        Self {
            name: "native".to_string(),
            policy: Policy::OpenWorld {
                unavailable: BTreeMap::new(),
            },
            accept_unclassified: true,
            component_schemes: None,
            consumer_schemes: None,
            extensions: BTreeMap::new(),
            branch_concurrency: BranchConcurrency::default(),
        }
    }

    /// A restricted host: nothing is available until it is provided, and
    /// unclassified extension points are rejected.
    pub fn restricted(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            policy: Policy::Allowlist {
                provided: BTreeSet::new(),
                absent: BTreeMap::new(),
            },
            accept_unclassified: false,
            component_schemes: Some(BTreeSet::new()),
            consumer_schemes: Some(BTreeSet::new()),
            extensions: BTreeMap::new(),
            branch_concurrency: BranchConcurrency::default(),
        }
    }

    /// A single-threaded cooperative host with a JavaScript-style clock and
    /// timers (for example a `wasm32-unknown-unknown` isolate).
    ///
    /// Provided: clocks, timers, parallel branches (run cooperatively).
    /// Not provided, with the reason a diagnostic will show: blocking work,
    /// detached and background tasks, out-of-process execution, transactions,
    /// run-time-chosen targets, and every kind of state. Instance-local state
    /// is a deliberate deployment decision ([`Self::accepting_instance_state`]),
    /// shared and durable state are not available at all.
    pub fn single_thread_cooperative() -> Self {
        Self::restricted("single-thread-cooperative")
            .with_branch_concurrency(BranchConcurrency::Cooperative)
            .provides(Capability::MonotonicClock)
            .provides(Capability::WallClock)
            .provides(Capability::AsyncSleep)
            .provides(Capability::ParallelBranches)
            .without(
                Capability::BlockingExecution,
                Unavailability::AbsentFromTarget,
                "no threads or blocking pool",
            )
            .without(
                Capability::DetachedTasks,
                Unavailability::AbsentFromBackend,
                "no task outlives the request",
            )
            .without(
                Capability::BackgroundTasks,
                Unavailability::AbsentFromBackend,
                "no background task outlives the request",
            )
            .without(
                Capability::InstanceLocalState,
                Unavailability::NotConfigured,
                "state lives in one instance and is lost on eviction; a deployment must accept that explicitly",
            )
            .without(
                Capability::SharedState,
                Unavailability::GuaranteeNotPreserved,
                "no state is shared across instances",
            )
            .without(
                Capability::DurableState,
                Unavailability::GuaranteeNotPreserved,
                "no state survives eviction",
            )
            .without(
                Capability::OutOfProcess,
                Unavailability::AbsentFromTarget,
                "no process spawning",
            )
            .without(
                Capability::Transactions,
                Unavailability::AbsentFromBackend,
                "no interactive transaction support",
            )
            .without(
                Capability::DynamicDispatch,
                Unavailability::NotConfigured,
                "targets chosen at run time cannot be checked at load",
            )
    }

    /// Select how parallel EIPs run their branches on this host. The host
    /// chooses; it is never inferred from the ambient runtime. The default is
    /// [`BranchConcurrency::Tasks`] (spawned tasks, the native behaviour).
    pub fn with_branch_concurrency(mut self, mode: BranchConcurrency) -> Self {
        self.branch_concurrency = mode;
        self
    }

    /// The branch mode this host selected.
    pub fn branch_concurrency(&self) -> BranchConcurrency {
        self.branch_concurrency
    }

    /// Rename the profile (used in diagnostics).
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Make a capability available. In a restricted profile this adds it to
    /// the provided set; in the native profile it undoes a [`Self::without`].
    pub fn provides(mut self, capability: Capability) -> Self {
        match &mut self.policy {
            Policy::OpenWorld { unavailable } => {
                unavailable.remove(&capability);
            }
            Policy::Allowlist { provided, absent } => {
                provided.insert(capability);
                absent.remove(&capability);
            }
        }
        self
    }

    /// Make a capability unavailable and record whose limit it is. In a
    /// restricted profile every capability not provided is already
    /// unavailable; this only attaches the reason a diagnostic will show.
    pub fn without(
        mut self,
        capability: Capability,
        kind: Unavailability,
        reason: impl Into<String>,
    ) -> Self {
        let entry = (kind, reason.into());
        match &mut self.policy {
            Policy::OpenWorld { unavailable } => {
                unavailable.insert(capability, entry);
            }
            Policy::Allowlist { provided, absent } => {
                provided.remove(&capability);
                absent.insert(capability, entry);
            }
        }
        self
    }

    /// Accept per-instance state. This is the only state a deployment may
    /// accept on its own: it deliberately does **not** provide shared or
    /// durable state.
    pub fn accepting_instance_state(self) -> Self {
        self.provides(Capability::InstanceLocalState)
    }

    /// Accept extension points nobody classified (closures, pre-built
    /// processors, unnamed languages and beans). Off in restricted profiles.
    pub fn accepting_unclassified(mut self) -> Self {
        self.accept_unclassified = true;
        self
    }

    /// Classify a named extension point from the host side. The host that
    /// registered the bean, language or strategy is the one that knows what it
    /// needs.
    pub fn classify_extension(
        mut self,
        kind: ExtensionKind,
        name: impl Into<String>,
        requirements: Requirements,
    ) -> Self {
        self.extensions.insert((kind, name.into()), requirements);
        self
    }

    /// Restrict producer endpoint URIs (`to`, `wire_tap`, `enrich`, DLC,
    /// unit-of-work hooks, ...) to these schemes. Any other scheme is a
    /// [`Unavailability::NotConfigured`] component. A restricted profile starts
    /// with none allowed; the native profile (`None`) leaves resolution to the
    /// registry.
    pub fn with_component_schemes<I, S>(mut self, schemes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.component_schemes = Some(schemes.into_iter().map(Into::into).collect());
        self
    }

    /// Restrict the `from` URI of a route to these consumer schemes. A
    /// restricted profile starts with none allowed, so a host must say which
    /// ingress it serves; this is separate from [`Self::with_component_schemes`]
    /// so that serving `http:` ingress does not also allow `http:` egress.
    pub fn with_consumer_schemes<I, S>(mut self, schemes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.consumer_schemes = Some(schemes.into_iter().map(Into::into).collect());
        self
    }

    /// The profile name used in diagnostics.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether `capability` is available, and if not, why.
    pub fn availability(&self, capability: Capability) -> Result<(), (Unavailability, String)> {
        match &self.policy {
            Policy::OpenWorld { unavailable } => match unavailable.get(&capability) {
                Some(entry) => Err(entry.clone()),
                None => Ok(()),
            },
            Policy::Allowlist { provided, absent } => {
                if provided.contains(&capability) {
                    Ok(())
                } else {
                    Err(absent.get(&capability).cloned().unwrap_or_else(|| {
                        (
                            Unavailability::NotConfigured,
                            "not provided by this profile".to_string(),
                        )
                    }))
                }
            }
        }
    }
}

impl Default for ExecutionProfile {
    fn default() -> Self {
        Self::native()
    }
}

// ───────────────────────────── the collector ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
enum NeedKind {
    Capability(Capability),
    Component(String),
    Consumer(String),
    Unclassified(String),
    Named(ExtensionKind, String),
}

#[derive(Debug, Clone)]
struct Need {
    location: String,
    kind: NeedKind,
    needed_for: &'static str,
}

struct Collect {
    needs: Vec<Need>,
}

/// Languages whose behaviour is known to this crate.
const PURE_LANGUAGES: [&str; 3] = ["simple", "jsonpath", "xpath"];
const BLOCKING_LANGUAGES: [&str; 4] = ["rhai", "js", "javascript", "minijinja"];

impl Collect {
    fn cap(&mut self, location: &str, step: &str, c: Capability, needed_for: &'static str) {
        self.needs.push(Need {
            location: format!("{location}.{step}"),
            kind: NeedKind::Capability(c),
            needed_for,
        });
    }

    fn unclassified(&mut self, location: &str, step: &str, what: &str, needed_for: &'static str) {
        self.needs.push(Need {
            location: format!("{location}.{step}"),
            kind: NeedKind::Unclassified(what.to_string()),
            needed_for,
        });
    }

    fn named(&mut self, location: &str, step: &str, kind: ExtensionKind, name: &str) {
        self.needs.push(Need {
            location: format!("{location}.{step}"),
            kind: NeedKind::Named(kind, name.to_string()),
            needed_for: "named extension",
        });
    }

    fn declared(
        &mut self,
        location: &str,
        step: &str,
        requirements: &Requirements,
        what: &str,
        needed_for: &'static str,
    ) {
        match requirements {
            Requirements::Declared(set) => {
                for c in set {
                    self.cap(location, step, *c, needed_for);
                }
            }
            _ => self.unclassified(location, step, what, needed_for),
        }
    }

    fn uri(&mut self, location: &str, step: &str, uri: &str, needed_for: &'static str) {
        let scheme = uri.split([':', '?']).next().unwrap_or_default();
        self.needs.push(Need {
            location: format!("{location}.{step}"),
            kind: NeedKind::Component(scheme.to_string()),
            needed_for,
        });
    }

    fn consumer(&mut self, uri: &str) {
        let scheme = uri.split([':', '?']).next().unwrap_or_default();
        self.needs.push(Need {
            location: "from".to_string(),
            kind: NeedKind::Consumer(scheme.to_string()),
            needed_for: "route consumer",
        });
    }

    fn expression(&mut self, location: &str, step: &str, expr: &LanguageExpressionDef) {
        let lang = expr.language.as_str();
        if PURE_LANGUAGES.contains(&lang) {
            if lang == "simple" && expr.source.contains("date:") {
                self.cap(
                    location,
                    step,
                    Capability::WallClock,
                    "Simple date function",
                );
            }
        } else if BLOCKING_LANGUAGES.contains(&lang) {
            self.cap(
                location,
                step,
                Capability::BlockingExecution,
                "script language runs on a blocking worker",
            );
        } else {
            self.named(location, step, ExtensionKind::Language, lang);
        }
    }

    fn value(&mut self, location: &str, step: &str, value: &ValueSourceDef) {
        if let ValueSourceDef::Expression(expr) = value {
            self.expression(location, step, expr);
        }
    }

    fn error_handler(&mut self, handler: &ErrorHandlerConfig, location: &str) {
        if let Some(uri) = &handler.dlc_uri {
            self.uri(location, "dead_letter_channel", uri, "dead letter channel");
        }
        for (i, policy) in handler.policies.iter().enumerate() {
            let at = format!("{location}.policies[{i}]");
            if policy.retry.is_some() {
                self.cap(&at, "retry", Capability::AsyncSleep, "redelivery backoff");
            }
            if let Some(uri) = &policy.handled_by {
                self.uri(&at, "handled_by", uri, "exception handler endpoint");
            }
        }
    }

    fn steps(&mut self, steps: &[BuilderStep], location: &str) {
        for (i, step) in steps.iter().enumerate() {
            self.step(step, &format!("{location}[{i}]"));
        }
    }

    fn step(&mut self, step: &BuilderStep, at: &str) {
        match step {
            // ── No host requirement ──
            BuilderStep::Stop
            | BuilderStep::Log { .. }
            | BuilderStep::DeclarativeRemoveHeader { .. }
            | BuilderStep::Metric { .. } => {}

            // ── Message expressions: the language decides ──
            BuilderStep::DeclarativeLog { message, .. } => self.value(at, "log", message),
            BuilderStep::DeclarativeThrow { message, .. } => {
                if let Some(message) = message {
                    self.value(at, "throw", message);
                }
            }

            // ── Per-instance counters ──
            BuilderStep::Sampling { .. } => {
                self.cap(
                    at,
                    "sampling",
                    Capability::InstanceLocalState,
                    "sample counter",
                );
            }

            // ── Pre-built processors ──
            BuilderStep::Processor(_) => {
                self.unclassified(
                    at,
                    "processor",
                    "pre-built processor",
                    "pre-built processor",
                );
            }
            BuilderStep::Classified(cp) => {
                self.declared(
                    at,
                    "processor",
                    cp.requirements(),
                    "pre-built processor",
                    "classified processor",
                );
            }
            BuilderStep::LayeredTo { uri, .. } => {
                self.unclassified(at, "layered_to", "layer factory", "layer factory");
                self.uri(at, "layered_to", uri, "send");
            }
            BuilderStep::Layered { steps, .. } => {
                self.unclassified(at, "layered", "layer factory", "layer factory");
                self.steps(steps, &format!("{at}.layered.steps"));
            }

            // ── Endpoints ──
            BuilderStep::To(uri) => self.uri(at, "to", uri, "send"),
            BuilderStep::WireTap { uri } => {
                self.cap(at, "wire_tap", Capability::DetachedTasks, "detached tap");
                self.uri(at, "wire_tap", uri, "tap target");
            }
            BuilderStep::Enrich {
                uri,
                strategy,
                timeout_ms,
            } => {
                self.uri(at, "enrich", uri, "enrich resource");
                if let Some(name) = strategy {
                    self.named(at, "enrich", ExtensionKind::Strategy, name);
                }
                if timeout_ms.is_some() {
                    self.cap(at, "enrich", Capability::AsyncSleep, "timeout");
                }
            }
            BuilderStep::PollEnrich {
                uri,
                strategy,
                timeout_ms,
            } => {
                self.uri(at, "poll_enrich", uri, "poll resource");
                if let Some(name) = strategy {
                    self.named(at, "poll_enrich", ExtensionKind::Strategy, name);
                }
                if timeout_ms.is_some() {
                    self.cap(at, "poll_enrich", Capability::AsyncSleep, "timeout");
                }
            }

            // ── Dynamic dispatch: the target is computed per exchange ──
            BuilderStep::DynamicRouter { .. } => {
                self.cap(
                    at,
                    "dynamic_router",
                    Capability::DynamicDispatch,
                    "run-time target",
                );
                self.cap(
                    at,
                    "dynamic_router",
                    Capability::MonotonicClock,
                    "iteration timing",
                );
                self.unclassified(at, "dynamic_router", "target closure", "target expression");
            }
            BuilderStep::DeclarativeDynamicRouter { expression, .. } => {
                self.cap(
                    at,
                    "dynamic_router",
                    Capability::DynamicDispatch,
                    "run-time target",
                );
                self.cap(
                    at,
                    "dynamic_router",
                    Capability::MonotonicClock,
                    "iteration timing",
                );
                self.expression(at, "dynamic_router", expression);
            }
            BuilderStep::RoutingSlip { .. } => {
                self.cap(
                    at,
                    "routing_slip",
                    Capability::DynamicDispatch,
                    "run-time target",
                );
                self.unclassified(at, "routing_slip", "target closure", "target expression");
            }
            BuilderStep::DeclarativeRoutingSlip { expression, .. } => {
                self.cap(
                    at,
                    "routing_slip",
                    Capability::DynamicDispatch,
                    "run-time target",
                );
                self.expression(at, "routing_slip", expression);
            }
            BuilderStep::RecipientList { config } => {
                self.cap(
                    at,
                    "recipient_list",
                    Capability::DynamicDispatch,
                    "run-time targets",
                );
                self.unclassified(
                    at,
                    "recipient_list",
                    "recipient closure",
                    "recipient expression",
                );
                if config.parallel {
                    self.cap(
                        at,
                        "recipient_list",
                        Capability::ParallelBranches,
                        "parallel",
                    );
                }
            }
            BuilderStep::DeclarativeRecipientList {
                expression,
                parallel,
                ..
            } => {
                self.cap(
                    at,
                    "recipient_list",
                    Capability::DynamicDispatch,
                    "run-time targets",
                );
                self.expression(at, "recipient_list", expression);
                if *parallel {
                    self.cap(
                        at,
                        "recipient_list",
                        Capability::ParallelBranches,
                        "parallel",
                    );
                }
            }

            // ── Time ──
            BuilderStep::Delay { .. } => {
                self.cap(at, "delay", Capability::AsyncSleep, "delay");
            }
            BuilderStep::Throttle { config, steps } => {
                self.cap(at, "throttle", Capability::MonotonicClock, "token refill");
                if matches!(config.strategy, ThrottleStrategy::Delay) {
                    self.cap(at, "throttle", Capability::AsyncSleep, "delay strategy");
                }
                self.cap(
                    at,
                    "throttle",
                    Capability::InstanceLocalState,
                    "token bucket (a rate limit per instance, not per deployment)",
                );
                self.steps(steps, &format!("{at}.throttle.steps"));
            }
            BuilderStep::LoadBalance { config, steps } => {
                if !matches!(config.strategy, LoadBalanceStrategy::Random) {
                    self.cap(
                        at,
                        "load_balance",
                        Capability::InstanceLocalState,
                        "rotation counter",
                    );
                }
                self.steps(steps, &format!("{at}.load_balance.steps"));
            }

            // ── Parallel fan-out ──
            BuilderStep::Split { config, steps } => {
                self.declared(
                    at,
                    "split",
                    config.expression_requirements(),
                    "split expression closure",
                    "split expression",
                );
                if matches!(config.aggregation, AggregationStrategy::Custom(_)) {
                    self.unclassified(at, "split", "aggregation closure", "aggregation");
                }
                if config.parallel {
                    self.cap(at, "split", Capability::ParallelBranches, "parallel");
                }
                self.steps(steps, &format!("{at}.split.steps"));
            }
            BuilderStep::DeclarativeSplit {
                expression,
                aggregation,
                parallel,
                steps,
                ..
            } => {
                self.expression(at, "split", expression);
                if matches!(aggregation, AggregationStrategy::Custom(_)) {
                    self.unclassified(at, "split", "aggregation closure", "aggregation");
                }
                if *parallel {
                    self.cap(at, "split", Capability::ParallelBranches, "parallel");
                }
                self.steps(steps, &format!("{at}.split.steps"));
            }
            BuilderStep::DeclarativeStreamSplit {
                stream_config,
                aggregation,
                steps,
                ..
            } => {
                if matches!(
                    stream_config.format,
                    StreamSplitFormat::Zip | StreamSplitFormat::Tar | StreamSplitFormat::TarGz
                ) {
                    self.cap(
                        at,
                        "stream_split",
                        Capability::BlockingExecution,
                        "archive decoding on a blocking worker",
                    );
                }
                if matches!(aggregation, AggregationStrategy::Custom(_)) {
                    self.unclassified(at, "stream_split", "aggregation closure", "aggregation");
                }
                self.steps(steps, &format!("{at}.stream_split.steps"));
            }
            BuilderStep::StreamSplit {
                aggregation, steps, ..
            } => {
                self.unclassified(
                    at,
                    "stream_split",
                    "split expression closure",
                    "split expression",
                );
                if matches!(aggregation, AggregationStrategy::Custom(_)) {
                    self.unclassified(at, "stream_split", "aggregation closure", "aggregation");
                }
                self.steps(steps, &format!("{at}.stream_split.steps"));
            }
            BuilderStep::Multicast { steps, config } => {
                if config.parallel {
                    self.cap(at, "multicast", Capability::ParallelBranches, "parallel");
                }
                if config.timeout.is_some() {
                    self.cap(at, "multicast", Capability::AsyncSleep, "branch timeout");
                }
                if matches!(config.aggregation, MulticastStrategy::Custom(_)) {
                    self.unclassified(at, "multicast", "aggregation closure", "aggregation");
                }
                self.steps(steps, &format!("{at}.multicast.steps"));
            }

            // ── Stateful across exchanges ──
            BuilderStep::Aggregate { config } => {
                self.cap(
                    at,
                    "aggregate",
                    Capability::BackgroundTasks,
                    "completion timers and queue sampling",
                );
                self.cap(at, "aggregate", Capability::MonotonicClock, "bucket age");
                self.cap(at, "aggregate", Capability::SharedState, "buckets");
                let closure_completion =
                    |c: &CompletionCondition| matches!(c, CompletionCondition::Predicate(_));
                let has_closure = match &config.completion {
                    CompletionMode::Single(c) => closure_completion(c),
                    CompletionMode::Any(list) => list.iter().any(closure_completion),
                    _ => true,
                };
                // Language-backed correlation and completion predicates are
                // evaluated through the language registry like any other
                // expression.
                if let CorrelationStrategy::Expression { expr, language } = &config.correlation {
                    self.expression(
                        at,
                        "aggregate",
                        &LanguageExpressionDef {
                            language: language.clone(),
                            source: expr.clone(),
                        },
                    );
                }
                let mut conditions: Vec<&CompletionCondition> = Vec::new();
                match &config.completion {
                    CompletionMode::Single(c) => conditions.push(c),
                    CompletionMode::Any(list) => conditions.extend(list.iter()),
                    _ => {}
                }
                for condition in conditions {
                    if let CompletionCondition::PredicateExpr { expr, language } = condition {
                        self.expression(
                            at,
                            "aggregate",
                            &LanguageExpressionDef {
                                language: language.clone(),
                                source: expr.clone(),
                            },
                        );
                    }
                }
                if has_closure
                    || matches!(config.correlation, CorrelationStrategy::Fn(_))
                    || matches!(
                        config.strategy,
                        camel_api::aggregator::AggregationStrategy::Custom(_)
                    )
                {
                    self.unclassified(
                        at,
                        "aggregate",
                        "completion, correlation or strategy closure",
                        "aggregation closures",
                    );
                }
            }
            BuilderStep::Resequence { .. } => {
                self.cap(
                    at,
                    "resequence",
                    Capability::BackgroundTasks,
                    "driver and gap timers",
                );
                self.cap(at, "resequence", Capability::SharedState, "ordering buffer");
            }
            BuilderStep::IdempotentConsumer {
                steps, expression, ..
            } => {
                self.expression(at, "idempotent_consumer", expression);
                self.cap(
                    at,
                    "idempotent_consumer",
                    Capability::SharedState,
                    "seen-key repository",
                );
                self.steps(steps, &format!("{at}.idempotent_consumer.steps"));
            }
            BuilderStep::ClaimCheck { key, .. } => {
                self.expression(at, "claim_check", key);
                self.cap(
                    at,
                    "claim_check",
                    Capability::SharedState,
                    "claim repository",
                );
            }
            BuilderStep::Cache { key, on_miss, .. } => {
                self.expression(at, "cache", key);
                self.cap(at, "cache", Capability::SharedState, "cache repository");
                self.cap(at, "cache", Capability::WallClock, "entry expiry");
                self.steps(on_miss, &format!("{at}.cache.on_miss"));
            }
            BuilderStep::CachePeekStale { key, .. } => {
                self.expression(at, "cache", key);
                self.cap(at, "cache", Capability::SharedState, "cache repository");
            }
            BuilderStep::CacheInvalidate {
                key, key_prefix, ..
            } => {
                for expr in [key, key_prefix].into_iter().flatten() {
                    self.expression(at, "cache", expr);
                }
                self.cap(at, "cache", Capability::SharedState, "cache repository");
            }
            BuilderStep::CacheClear { .. } | BuilderStep::CacheStats { .. } => {
                self.cap(at, "cache", Capability::SharedState, "cache repository");
            }
            BuilderStep::Transacted { steps, .. } => {
                self.cap(
                    at,
                    "transacted",
                    Capability::Transactions,
                    "interactive transaction",
                );
                self.steps(steps, &format!("{at}.transacted.steps"));
            }

            // ── Out of process, beans, scripts ──
            BuilderStep::DeclarativeFunction { .. } => {
                self.cap(at, "function", Capability::OutOfProcess, "function invoker");
            }
            BuilderStep::Bean { name, .. } => {
                self.named(at, "bean", ExtensionKind::Bean, name);
            }
            BuilderStep::Script { language, .. } => {
                self.expression(
                    at,
                    "script",
                    &LanguageExpressionDef {
                        language: language.clone(),
                        source: String::new(),
                    },
                );
            }
            BuilderStep::DeclarativeScript { expression } => {
                self.expression(at, "script", expression);
            }

            // ── Composition: check expressions, recurse ──
            BuilderStep::DeclarativeSetHeader { value, .. }
            | BuilderStep::DeclarativeSetHeaderIfAbsent { value, .. }
            | BuilderStep::DeclarativeSetBody { value }
            | BuilderStep::DeclarativeSetProperty {
                value_source: value,
                ..
            } => self.value(at, "set", value),
            BuilderStep::Validate { predicate } => self.expression(at, "validate", predicate),
            BuilderStep::Sort { expression, .. } => self.expression(at, "sort", expression),
            BuilderStep::DeclarativeFilter { predicate, steps } => {
                self.expression(at, "filter", predicate);
                self.steps(steps, &format!("{at}.filter.steps"));
            }
            BuilderStep::Filter { steps, .. } => {
                self.unclassified(at, "filter", "predicate closure", "filter predicate");
                self.steps(steps, &format!("{at}.filter.steps"));
            }
            BuilderStep::DeclarativeChoice { whens, otherwise } => {
                for (i, when) in whens.iter().enumerate() {
                    self.expression(at, "choice", &when.predicate);
                    self.steps(&when.steps, &format!("{at}.choice.when[{i}].steps"));
                }
                if let Some(steps) = otherwise {
                    self.steps(steps, &format!("{at}.choice.otherwise"));
                }
            }
            BuilderStep::Choice { whens, otherwise } => {
                for (i, when) in whens.iter().enumerate() {
                    self.unclassified(
                        at,
                        &format!("choice.when[{i}]"),
                        "predicate closure",
                        "when predicate",
                    );
                    self.steps(&when.steps, &format!("{at}.choice.when[{i}].steps"));
                }
                if let Some(steps) = otherwise {
                    self.steps(steps, &format!("{at}.choice.otherwise"));
                }
            }
            BuilderStep::Loop { config, steps } => {
                if matches!(config.mode, LoopMode::While(_)) {
                    self.unclassified(at, "loop", "while-predicate closure", "loop predicate");
                }
                self.steps(steps, &format!("{at}.loop.steps"));
            }
            BuilderStep::DeclarativeLoop {
                while_predicate,
                steps,
                ..
            } => {
                if let Some(p) = while_predicate {
                    self.expression(at, "loop", p);
                }
                self.steps(steps, &format!("{at}.loop.steps"));
            }
            BuilderStep::DeclarativeDoTry {
                try_steps,
                catch,
                finally,
            } => {
                self.steps(try_steps, &format!("{at}.do_try.try"));
                for (i, clause) in catch.iter().enumerate() {
                    if let Some(when) = &clause.when {
                        self.expression(at, "do_try", when);
                    }
                    self.steps(&clause.steps, &format!("{at}.do_try.catch[{i}]"));
                }
                if let Some(f) = finally {
                    if let Some(when) = &f.on_when {
                        self.expression(at, "do_try", when);
                    }
                    self.steps(&f.steps, &format!("{at}.do_try.finally"));
                }
            }
            BuilderStep::DoTry {
                try_steps,
                catches,
                finally,
            } => {
                self.steps(try_steps, &format!("{at}.do_try.try"));
                for (i, clause) in catches.iter().enumerate() {
                    if matches!(clause.matcher, CatchMatcher::Predicate(_))
                        || clause.on_when.is_some()
                    {
                        self.unclassified(
                            at,
                            &format!("do_try.catch[{i}]"),
                            "catch predicate closure",
                            "catch predicate",
                        );
                    }
                    self.steps(&clause.steps, &format!("{at}.do_try.catch[{i}]"));
                }
                if let Some(f) = finally {
                    if f.on_when.is_some() {
                        self.unclassified(
                            at,
                            "do_try.finally",
                            "finally predicate closure",
                            "finally predicate",
                        );
                    }
                    self.steps(&f.steps, &format!("{at}.do_try.finally"));
                }
            }
        }
    }
}

fn collect_route(route: &RouteDefinition) -> Vec<Need> {
    let mut c = Collect { needs: Vec::new() };
    c.consumer(route.from_uri());
    if let Some(uow) = route.unit_of_work_config() {
        for uri in [&uow.on_complete, &uow.on_failure].into_iter().flatten() {
            c.uri("unit_of_work", "hook", uri, "unit-of-work hook");
        }
    }
    c.steps(route.steps(), "steps");

    let mut has_extension_points = false;
    if let Some(handler) = route.error_handler_config() {
        c.error_handler(handler, "error_handler");
        has_extension_points |=
            !handler.policies.is_empty() || handler.policies.iter().any(|p| p.on_steps.is_some());
    }
    if let Some(cb) = route.circuit_breaker_config() {
        c.cap(
            "circuit_breaker",
            "circuit_breaker",
            Capability::MonotonicClock,
            "open/half-open windows",
        );
        c.cap(
            "circuit_breaker",
            "circuit_breaker",
            Capability::InstanceLocalState,
            "breaker state (per instance)",
        );
        has_extension_points |= cb.fallback.is_some();
        c.steps(route.circuit_breaker_fallback(), "circuit_breaker.fallback");
    }
    // The security policy runs on every exchange and the authenticator may
    // do I/O; both are code nobody classified unless the route declares it.
    has_extension_points |=
        route.security_policy_config().is_some() || route.security_authenticator().is_some();
    if has_extension_points {
        c.declared(
            "extensions",
            "extension_points",
            route.extension_requirements(),
            "error-handler matchers and handler processors, a pre-resolved circuit-breaker fallback, or the security policy and authenticator",
            "error-handler, circuit-breaker and security extension points",
        );
    }
    c.needs
}

// ───────────────────────────── the check ─────────────────────────────

fn check(
    route_id: &str,
    needs: Vec<Need>,
    profile: &ExecutionProfile,
) -> Result<(), CapabilityError> {
    let mut violations = Vec::new();
    let push = |violations: &mut Vec<CapabilityViolation>,
                need: &Need,
                requirement: Requirement,
                kind: Unavailability,
                reason: String| {
        violations.push(CapabilityViolation {
            route_id: route_id.to_string(),
            location: need.location.clone(),
            requirement,
            kind,
            reason,
            needed_for: need.needed_for,
        });
    };
    let unclassified = |violations: &mut Vec<CapabilityViolation>, need: &Need, what: &str| {
        if !profile.accept_unclassified {
            push(
                violations,
                need,
                Requirement::Unclassified(what.to_string()),
                Unavailability::NotConfigured,
                "restricted profiles reject extension points nobody classified".to_string(),
            );
        }
    };
    for need in &needs {
        match &need.kind {
            NeedKind::Capability(c) => {
                if let Err((kind, reason)) = profile.availability(*c) {
                    push(
                        &mut violations,
                        need,
                        Requirement::Capability(*c),
                        kind,
                        reason,
                    );
                }
            }
            NeedKind::Component(scheme) => {
                if let Some(allowed) = &profile.component_schemes
                    && !allowed.contains(scheme)
                {
                    push(
                        &mut violations,
                        need,
                        Requirement::Component(scheme.clone()),
                        Unavailability::NotConfigured,
                        format!(
                            "scheme not among the configured components {:?}",
                            allowed.iter().collect::<Vec<_>>()
                        ),
                    );
                }
            }
            NeedKind::Consumer(scheme) => {
                if let Some(allowed) = &profile.consumer_schemes
                    && !allowed.contains(scheme)
                {
                    push(
                        &mut violations,
                        need,
                        Requirement::Component(scheme.clone()),
                        Unavailability::NotConfigured,
                        format!(
                            "scheme not among the configured consumers {:?}",
                            allowed.iter().collect::<Vec<_>>()
                        ),
                    );
                }
            }
            NeedKind::Unclassified(what) => unclassified(&mut violations, need, what),
            NeedKind::Named(kind, name) => match profile.extensions.get(&(*kind, name.clone())) {
                Some(Requirements::Declared(set)) => {
                    for c in set {
                        if let Err((k, reason)) = profile.availability(*c) {
                            push(
                                &mut violations,
                                need,
                                Requirement::Capability(*c),
                                k,
                                reason,
                            );
                        }
                    }
                }
                _ => unclassified(&mut violations, need, &format!("{} '{name}'", kind.label())),
            },
        }
    }
    if violations.is_empty() {
        Ok(())
    } else {
        Err(CapabilityError {
            profile: profile.name.clone(),
            violations,
        })
    }
}

/// Validate one route (steps, error handlers, circuit breaker and its
/// fallback, endpoint URIs, extension points) against `profile`.
pub fn validate_route_capabilities(
    route: &RouteDefinition,
    profile: &ExecutionProfile,
) -> Result<(), CapabilityError> {
    check(route.route_id(), collect_route(route), profile)
}

/// Validate an error-handler configuration on its own (the controller's
/// global handler is not part of any one route definition). `declared`
/// states what its matchers and handler processors need; pass
/// [`Requirements::Unknown`] when nobody classified them.
pub fn validate_error_handler_capabilities(
    handler: &ErrorHandlerConfig,
    route_id: &str,
    declared: &Requirements,
    profile: &ExecutionProfile,
) -> Result<(), CapabilityError> {
    let mut c = Collect { needs: Vec::new() };
    c.error_handler(handler, "global_error_handler");
    if !handler.policies.is_empty() {
        c.declared(
            "extensions",
            "global_error_handler",
            declared,
            "error-handler matchers and handler processors",
            "error-handler extension points",
        );
    }
    check(route_id, c.needs, profile)
}
