//! Load-time execution-capability validation of a [`RouteDefinition`].
//!
//! A route is a plan; the host that runs it may lack things the plan assumes:
//! a clock, timers, detached tasks, threads, durable state. Instead of
//! discovering that with a panic on the first exchange, the host declares an
//! [`ExecutionProfile`] and [`validate_route_capabilities`] rejects the route
//! before it runs, naming the step, the missing capability and why it is
//! missing.
//!
//! Unavailability is classified so the diagnostic says whose limit it is:
//! [`Unavailability::AbsentFromTarget`] (the compilation target cannot do it),
//! [`Unavailability::AbsentFromBackend`] (the execution backend does not
//! provide it), [`Unavailability::NotConfigured`] (this deployment did not
//! enable it) and [`Unavailability::GuaranteeNotPreserved`] (it would run, but
//! not with the semantics the step promises).
//!
//! The walk matches every [`BuilderStep`] variant with no catch-all arm, like
//! `transacted_walk` and the unit-tier walk: a new variant is a compile error
//! here, never a silently unchecked step. Steps that cannot be inspected
//! (opaque processors and layers) and targets chosen at run time are
//! requirements of their own, so they never bypass validation.
//!
//! The native profile ([`ExecutionProfile::native`]) makes every capability
//! available, so validating against it never rejects and costs one tree walk.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use camel_api::CamelError;
use camel_api::LanguageExpressionDef;
use camel_api::declarative::ValueSourceDef;
use camel_api::error_handler::ErrorHandlerConfig;
use camel_api::splitter::StreamSplitFormat;

use crate::lifecycle::application::route_definition::{BuilderStep, RouteDefinition};

/// Something a step may need from the host that runs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Capability {
    /// Reading a monotonic clock (`Instant::now`).
    MonotonicClock,
    /// Reading wall-clock time (`SystemTime::now`).
    WallClock,
    /// Sleeping or timing out asynchronously.
    AsyncSleep,
    /// Concurrent branches of one exchange (spawned or cooperative).
    ParallelBranches,
    /// Tasks that outlive the call that started them (`wire_tap`).
    DetachedTasks,
    /// Long-lived background tasks (aggregate timers, resequencer driver).
    BackgroundTasks,
    /// Blocking work on a thread pool or OS thread (script engines, archive decoders).
    BlockingExecution,
    /// State that every request sees, whichever instance serves it.
    SharedState,
    /// Out-of-process execution (`function:`).
    OutOfProcess,
    /// Interactive transactions across several awaits.
    Transactions,
    /// Targets or steps chosen at run time, which load-time checks cannot see.
    DynamicDispatch,
    /// Steps built from closures or layers that cannot be inspected.
    OpaqueStep,
}

/// Why a capability is unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Unavailability {
    /// The compilation target cannot provide it.
    AbsentFromTarget,
    /// The execution backend does not provide it.
    AbsentFromBackend,
    /// This deployment has not configured it.
    NotConfigured,
    /// It would run, but the step's guarantees would not hold.
    GuaranteeNotPreserved,
}

impl fmt::Display for Unavailability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AbsentFromTarget => "absent from the compilation target",
            Self::AbsentFromBackend => "absent from the execution backend",
            Self::NotConfigured => "not configured for this deployment",
            Self::GuaranteeNotPreserved => "guarantee not preserved",
        })
    }
}

/// What the host that will run the routes provides.
#[derive(Debug, Clone)]
pub struct ExecutionProfile {
    name: String,
    unavailable: BTreeMap<Capability, (Unavailability, String)>,
    component_schemes: Option<BTreeSet<String>>,
}

impl ExecutionProfile {
    /// Everything available. Validation against this profile never rejects.
    pub fn native() -> Self {
        Self {
            name: "native".to_string(),
            unavailable: BTreeMap::new(),
            component_schemes: None,
        }
    }

    /// A single-threaded cooperative host with a JS-style clock and timers
    /// (for example a `wasm32-unknown-unknown` isolate). Clock, timers and
    /// cooperative parallel branches are available; threads, detached and
    /// background tasks, durable shared state, out-of-process execution and
    /// transactions are not, and dynamic or opaque steps are not provable.
    pub fn single_thread_cooperative() -> Self {
        Self::native()
            .named("single-thread-cooperative")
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
                Capability::SharedState,
                Unavailability::GuaranteeNotPreserved,
                "state lives in one instance and is lost on eviction",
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
            .without(
                Capability::OpaqueStep,
                Unavailability::GuaranteeNotPreserved,
                "closure-built steps cannot be inspected at load",
            )
    }

    /// Rename the profile (used in diagnostics).
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Mark a capability unavailable.
    pub fn without(
        mut self,
        capability: Capability,
        kind: Unavailability,
        reason: impl Into<String>,
    ) -> Self {
        self.unavailable.insert(capability, (kind, reason.into()));
        self
    }

    /// Mark a capability available again (a deployment that accepts it).
    pub fn with(mut self, capability: Capability) -> Self {
        self.unavailable.remove(&capability);
        self
    }

    /// Restrict endpoint URIs (`to`, `wire_tap`, `enrich`, DLC, ...) to these
    /// schemes. Any other scheme is a [`Unavailability::NotConfigured`]
    /// component. `None` (the default) leaves resolution to the registry.
    pub fn with_component_schemes<I, S>(mut self, schemes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.component_schemes = Some(schemes.into_iter().map(Into::into).collect());
        self
    }

    /// The profile name used in diagnostics.
    pub fn name(&self) -> &str {
        &self.name
    }

    fn lookup(&self, capability: Capability) -> Option<&(Unavailability, String)> {
        self.unavailable.get(&capability)
    }
}

impl Default for ExecutionProfile {
    fn default() -> Self {
        Self::native()
    }
}

/// What a violation is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Requirement {
    /// A host capability the step needs.
    Capability(Capability),
    /// An endpoint scheme the deployment has not configured.
    Component(String),
}

/// One rejected requirement, located in the route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityViolation {
    /// The route that contains the step.
    pub route_id: String,
    /// Path to the offending step, e.g. `steps[1].split.steps[0].delay`.
    pub location: String,
    /// What is missing.
    pub requirement: Requirement,
    /// Whose limit it is.
    pub kind: Unavailability,
    /// The profile's stated reason.
    pub reason: String,
    /// Which part of the step needs it (`parallel`, `retry`, ...).
    pub needed_for: &'static str,
}

impl fmt::Display for CapabilityViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match &self.requirement {
            Requirement::Capability(c) => format!("capability {c:?}"),
            Requirement::Component(s) => format!("component '{s}'"),
        };
        write!(
            f,
            "route '{}' at {}: {} needs {} ({}): {}",
            self.route_id, self.location, self.needed_for, what, self.kind, self.reason
        )
    }
}

/// All violations found in one route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityError {
    /// Name of the profile the route was checked against.
    pub profile: String,
    /// Every violation found, in document order.
    pub violations: Vec<CapabilityViolation>,
}

impl fmt::Display for CapabilityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "route rejected by execution profile '{}' ({} violation(s))",
            self.profile,
            self.violations.len()
        )?;
        for v in &self.violations {
            write!(f, "\n  - {v}")?;
        }
        Ok(())
    }
}

impl std::error::Error for CapabilityError {}

impl From<CapabilityError> for CamelError {
    fn from(e: CapabilityError) -> Self {
        CamelError::RouteError(e.to_string())
    }
}

/// Validate one route (steps, error handlers, circuit breaker and its
/// fallback, endpoint URIs) against `profile`.
pub fn validate_route_capabilities(
    route: &RouteDefinition,
    profile: &ExecutionProfile,
) -> Result<(), CapabilityError> {
    let mut walk = Walk {
        route_id: route.route_id(),
        profile,
        violations: Vec::new(),
    };
    walk.steps(route.steps(), "steps");
    if let Some(handler) = route.error_handler_config() {
        walk.error_handler(handler, "error_handler");
    }
    if let Some(cb) = route.circuit_breaker_config() {
        walk.need(
            "circuit_breaker",
            "circuit_breaker",
            Capability::MonotonicClock,
            "open/half-open windows",
        );
        walk.need(
            "circuit_breaker",
            "circuit_breaker",
            Capability::SharedState,
            "breaker state",
        );
        if cb.fallback.is_some() {
            walk.need(
                "circuit_breaker.fallback",
                "circuit_breaker",
                Capability::OpaqueStep,
                "pre-built fallback processor",
            );
        }
        walk.steps(route.circuit_breaker_fallback(), "circuit_breaker.fallback");
    }
    walk.finish()
}

/// Validate an error-handler configuration on its own (the controller's
/// global handler is not part of any one route definition).
pub fn validate_error_handler_capabilities(
    handler: &ErrorHandlerConfig,
    route_id: &str,
    profile: &ExecutionProfile,
) -> Result<(), CapabilityError> {
    let mut walk = Walk {
        route_id,
        profile,
        violations: Vec::new(),
    };
    walk.error_handler(handler, "global_error_handler");
    walk.finish()
}

struct Walk<'a> {
    route_id: &'a str,
    profile: &'a ExecutionProfile,
    violations: Vec<CapabilityViolation>,
}

impl Walk<'_> {
    fn finish(self) -> Result<(), CapabilityError> {
        if self.violations.is_empty() {
            Ok(())
        } else {
            Err(CapabilityError {
                profile: self.profile.name.clone(),
                violations: self.violations,
            })
        }
    }

    fn need(
        &mut self,
        location: &str,
        step: &str,
        capability: Capability,
        needed_for: &'static str,
    ) {
        if let Some((kind, reason)) = self.profile.lookup(capability) {
            self.violations.push(CapabilityViolation {
                route_id: self.route_id.to_string(),
                location: format!("{location}.{step}"),
                requirement: Requirement::Capability(capability),
                kind: *kind,
                reason: reason.clone(),
                needed_for,
            });
        }
    }

    fn uri(&mut self, location: &str, step: &str, uri: &str, needed_for: &'static str) {
        let scheme = uri.split([':', '?']).next().unwrap_or_default();
        if let Some(allowed) = &self.profile.component_schemes
            && !allowed.contains(scheme)
        {
            self.violations.push(CapabilityViolation {
                route_id: self.route_id.to_string(),
                location: format!("{location}.{step}"),
                requirement: Requirement::Component(scheme.to_string()),
                kind: Unavailability::NotConfigured,
                reason: format!(
                    "scheme not among the configured components {:?}",
                    allowed.iter().collect::<Vec<_>>()
                ),
                needed_for,
            });
        }
    }

    fn expression(&mut self, location: &str, step: &str, expr: &LanguageExpressionDef) {
        match expr.language.as_str() {
            "rhai" | "js" | "javascript" | "minijinja" => self.need(
                location,
                step,
                Capability::BlockingExecution,
                "script language runs on a blocking worker",
            ),
            "simple" if expr.source.contains("date:") => self.need(
                location,
                step,
                Capability::WallClock,
                "Simple date function",
            ),
            _ => {}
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
                self.need(&at, "retry", Capability::AsyncSleep, "redelivery backoff");
            }
            if let Some(uri) = &policy.handled_by {
                self.uri(&at, "handled_by", uri, "exception handler endpoint");
            }
            if policy.on_steps.is_some() {
                self.need(
                    &at,
                    "on_steps",
                    Capability::OpaqueStep,
                    "pre-built handler processor",
                );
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
            // ── Leaves with no host requirement ──
            BuilderStep::Stop
            | BuilderStep::Log { .. }
            | BuilderStep::DeclarativeLog { .. }
            | BuilderStep::DeclarativeRemoveHeader { .. }
            | BuilderStep::Bean { .. }
            | BuilderStep::Metric { .. }
            | BuilderStep::Sampling { .. }
            | BuilderStep::DeclarativeThrow { .. } => {}

            // ── Opaque: cannot be inspected ──
            BuilderStep::Processor(_) => {
                self.need(
                    at,
                    "processor",
                    Capability::OpaqueStep,
                    "pre-built processor",
                );
            }
            BuilderStep::LayeredTo { uri, .. } => {
                self.need(at, "layered_to", Capability::OpaqueStep, "layer factory");
                self.uri(at, "layered_to", uri, "send");
            }
            BuilderStep::Layered { steps, .. } => {
                self.need(at, "layered", Capability::OpaqueStep, "layer factory");
                self.steps(steps, &format!("{at}.layered.steps"));
            }

            // ── Endpoints ──
            BuilderStep::To(uri) => self.uri(at, "to", uri, "send"),
            BuilderStep::WireTap { uri } => {
                self.need(at, "wire_tap", Capability::DetachedTasks, "detached tap");
                self.uri(at, "wire_tap", uri, "tap target");
            }
            BuilderStep::Enrich {
                uri, timeout_ms, ..
            } => {
                self.uri(at, "enrich", uri, "enrich resource");
                if timeout_ms.is_some() {
                    self.need(at, "enrich", Capability::AsyncSleep, "timeout");
                }
            }
            BuilderStep::PollEnrich {
                uri, timeout_ms, ..
            } => {
                self.uri(at, "poll_enrich", uri, "poll resource");
                if timeout_ms.is_some() {
                    self.need(at, "poll_enrich", Capability::AsyncSleep, "timeout");
                }
            }

            // ── Dynamic dispatch: the target is computed per exchange ──
            BuilderStep::DynamicRouter { .. } | BuilderStep::DeclarativeDynamicRouter { .. } => {
                self.need(
                    at,
                    "dynamic_router",
                    Capability::DynamicDispatch,
                    "run-time target",
                );
                self.need(
                    at,
                    "dynamic_router",
                    Capability::MonotonicClock,
                    "iteration timing",
                );
            }
            BuilderStep::RoutingSlip { .. } | BuilderStep::DeclarativeRoutingSlip { .. } => {
                self.need(
                    at,
                    "routing_slip",
                    Capability::DynamicDispatch,
                    "run-time target",
                );
            }
            BuilderStep::RecipientList { config } => {
                self.need(
                    at,
                    "recipient_list",
                    Capability::DynamicDispatch,
                    "run-time targets",
                );
                if config.parallel {
                    self.need(
                        at,
                        "recipient_list",
                        Capability::ParallelBranches,
                        "parallel",
                    );
                }
            }
            BuilderStep::DeclarativeRecipientList { parallel, .. } => {
                self.need(
                    at,
                    "recipient_list",
                    Capability::DynamicDispatch,
                    "run-time targets",
                );
                if *parallel {
                    self.need(
                        at,
                        "recipient_list",
                        Capability::ParallelBranches,
                        "parallel",
                    );
                }
            }

            // ── Time ──
            BuilderStep::Delay { .. } => {
                self.need(at, "delay", Capability::AsyncSleep, "delay");
            }
            BuilderStep::Throttle { steps, .. } => {
                self.need(at, "throttle", Capability::MonotonicClock, "token refill");
                self.need(at, "throttle", Capability::AsyncSleep, "delay strategy");
                self.need(
                    at,
                    "throttle",
                    Capability::SharedState,
                    "rate across instances",
                );
                self.steps(steps, &format!("{at}.throttle.steps"));
            }

            // ── Parallel fan-out ──
            BuilderStep::Split { config, steps } => {
                if config.parallel {
                    self.need(at, "split", Capability::ParallelBranches, "parallel");
                }
                self.steps(steps, &format!("{at}.split.steps"));
            }
            BuilderStep::DeclarativeSplit {
                expression,
                parallel,
                steps,
                ..
            } => {
                self.expression(at, "split", expression);
                if *parallel {
                    self.need(at, "split", Capability::ParallelBranches, "parallel");
                }
                self.steps(steps, &format!("{at}.split.steps"));
            }
            BuilderStep::DeclarativeStreamSplit {
                stream_config,
                steps,
                ..
            } => {
                if matches!(
                    stream_config.format,
                    StreamSplitFormat::Zip | StreamSplitFormat::Tar | StreamSplitFormat::TarGz
                ) {
                    self.need(
                        at,
                        "stream_split",
                        Capability::BlockingExecution,
                        "archive decoding on a blocking worker",
                    );
                }
                self.steps(steps, &format!("{at}.stream_split.steps"));
            }
            BuilderStep::StreamSplit { steps, .. } => {
                self.steps(steps, &format!("{at}.stream_split.steps"));
            }
            BuilderStep::Multicast { steps, config } => {
                if config.parallel {
                    self.need(at, "multicast", Capability::ParallelBranches, "parallel");
                }
                if config.timeout.is_some() {
                    self.need(at, "multicast", Capability::AsyncSleep, "branch timeout");
                }
                self.steps(steps, &format!("{at}.multicast.steps"));
            }

            // ── Stateful across exchanges ──
            BuilderStep::Aggregate { .. } => {
                self.need(
                    at,
                    "aggregate",
                    Capability::BackgroundTasks,
                    "completion timers and queue sampling",
                );
                self.need(at, "aggregate", Capability::MonotonicClock, "bucket age");
                self.need(at, "aggregate", Capability::SharedState, "buckets");
            }
            BuilderStep::Resequence { .. } => {
                self.need(
                    at,
                    "resequence",
                    Capability::BackgroundTasks,
                    "driver and gap timers",
                );
                self.need(at, "resequence", Capability::SharedState, "ordering buffer");
            }
            BuilderStep::IdempotentConsumer {
                steps, expression, ..
            } => {
                self.expression(at, "idempotent_consumer", expression);
                self.need(
                    at,
                    "idempotent_consumer",
                    Capability::SharedState,
                    "seen-key repository",
                );
                self.steps(steps, &format!("{at}.idempotent_consumer.steps"));
            }
            BuilderStep::ClaimCheck { key, .. } => {
                self.expression(at, "claim_check", key);
                self.need(
                    at,
                    "claim_check",
                    Capability::SharedState,
                    "claim repository",
                );
            }
            BuilderStep::Cache { key, on_miss, .. } => {
                self.expression(at, "cache", key);
                self.need(at, "cache", Capability::SharedState, "cache repository");
                self.need(at, "cache", Capability::WallClock, "entry expiry");
                self.steps(on_miss, &format!("{at}.cache.on_miss"));
            }
            BuilderStep::CacheInvalidate { .. }
            | BuilderStep::CacheClear { .. }
            | BuilderStep::CacheStats { .. }
            | BuilderStep::CachePeekStale { .. } => {
                self.need(at, "cache", Capability::SharedState, "cache repository");
            }
            BuilderStep::Transacted { steps, .. } => {
                self.need(
                    at,
                    "transacted",
                    Capability::Transactions,
                    "interactive transaction",
                );
                self.steps(steps, &format!("{at}.transacted.steps"));
            }

            // ── Out of process / scripts ──
            BuilderStep::DeclarativeFunction { .. } => {
                self.need(at, "function", Capability::OutOfProcess, "function invoker");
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

            // ── Pure composition: validate expressions, recurse ──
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
                    self.steps(&when.steps, &format!("{at}.choice.when[{i}].steps"));
                }
                if let Some(steps) = otherwise {
                    self.steps(steps, &format!("{at}.choice.otherwise"));
                }
            }
            BuilderStep::LoadBalance { steps, .. } => {
                self.steps(steps, &format!("{at}.load_balance.steps"));
            }
            BuilderStep::Loop { steps, .. } => {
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
                    self.steps(&clause.steps, &format!("{at}.do_try.catch[{i}]"));
                }
                if let Some(f) = finally {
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
                    self.steps(&clause.steps, &format!("{at}.do_try.catch[{i}]"));
                }
                if let Some(f) = finally {
                    self.steps(&f.steps, &format!("{at}.do_try.finally"));
                }
            }
        }
    }
}
