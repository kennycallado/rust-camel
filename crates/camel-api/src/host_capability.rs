//! Neutral vocabulary for what a route needs from the host that runs it.
//!
//! This module owns the *words*: the [`HostCapability`] names, how a step
//! states what it needs ([`HostRequirements`]), the pairing of a pre-built
//! processor with that statement ([`ClassifiedProcessor`]), one rejected
//! requirement ([`HostCapabilityViolation`]), and the typed error a host
//! raises when a route needs something it does not provide
//! ([`HostCapabilityError`]). It has no knowledge of routes or of any
//! particular host. The walk over a route and the profile that answers "does
//! this host provide it" live in `camel-core`, which depends on this crate and
//! not the other way round.
//!
//! The key distinction is [`HostRequirements::Unknown`] versus
//! [`HostRequirements::none`]. A processor that is *declared* to need nothing
//! is a statement by its author. A processor whose needs were never stated is
//! unknown, and a restricted host rejects it by default.

use std::collections::BTreeSet;
use std::fmt;

use crate::processor::BoxProcessor;

/// Something a step may need from the host that runs it.
///
/// New host capabilities are never available by default in a restricted host:
/// a restricted profile lists what it provides, so a variant added here stays
/// unavailable until a host provides it deliberately.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum HostCapability {
    /// Reading a monotonic clock (`Instant::now`).
    MonotonicClock,
    /// Reading wall-clock time (`SystemTime::now`).
    WallClock,
    /// Sleeping or timing out asynchronously.
    AsyncSleep,
    /// Concurrent branches of one exchange.
    ParallelBranches,
    /// Tasks that outlive the call that started them.
    DetachedTasks,
    /// Long-lived background tasks (timers, drivers, samplers).
    BackgroundTasks,
    /// Blocking work on a thread pool or an OS thread.
    BlockingExecution,
    /// State visible to the requests served by one instance of the engine, and
    /// lost when that instance goes away (a process, or a Worker isolate).
    ///
    /// On a single native process this is simply "the process"; on a host that
    /// runs many short-lived instances it is a weaker promise than the step's
    /// author may assume, so a deployment must accept it explicitly.
    InstanceLocalState,
    /// State visible to every request whichever instance serves it, for as
    /// long as the deployment runs. Not required to survive a restart.
    SharedState,
    /// State that survives restarts and evictions.
    DurableState,
    /// Out-of-process execution.
    OutOfProcess,
    /// Interactive transactions across several awaits.
    Transactions,
    /// Targets chosen at run time, which load-time checks cannot see.
    DynamicDispatch,
}

impl HostCapability {
    /// Every host capability this version knows, in declaration order.
    ///
    /// A restricted host that provides none of these provides nothing; a test
    /// over this list is how a host proves a newly added host capability did
    /// not become available by accident. Keep it in step with the enum: the
    /// `all_matches_the_declaration_order` test stops compiling when a
    /// variant is added without an ordinal, and fails when `ALL` does not
    /// list every ordinal.
    pub const ALL: &'static [HostCapability] = &[
        Self::MonotonicClock,
        Self::WallClock,
        Self::AsyncSleep,
        Self::ParallelBranches,
        Self::DetachedTasks,
        Self::BackgroundTasks,
        Self::BlockingExecution,
        Self::InstanceLocalState,
        Self::SharedState,
        Self::DurableState,
        Self::OutOfProcess,
        Self::Transactions,
        Self::DynamicDispatch,
    ];
}

/// What a pre-built piece of a route needs from its host.
///
/// [`HostRequirements::Unknown`] is the default and is not the same as
/// "needs nothing": see the module documentation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum HostRequirements {
    /// Never classified. A restricted host rejects it.
    #[default]
    Unknown,
    /// Explicitly classified; the set may be empty.
    Declared(BTreeSet<HostCapability>),
}

impl HostRequirements {
    /// Unclassified (the safe default).
    #[must_use]
    pub const fn unknown() -> Self {
        Self::Unknown
    }

    /// Declared to need nothing from the host.
    #[must_use]
    pub const fn none() -> Self {
        Self::Declared(BTreeSet::new())
    }

    /// Declared to need exactly these host capabilities.
    #[must_use]
    pub fn of(capabilities: impl IntoIterator<Item = HostCapability>) -> Self {
        Self::Declared(capabilities.into_iter().collect())
    }

    /// Whether the requirements were never classified.
    #[must_use]
    pub const fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown)
    }

    /// The declared host capabilities, or `None` when unknown.
    #[must_use]
    pub fn capabilities(&self) -> Option<&BTreeSet<HostCapability>> {
        match self {
            Self::Unknown => None,
            Self::Declared(set) => Some(set),
        }
    }

    /// Combine two sets of requirements. Unknown absorbs everything: a part
    /// that is not understood makes the whole not understood.
    #[must_use]
    pub fn union(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Declared(a), Self::Declared(b)) => Self::Declared(a.union(b).copied().collect()),
            _ => Self::Unknown,
        }
    }
}

/// A pre-built processor together with a statement of what it needs from the
/// host that runs it.
///
/// [`OpaqueProcessor`](crate::processor::OpaqueProcessor) says nothing about
/// its contents, so a restricted host has to treat it as unknown. A
/// `ClassifiedProcessor` is built by code that knows what the processor does (a
/// built-in lowering, or an author who vouches for a custom one) and records
/// its [`HostRequirements`] here.
///
/// [`HostRequirements::none`] means "needs nothing"; it is a claim by the
/// constructor and is only as trustworthy as that constructor, so classify at
/// the boundary that creates the processor, not downstream.
#[derive(Clone)]
pub struct ClassifiedProcessor {
    processor: BoxProcessor,
    requirements: HostRequirements,
}

impl ClassifiedProcessor {
    /// Pair a processor with its declared requirements.
    #[must_use]
    pub fn new(processor: BoxProcessor, requirements: HostRequirements) -> Self {
        Self {
            processor,
            requirements,
        }
    }

    /// A processor declared to need nothing from the host.
    #[must_use]
    pub fn pure(processor: BoxProcessor) -> Self {
        Self::new(processor, HostRequirements::none())
    }

    /// What the processor was declared to need.
    #[must_use]
    pub fn requirements(&self) -> &HostRequirements {
        &self.requirements
    }

    /// The wrapped processor.
    #[must_use]
    pub fn processor(&self) -> &BoxProcessor {
        &self.processor
    }

    /// Take the wrapped processor, dropping the classification.
    #[must_use]
    pub fn into_inner(self) -> BoxProcessor {
        self.processor
    }
}

impl fmt::Debug for ClassifiedProcessor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BoxProcessor(..) needs {:?}", self.requirements)
    }
}

/// What a violation is about.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HostRequirement {
    /// A host capability the step needs.
    Capability(HostCapability),
    /// An endpoint scheme the deployment has not configured.
    Component(String),
    /// An extension point whose requirements were never classified.
    Unclassified(String),
}

/// Whose limit it is when something is unavailable.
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

/// One rejected requirement, located in the route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostCapabilityViolation {
    /// The route that contains the step.
    pub route_id: String,
    /// Path to the offending step, e.g. `steps[1].split.steps[0].delay`.
    pub location: String,
    /// What is missing.
    pub requirement: HostRequirement,
    /// Whose limit it is.
    pub kind: Unavailability,
    /// The profile's stated reason.
    pub reason: String,
    /// Which part of the step needs it (`parallel`, `retry`, ...).
    pub needed_for: &'static str,
}

impl fmt::Display for HostCapabilityViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match &self.requirement {
            HostRequirement::Capability(c) => format!("host capability {c:?}"),
            HostRequirement::Component(s) => format!("component '{s}'"),
            HostRequirement::Unclassified(s) => format!("a classification of {s}"),
        };
        write!(
            f,
            "route '{}' at {}: {} needs {} ({}): {}",
            self.route_id, self.location, self.needed_for, what, self.kind, self.reason
        )
    }
}

/// Every violation found when a route was checked against a host profile.
///
/// This is the typed load-time failure: it travels inside
/// [`CamelError`](crate::CamelError), so a caller of route registration or
/// compilation can match on it instead of parsing text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostCapabilityError {
    /// Name of the profile the route was checked against.
    pub profile: String,
    /// Every violation found, in document order.
    pub violations: Vec<HostCapabilityViolation>,
}

impl fmt::Display for HostCapabilityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "route rejected by host profile '{}' ({} violation(s))",
            self.profile,
            self.violations.len()
        )?;
        for v in &self.violations {
            write!(f, "\n  - {v}")?;
        }
        Ok(())
    }
}

impl std::error::Error for HostCapabilityError {}

#[cfg(test)]
mod tests {
    use super::*;

    /// Declaration index of each variant. The match is exhaustive: adding a
    /// variant breaks compilation here until it is given the next index.
    fn ordinal(c: HostCapability) -> usize {
        match c {
            HostCapability::MonotonicClock => 0,
            HostCapability::WallClock => 1,
            HostCapability::AsyncSleep => 2,
            HostCapability::ParallelBranches => 3,
            HostCapability::DetachedTasks => 4,
            HostCapability::BackgroundTasks => 5,
            HostCapability::BlockingExecution => 6,
            HostCapability::InstanceLocalState => 7,
            HostCapability::SharedState => 8,
            HostCapability::DurableState => 9,
            HostCapability::OutOfProcess => 10,
            HostCapability::Transactions => 11,
            HostCapability::DynamicDispatch => 12,
        }
    }

    /// One more than the largest `ordinal`: update with the match above.
    const VARIANT_COUNT: usize = 13;

    #[test]
    fn all_matches_the_declaration_order() {
        assert_eq!(HostCapability::ALL.len(), VARIANT_COUNT);
        for (i, c) in HostCapability::ALL.iter().enumerate() {
            assert_eq!(ordinal(*c), i, "{c:?} is out of place in ALL");
        }
    }

    #[test]
    fn unknown_is_not_declared_empty() {
        assert_ne!(HostRequirements::unknown(), HostRequirements::none());
        assert!(HostRequirements::default().is_unknown());
        assert!(!HostRequirements::none().is_unknown());
        assert_eq!(
            HostRequirements::none().capabilities().map(BTreeSet::len),
            Some(0)
        );
    }

    #[test]
    fn union_is_absorbed_by_unknown() {
        let a = HostRequirements::of([HostCapability::AsyncSleep]);
        let b = HostRequirements::of([HostCapability::WallClock]);
        assert_eq!(
            a.union(&b),
            HostRequirements::of([HostCapability::AsyncSleep, HostCapability::WallClock])
        );
        assert!(a.union(&HostRequirements::unknown()).is_unknown());
        assert!(HostRequirements::unknown().union(&a).is_unknown());
        assert!(
            HostRequirements::unknown()
                .union(&HostRequirements::none())
                .is_unknown()
        );
        assert_eq!(
            HostRequirements::none().union(&HostRequirements::none()),
            HostRequirements::none()
        );
    }

    #[test]
    fn violation_display_names_host_capability() {
        let violation = HostCapabilityViolation {
            route_id: "orders".to_owned(),
            location: "steps[1].delay".to_owned(),
            requirement: HostRequirement::Capability(HostCapability::AsyncSleep),
            kind: Unavailability::AbsentFromBackend,
            reason: "this backend has no timer wheel".to_owned(),
            needed_for: "delay",
        };
        let text = violation.to_string();
        assert!(text.contains("host capability"), "{text}");
        assert!(text.contains("delay"), "{text}");
        assert!(text.contains("absent from the execution backend"), "{text}");
    }

    #[test]
    fn classified_processor_carries_requirements() {
        use crate::processor::{BoxProcessor, BoxProcessorExt};

        let processor = BoxProcessor::from_fn(|ex| async move { Ok(ex) });
        let pure = ClassifiedProcessor::pure(processor.clone());
        assert_eq!(pure.requirements(), &HostRequirements::none());

        let needs_sleep = ClassifiedProcessor::new(
            processor,
            HostRequirements::of([HostCapability::AsyncSleep]),
        );
        assert_eq!(
            needs_sleep.requirements(),
            &HostRequirements::of([HostCapability::AsyncSleep])
        );
    }

    #[test]
    fn host_capability_error_is_classified() {
        use crate::CamelError;

        let error = HostCapabilityError {
            profile: "worker".to_owned(),
            violations: Vec::new(),
        };
        let camel_error = CamelError::HostCapability(error);
        assert_eq!(camel_error.classify(), "host_capability");
        assert_eq!(camel_error.variant_name(), "HostCapability");
    }

    #[test]
    fn camel_error_from_host_capability_error() {
        use crate::CamelError;

        let err = HostCapabilityError {
            profile: "worker".to_owned(),
            violations: Vec::new(),
        };
        let e: CamelError = err.into();
        assert!(matches!(e, CamelError::HostCapability(_)));
        assert_eq!(e.classify(), "host_capability");
    }

    #[test]
    fn error_display_names_host_profile() {
        let violation = HostCapabilityViolation {
            route_id: "orders".to_owned(),
            location: "steps[1].delay".to_owned(),
            requirement: HostRequirement::Capability(HostCapability::AsyncSleep),
            kind: Unavailability::AbsentFromBackend,
            reason: "this backend has no timer wheel".to_owned(),
            needed_for: "delay",
        };
        let error = HostCapabilityError {
            profile: "worker".to_owned(),
            violations: vec![violation.clone()],
        };
        let text = error.to_string();
        assert!(
            text.starts_with("route rejected by host profile 'worker'"),
            "{text}"
        );
        assert!(text.contains(&violation.to_string()), "{text}");
    }
}
