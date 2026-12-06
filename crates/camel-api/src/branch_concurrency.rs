//! How the parallel EIPs (split, multicast, recipient list) run their branches.
//!
//! The host chooses, once, and the choice is carried to the branches as a
//! task-local installed around each exchange the route runs. It is **not**
//! inferred from whether a Tokio runtime happens to be ambient: a runtime
//! being present says nothing about whether the host wants spawned tasks
//! (a current-thread runtime inside a Worker could be present and still be
//! the wrong place to spawn).
//!
//! | | [`Tasks`](BranchConcurrency::Tasks) (default) | [`Cooperative`](BranchConcurrency::Cooperative) |
//! |---|---|---|
//! | Execution | one spawned Tokio task per branch | all branches polled from the calling task |
//! | Without a Tokio runtime | the EIP fails with a typed error | works |
//! | Task-locals (cancel token, block session) | **not** inherited | inherited |
//! | CPU parallelism | yes (multi-thread runtime) | none; a CPU-bound branch delays its siblings |
//! | Branch panic | caught per branch (split, multicast, recipient list) and reported as a failed branch | same |
//! | Result order | split and multicast: the aggregate follows branch index; recipient list: completion order | same, per EIP |
//! | Early termination | split and multicast: after a `Stop`, branches that have not started are skipped (pre-start gate) and running ones finish; a failed branch does not close the gate. Recipient list: with `stop_on_exception` the first error returns at once and drops the remaining recipients | same, per EIP |
//! | Drop / cancellation | dropping the set aborts spawned branches | dropping the set drops unfinished branches |
//!
//! Native hosts never select anything: [`current`] defaults to
//! [`BranchConcurrency::Tasks`], which is the behaviour before this module
//! existed.

use std::future::Future;

/// How a host runs the branches of a parallel EIP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum BranchConcurrency {
    /// Spawn one Tokio task per branch. Requires an ambient runtime.
    #[default]
    Tasks,
    /// Poll all branches from the calling task. Needs no runtime.
    Cooperative,
}

tokio::task_local! {
    static MODE: BranchConcurrency;
}

/// The mode the host selected for the exchange running on this task, or
/// [`BranchConcurrency::Tasks`] when none was selected.
#[must_use]
pub fn current() -> BranchConcurrency {
    MODE.try_with(|m| *m).unwrap_or_default()
}

/// Run `fut` with `mode` selected for every parallel EIP inside it.
pub fn scope<F: Future>(mode: BranchConcurrency, fut: F) -> impl Future<Output = F::Output> {
    MODE.scope(mode, fut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_tasks_and_scope_overrides() {
        assert_eq!(current(), BranchConcurrency::Tasks);
        let seen =
            futures::executor::block_on(scope(BranchConcurrency::Cooperative, async { current() }));
        assert_eq!(seen, BranchConcurrency::Cooperative);
        assert_eq!(current(), BranchConcurrency::Tasks);
    }
}
