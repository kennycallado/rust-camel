//! Host-selected branch execution mode and branch-chain lineage for parallel
//! EIPs (`split`, `multicast`, `recipient_list`).
//!
//! [`BranchConcurrency`] is chosen once by the host and carried to the
//! parallel EIPs as a task-local read at branch-set construction. The mode is
//! **never inferred from the presence of an ambient Tokio runtime**: a runtime
//! being present does not decide how branches run.
//!
//! | Behaviour | [`BranchConcurrency::Tasks`] (default) | [`BranchConcurrency::Cooperative`] |
//! | --- | --- | --- |
//! | Runtime requirement | Requires an ambient Tokio runtime; with none, the EIP returns a typed `CamelError::ProcessorError` naming `BranchConcurrency::Tasks` instead of panicking | Runs with no runtime present and never degrades to sequential execution |
//! | Inheritance | Each branch is a spawned Tokio task: task-locals (`CANCEL_TOKEN`, `DISPATCH_CANCEL`, `BLOCK_SESSION`, the direct-call inline guard, the branch mode and the chain lineage) are NOT inherited; a spawned branch reads `Tasks` and a root lineage | All branches are polled on the calling task: task-locals ARE inherited (including cancellation state, `BLOCK_SESSION`, the inline guard, the mode and the caller's chain lineage) |
//! | CPU parallelism | Branches may run in parallel across runtime worker threads | No CPU parallelism: all branches are polled together from the calling task; during a branch poll that does not yield, no sibling branch is polled (async concurrency is preserved at yield points) |
//! | Ordering | `split` and `multicast` aggregate results follow branch index; `recipient_list` results follow completion order | Same: `split` and `multicast` aggregate results follow branch index; `recipient_list` results follow completion order |
//! | Early termination | Per EIP: `split`/`multicast` Stop gate skips branches not yet started while running branches finish, lowest branch index wins, and a failed branch does not close the gate; `recipient_list` with `stop_on_exception` returns at the first observed failure (error or contained panic) and cancels the remaining recipients | Same per-EIP contract as `Tasks` |
//! | Drop / cancellation | Dropping the run future cancels the branches; panics are contained by Tokio tasks and mapped to a failed branch/recipient | Dropping the run future cancels the branches; cooperative branch completion and disposal are panic-safe: a panic in a pending branch's destructor does not escape or replace the primary failure, and a panic out of a branch poll is caught at the branch-set boundary and surfaced as the same failed branch/recipient shape |
//!
//! The module also carries the branch-chain lineage ([`ChainLineage`],
//! [`current_chain`], [`child_chain`]) used by the direct-call inline guard:
//! each fork installs a child lineage (the parent's slice plus one process-wide
//! monotonic id), and [`ChainLineage::covers`] reports ancestor-or-self
//! membership so overlapping cooperative siblings diverge while ancestor hops
//! remain cycle errors.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// How a parallel EIP runs its branches.
///
/// Selected once by the host through an independent setting and carried to
/// the EIP through [`scope`]; the mode is never inferred from the ambient
/// Tokio runtime. See the [module documentation](self) for the full behaviour
/// table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum BranchConcurrency {
    /// Each branch runs as a spawned Tokio task (default).
    #[default]
    Tasks,
    /// All branches are polled cooperatively from the calling task.
    Cooperative,
}

tokio::task_local! {
    static MODE: BranchConcurrency;
    static CHAIN: ChainLineage;
}

/// Process-global source of chain ids: monotonic, starting at 1.
static NEXT_CHAIN_ID: AtomicU64 = AtomicU64::new(1);

/// Shared empty root lineage returned when no chain is installed.
static ROOT_CHAIN: std::sync::LazyLock<ChainLineage> =
    std::sync::LazyLock::new(|| ChainLineage(Arc::from(Vec::<u64>::new())));

/// Return the branch execution mode installed for the current task.
///
/// Defaults to [`BranchConcurrency::Tasks`] when no [`scope`] is active,
/// including inside a spawned task.
#[must_use]
pub fn current() -> BranchConcurrency {
    MODE.try_with(|mode| *mode).unwrap_or_default()
}

/// Install `mode` as the branch execution mode for the duration of `fut`.
///
/// Task-local scoping works without a Tokio runtime (for example under
/// `futures::executor::block_on`), and a spawned task does not inherit the
/// installed value.
pub fn scope<F: Future>(mode: BranchConcurrency, fut: F) -> impl Future<Output = F::Output> {
    MODE.scope(mode, fut)
}

/// Identity of a fork in the branch-chain lineage.
///
/// The root lineage is an empty slice of ids. Each [`child_chain`] fork
/// appends one new process-wide monotonic id to its parent's slice, so
/// siblings diverge and descendants extend their ancestors. `Arc<[u64]>` makes
/// the value cheap to clone and `Send + Sync`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainLineage(Arc<[u64]>);

impl ChainLineage {
    /// Return `true` iff `hop` is a prefix of (or equal to) `self`:
    /// ancestor-or-self detection.
    #[must_use]
    pub fn covers(&self, hop: &ChainLineage) -> bool {
        let own: &[u64] = &self.0;
        let other: &[u64] = &hop.0;
        own.starts_with(other)
    }
}

/// Return the chain lineage installed for the current task.
///
/// Defaults to the root lineage (an empty slice) when no [`child_chain`] is
/// active, including inside a spawned task.
#[must_use]
pub fn current_chain() -> ChainLineage {
    CHAIN
        .try_with(ChainLineage::clone)
        .unwrap_or_else(|_| ROOT_CHAIN.clone())
}

/// Install a child chain lineage derived from the ambient [`current_chain`]
/// for the duration of `fut`.
///
/// The child slice is the parent slice plus one new id from a process-global
/// monotonic counter starting at 1. The parent is read when the returned
/// future is first polled, matching [`scope`]'s poll-time installation. A
/// spawned task does not inherit the installed lineage and reads the root.
pub async fn child_chain<F: Future>(fut: F) -> F::Output {
    let parent = current_chain();
    let mut ids = Vec::with_capacity(parent.0.len() + 1);
    ids.extend_from_slice(&parent.0);
    ids.push(NEXT_CHAIN_ID.fetch_add(1, Ordering::Relaxed));
    let child = ChainLineage(Arc::from(ids));
    CHAIN.scope(child, fut).await
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::{BranchConcurrency, ChainLineage, child_chain, current, current_chain, scope};

    tokio::task_local! {
        static MARK: u32;
    }

    #[test]
    fn defaults_to_tasks_and_scope_overrides() {
        assert_eq!(current(), BranchConcurrency::Tasks);
        let inside = block_on(scope(BranchConcurrency::Cooperative, async { current() }));
        assert_eq!(inside, BranchConcurrency::Cooperative);
        assert_eq!(current(), BranchConcurrency::Tasks);
    }

    #[test]
    fn scope_works_without_a_runtime() {
        let seen = block_on(MARK.scope(7u32, async { MARK.try_with(|m| *m).unwrap_or(0) }));
        assert_eq!(seen, 7);
    }

    #[test]
    fn child_chain_is_distinct_per_fork_and_covers_its_parent() {
        assert_send_sync::<ChainLineage>();
        let outer = current_chain();
        assert!(
            outer.0.is_empty(),
            "root chain must be empty, got {outer:?}"
        );

        let first = block_on(child_chain(async { current_chain() }));
        assert_ne!(first, outer);
        assert!(!outer.covers(&first));
        assert!(first.covers(&outer), "child must cover its ancestor");
        assert!(first.covers(&first), "a lineage must cover itself");
        assert_eq!(first.0.len(), outer.0.len() + 1);
        assert_eq!(&first.0[..outer.0.len()], &outer.0[..]);

        let (parent, nested, sibling_a, sibling_b) = block_on(child_chain(async {
            let parent = current_chain();
            let nested = child_chain(async { current_chain() }).await;
            let sibling_a = child_chain(async { current_chain() }).await;
            let sibling_b = child_chain(async { current_chain() }).await;
            (parent, nested, sibling_a, sibling_b)
        }));

        assert_ne!(parent, outer);
        assert_ne!(parent, first);
        assert!(parent.covers(&outer));
        assert!(first.covers(&outer));
        assert!(!parent.covers(&first));
        assert!(!first.covers(&parent));
        assert_eq!(parent.0.len(), outer.0.len() + 1);
        assert_eq!(&parent.0[..outer.0.len()], &outer.0[..]);

        assert!(nested.covers(&parent));
        assert!(nested.covers(&outer));
        assert!(
            !parent.covers(&nested),
            "ancestor must not cover descendants"
        );
        assert_eq!(nested.0.len(), parent.0.len() + 1);
        assert_eq!(&nested.0[..parent.0.len()], &parent.0[..]);
        assert_ne!(
            nested.0[parent.0.len()],
            parent.0[outer.0.len()],
            "nested child must get a new id"
        );

        assert_ne!(sibling_a, sibling_b);
        assert_ne!(sibling_a, parent);
        assert_ne!(sibling_b, parent);
        assert_ne!(sibling_a, nested);
        assert_ne!(sibling_b, nested);
        assert!(!sibling_a.covers(&sibling_b));
        assert!(!sibling_b.covers(&sibling_a));
        for sibling in [&sibling_a, &sibling_b] {
            assert!(sibling.covers(&parent));
            assert!(sibling.covers(&outer));
            assert_eq!(sibling.0.len(), parent.0.len() + 1);
            assert_eq!(&sibling.0[..parent.0.len()], &parent.0[..]);
            assert_ne!(sibling.0[parent.0.len()], nested.0[parent.0.len()]);
        }
    }

    #[tokio::test]
    async fn spawned_task_does_not_inherit_mode_or_chain() {
        let (mode, chain) = scope(
            BranchConcurrency::Cooperative,
            child_chain(async {
                let handle = tokio::task::spawn(async { (current(), current_chain()) });
                tokio::time::timeout(std::time::Duration::from_secs(5), handle)
                    .await
                    .expect("spawned task completes within 5s")
                    .expect("spawned task completes")
            }),
        )
        .await;
        assert_eq!(mode, BranchConcurrency::Tasks);
        assert!(
            chain.0.is_empty(),
            "spawned task must read a root chain, got {chain:?}"
        );
        assert_eq!(chain, current_chain());
    }

    fn assert_send_sync<T: Send + Sync>() {}
}
