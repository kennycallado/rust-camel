//! Neutral vocabulary for what a route needs from the host that runs it.
//!
//! This module owns only *words*: the [`Capability`] names, how a step states
//! what it needs ([`Requirements`]), and the typed error a host raises when a
//! route needs something it does not provide ([`CapabilityError`]). It has no
//! knowledge of routes, steps or hosts. The walk over a route and the
//! [`ExecutionProfile`](https://docs.rs/camel-core) that answers "does this host
//! provide it" live in `camel-core`, which depends on this crate and not the
//! other way round.
//!
//! The key distinction is [`Requirements::Unknown`] versus
//! [`Requirements::none`]. A processor that is *declared* to need nothing is a
//! statement by its author. A processor whose needs were never stated is
//! unknown, and a restricted host rejects it by default.

use std::collections::BTreeSet;
use std::fmt;

/// Something a step may need from the host that runs it.
///
/// New capabilities are never available by default in a restricted host: a
/// restricted profile lists what it provides, so a variant added here stays
/// unavailable until a host provides it deliberately.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Capability {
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

impl Capability {
    /// Every capability this version knows, in declaration order.
    ///
    /// A restricted host that provides none of these provides nothing; a test
    /// over this list is how a host proves a newly added capability did not
    /// become available by accident. Keep it in step with the enum: the
    /// `all_matches_the_declaration_order` test stops compiling when a
    /// variant is added without an ordinal, and fails when `ALL` does not
    /// list every ordinal.
    pub const ALL: &'static [Capability] = &[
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
/// [`Requirements::Unknown`] is the default and is not the same as
/// "needs nothing": see the module documentation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Requirements {
    /// Never classified. A restricted host rejects it.
    #[default]
    Unknown,
    /// Explicitly classified; the set may be empty.
    Declared(BTreeSet<Capability>),
}

impl Requirements {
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

    /// Declared to need exactly these capabilities.
    #[must_use]
    pub fn of(capabilities: impl IntoIterator<Item = Capability>) -> Self {
        Self::Declared(capabilities.into_iter().collect())
    }

    /// Whether the requirements were never classified.
    #[must_use]
    pub const fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown)
    }

    /// The declared capabilities, or `None` when unknown.
    #[must_use]
    pub fn capabilities(&self) -> Option<&BTreeSet<Capability>> {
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

/// What a violation is about.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Requirement {
    /// A host capability the step needs.
    Capability(Capability),
    /// An endpoint scheme the deployment has not configured.
    Component(String),
    /// An extension point whose requirements were never classified.
    Unclassified(String),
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
            Requirement::Unclassified(s) => format!("a classification of {s}"),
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
/// [`CamelError::Capability`](crate::CamelError::Capability), so a caller of
/// route registration or compilation can match on it instead of parsing text.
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Declaration index of each variant. The match is exhaustive: adding a
    /// variant breaks compilation here until it is given the next index.
    fn ordinal(c: Capability) -> usize {
        match c {
            Capability::MonotonicClock => 0,
            Capability::WallClock => 1,
            Capability::AsyncSleep => 2,
            Capability::ParallelBranches => 3,
            Capability::DetachedTasks => 4,
            Capability::BackgroundTasks => 5,
            Capability::BlockingExecution => 6,
            Capability::InstanceLocalState => 7,
            Capability::SharedState => 8,
            Capability::DurableState => 9,
            Capability::OutOfProcess => 10,
            Capability::Transactions => 11,
            Capability::DynamicDispatch => 12,
        }
    }

    /// One more than the largest `ordinal`: update with the match above.
    const VARIANT_COUNT: usize = 13;

    #[test]
    fn all_matches_the_declaration_order() {
        assert_eq!(Capability::ALL.len(), VARIANT_COUNT);
        for (i, c) in Capability::ALL.iter().enumerate() {
            assert_eq!(ordinal(*c), i, "{c:?} is out of place in ALL");
        }
    }

    #[test]
    fn unknown_is_not_declared_empty() {
        assert_ne!(Requirements::unknown(), Requirements::none());
        assert!(Requirements::default().is_unknown());
        assert!(!Requirements::none().is_unknown());
        assert_eq!(
            Requirements::none().capabilities().map(BTreeSet::len),
            Some(0)
        );
    }

    #[test]
    fn union_is_absorbed_by_unknown() {
        let a = Requirements::of([Capability::AsyncSleep]);
        let b = Requirements::of([Capability::WallClock]);
        assert_eq!(
            a.union(&b),
            Requirements::of([Capability::AsyncSleep, Capability::WallClock])
        );
        assert!(a.union(&Requirements::unknown()).is_unknown());
        assert!(
            Requirements::unknown()
                .union(&Requirements::none())
                .is_unknown()
        );
        assert_eq!(
            Requirements::none().union(&Requirements::none()),
            Requirements::none()
        );
    }
}
