//! Branch-set abstraction shared by the parallel EIPs (`split`, `multicast`,
//! `recipient_list`).
//!
//! A [`BranchSet`] hides how parallel branches are driven, as selected once by
//! the host through [`camel_api::branch_concurrency::current`].
//!
//! # Mode dispatch
//!
//! | Mode | Storage | Runtime requirement | Lineage |
//! | --- | --- | --- | --- |
//! | [`BranchConcurrency::Tasks`] | [`tokio::task::JoinSet`] | Requires an ambient Tokio runtime; with none, [`BranchSet::new`] returns a typed `CamelError::ProcessorError` naming `BranchConcurrency::Tasks` instead of panicking | A spawned task does NOT inherit the parent's task-locals; the branch reads a root chain |
//! | [`BranchConcurrency::Cooperative`] | [`futures::stream::FuturesUnordered`] of [`GuardedBranch`] | Works with no runtime present and never degrades to sequential execution | Branches poll on the calling task: task-locals are inherited, and each branch is wrapped in `child_chain` so it inherits its ancestors while sibling mutations stay isolated |
//!
//! Any future mode variant not known here is dispatched through the `Tasks`
//! arm.
//!
//! # Panic and disposal containment
//!
//! Under `Tasks`, Tokio contains panics and reports them through the
//! [`JoinError`] returned by `join_next`. Under `Cooperative`, branches are
//! polled on the calling task, so a panic out of a branch poll or a branch
//! destructor would otherwise escape into the caller. Every cooperative
//! branch is wrapped in a [`GuardedBranch`], which catches panics out of the
//! poll, maps them through the caller-supplied `on_panic` mapper, and disposes
//! of the completed or failed branch state under a separate `catch_unwind`.
//! Caught panic payloads are always forgotten — their `Drop` must never run,
//! because a payload with a panicking destructor would double-unwind.
//!
//! Disposal of a pending branch (drop or `abort_all`) is also contained: the
//! boxed branch future is dropped inside its own `catch_unwind`, and any
//! caught payload is forgotten.

use std::future::Future;
use std::panic::{self, AssertUnwindSafe};
use std::pin::Pin;
use std::task::{Context, Poll};

use camel_api::CamelError;
use camel_api::branch_concurrency::{self, BranchConcurrency};
use futures::stream::{FuturesUnordered, StreamExt};
use tokio::runtime::Handle;
use tokio::task::{JoinError, JoinSet};

/// A set of parallel branches driven in the host-selected concurrency mode.
///
/// See the [module documentation](self) for the mode dispatch table and the
/// containment contracts.
pub(crate) enum BranchSet<T> {
    /// Tokio tasks driven by a [`JoinSet`].
    Tasks(JoinSet<T>),
    /// Branches polled cooperatively on the calling task.
    Cooperative(FuturesUnordered<GuardedBranch<T>>),
}

impl<T: Send + 'static> BranchSet<T> {
    /// Build an empty branch set for the current host-selected mode.
    ///
    /// Under [`BranchConcurrency::Cooperative`] no runtime is needed. Under
    /// [`BranchConcurrency::Tasks`] (and any future variant) an ambient Tokio
    /// runtime is required; with none an error naming
    /// `BranchConcurrency::Tasks` is returned instead of panicking.
    pub(crate) fn new() -> Result<Self, CamelError> {
        match branch_concurrency::current() {
            BranchConcurrency::Cooperative => Ok(Self::Cooperative(FuturesUnordered::new())),
            // Tasks and any future host-selected mode with tasks semantics.
            _ => {
                if Handle::try_current().is_ok() {
                    Ok(Self::Tasks(JoinSet::new()))
                } else {
                    Err(CamelError::ProcessorError(
                        "parallel branches need a Tokio runtime under BranchConcurrency::Tasks; run the route inside a runtime or have the host select BranchConcurrency::Cooperative"
                            .into(),
                    ))
                }
            }
        }
    }

    /// Spawn one branch into the set.
    ///
    /// Under `Tasks` the plain `branch` future is spawned as a Tokio task and
    /// `on_panic` is unused: Tokio's native `JoinError` panic mapping remains
    /// untouched. Under `Cooperative` the branch is wrapped in `child_chain`
    /// (per-branch lineage: ancestors inherited, sibling mutations isolated)
    /// and guarded so poll and cleanup panics map through `on_panic`.
    pub(crate) fn spawn<F>(&mut self, branch: F, on_panic: impl FnOnce(&str) -> T + Send + 'static)
    where
        F: Future<Output = T> + Send + 'static,
    {
        match self {
            Self::Tasks(set) => {
                // Discard the AbortHandle; the set tracks the task.
                set.spawn(branch);
            }
            Self::Cooperative(set) => {
                let wrapped = branch_concurrency::child_chain(branch);
                set.push(GuardedBranch::new(Box::pin(wrapped), on_panic));
            }
        }
    }

    /// Wait for the next branch to finish, or `None` when the set is empty.
    pub(crate) async fn join_next(&mut self) -> Option<Result<T, JoinError>> {
        match self {
            Self::Tasks(set) => set.join_next().await,
            // Cooperative poll panics are already mapped into `T` by
            // `GuardedBranch`, so every completion is `Ok`.
            Self::Cooperative(set) => set.next().await.map(Ok),
        }
    }

    /// Abort or dispose of every remaining branch.
    ///
    /// Under `Tasks` this aborts the tasks. Under `Cooperative` it clears the
    /// set; each `GuardedBranch`'s `Drop` contains disposal panics.
    pub(crate) fn abort_all(&mut self) {
        match self {
            Self::Tasks(set) => set.abort_all(),
            Self::Cooperative(set) => set.clear(),
        }
    }
}

/// A cooperative branch future with panic containment.
///
/// The mapper stored in `on_panic` receives the raw downcast panic payload
/// message (not a [`CamelError`]). Every caught panic payload is forgotten:
/// dropping it could unwind a second time.
pub(crate) struct GuardedBranch<T> {
    future: Option<Pin<Box<dyn Future<Output = T> + Send>>>,
    // The two-option boxed shape is the point: both are erased trait objects.
    #[allow(clippy::type_complexity)]
    on_panic: Option<Box<dyn FnOnce(&str) -> T + Send>>,
}

impl<T> GuardedBranch<T> {
    /// Wrap `future` with a failure mapper for poll and cleanup panics.
    pub(crate) fn new(
        future: Pin<Box<dyn Future<Output = T> + Send>>,
        on_panic: impl FnOnce(&str) -> T + Send + 'static,
    ) -> Self {
        Self {
            future: Some(future),
            on_panic: Some(Box::new(on_panic)),
        }
    }
}

impl<T> Future for GuardedBranch<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        // `GuardedBranch` is `Unpin`: both fields are heap boxes, and a box
        // pointer is `Unpin` regardless of its pointee. Only the pinned inner
        // future must not move, and it never does.
        let this = self.get_mut();
        let Some(future) = this.future.as_mut() else {
            return Poll::Pending;
        };
        // Pinned reborrow: the `Option` stays installed while polling.
        let mut pinned = future.as_mut();
        let poll = panic::catch_unwind(AssertUnwindSafe(|| pinned.as_mut().poll(cx)));
        match poll {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(value)) => {
                // The future's inner state was destroyed inside the poll; the
                // leftover box may still panic on drop, so contain its
                // disposal. A panicking branch is a failed branch, even after
                // a `Ready` poll.
                if let Some(leftover) = this.future.take() {
                    match panic::catch_unwind(AssertUnwindSafe(move || drop(leftover))) {
                        Ok(()) => {}
                        Err(payload) => {
                            std::mem::forget(payload);
                            drop(value);
                            if let Some(mapper) = this.on_panic.take() {
                                return Poll::Ready(mapper("branch cleanup panicked"));
                            }
                            return Poll::Pending;
                        }
                    }
                }
                Poll::Ready(value)
            }
            Err(payload) => {
                // Extract an owned message BEFORE forgetting the payload:
                // the payload's Drop must never run, and may itself panic.
                let message = if let Some(s) = payload.downcast_ref::<&str>() {
                    (*s).to_owned()
                } else if let Some(s) = payload.downcast_ref::<String>() {
                    s.clone()
                } else {
                    "branch panicked".to_owned()
                };
                std::mem::forget(payload);
                // Contain leftover cleanup separately so a secondary cleanup
                // panic never replaces the original failure.
                if let Some(leftover) = this.future.take()
                    && let Err(second) =
                        panic::catch_unwind(AssertUnwindSafe(move || drop(leftover)))
                {
                    std::mem::forget(second);
                }
                if let Some(mapper) = this.on_panic.take() {
                    return Poll::Ready(mapper(message.as_str()));
                }
                Poll::Pending
            }
        }
    }
}

impl<T> Drop for GuardedBranch<T> {
    fn drop(&mut self) {
        if let Some(future) = self.future.take() {
            // Moving the `Pin<Box<..>>` is sound: the box is `Unpin`; only the
            // pinned inner future must not move, and moving the box pointer
            // leaves the heap-allocated future in place.
            if let Err(payload) = panic::catch_unwind(AssertUnwindSafe(move || drop(future))) {
                std::mem::forget(payload);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll};

    use camel_api::CamelError;
    use camel_api::branch_concurrency::{
        BranchConcurrency, ChainLineage, child_chain, current_chain, scope,
    };
    use futures::executor::block_on;
    use futures::stream::FuturesUnordered;

    use super::{BranchSet, GuardedBranch};

    struct PanicOnDrop;

    impl Drop for PanicOnDrop {
        fn drop(&mut self) {
            panic!("destructor panicked");
        }
    }

    struct PanicOnDropPayload;

    impl Drop for PanicOnDropPayload {
        fn drop(&mut self) {
            panic!("payload drop panicked");
        }
    }

    async fn panicking_branch() -> u32 {
        panic!("branch panicked on first poll");
    }

    struct ReadyWithPanickingDrop;

    impl Future for ReadyWithPanickingDrop {
        type Output = u32;

        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<u32> {
            Poll::Ready(7)
        }
    }

    impl Drop for ReadyWithPanickingDrop {
        fn drop(&mut self) {
            panic!("drop after ready");
        }
    }

    struct PendingWithPanickingGuard {
        _guard: PanicOnDrop,
    }

    impl Future for PendingWithPanickingGuard {
        type Output = u32;

        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<u32> {
            Poll::Pending
        }
    }

    #[test]
    fn branch_set_tasks_without_runtime_is_typed_error() {
        let result = block_on(scope(BranchConcurrency::Tasks, async {
            BranchSet::<()>::new()
        }));
        match result {
            Err(CamelError::ProcessorError(msg)) => {
                assert!(
                    msg.contains("BranchConcurrency::Tasks"),
                    "message must name BranchConcurrency::Tasks, got {msg:?}"
                );
            }
            Err(other) => panic!("expected ProcessorError, got {other:?}"),
            Ok(_) => panic!("Tasks without runtime must not succeed"),
        }
    }

    #[test]
    fn branch_set_cooperative_needs_no_runtime() {
        let result = block_on(scope(BranchConcurrency::Cooperative, async {
            BranchSet::<()>::new()
        }));
        assert!(result.is_ok(), "cooperative needs no runtime");
    }

    #[test]
    fn branch_set_cooperative_poll_panic_maps_through_on_panic() {
        let result = block_on(scope(BranchConcurrency::Cooperative, async {
            let mut set = BranchSet::<u32>::new().expect("cooperative needs no runtime");
            set.spawn(panicking_branch(), |_raw| 42);
            set.join_next().await // allow-test-wait: futures::executor::block_on has no Tokio runtime for timeout; deterministic in-memory join
        }));
        let value = result
            .expect("branch remains")
            .expect("cooperative join yields Ok");
        assert_eq!(value, 42);
    }

    #[test]
    fn branch_set_cooperative_ready_time_destructor_panic_maps_to_failure() {
        let result = block_on(scope(BranchConcurrency::Cooperative, async {
            let mut set = BranchSet::<u32>::new().expect("cooperative needs no runtime");
            set.spawn(
                async {
                    let _guard = PanicOnDrop;
                    7u32
                },
                |_raw| 99,
            );
            set.join_next().await // allow-test-wait: futures::executor::block_on has no Tokio runtime for timeout; deterministic in-memory join
        }));
        let value = result
            .expect("branch remains")
            .expect("cooperative join yields Ok");
        assert_eq!(value, 99);
    }

    #[test]
    fn branch_set_panicking_payload_drop_does_not_double_unwind() {
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let calls_in = std::sync::Arc::clone(&calls);
        let result = block_on(scope(BranchConcurrency::Cooperative, async move {
            let mut set = BranchSet::<u32>::new().expect("cooperative needs no runtime");
            set.spawn(
                async {
                    std::panic::panic_any(PanicOnDropPayload);
                },
                move |_raw| {
                    calls_in.fetch_add(1, Ordering::SeqCst);
                    55
                },
            );
            set.join_next().await // allow-test-wait: futures::executor::block_on has no Tokio runtime for timeout; deterministic in-memory join
        }));
        let value = result
            .expect("branch remains")
            .expect("cooperative join yields Ok");
        assert_eq!(value, 55);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn branch_set_ready_then_panicking_box_drop_maps_to_failure() {
        let result = block_on(async {
            let unordered = FuturesUnordered::new();
            unordered.push(GuardedBranch::new(
                Box::pin(ReadyWithPanickingDrop),
                |_raw| 99u32,
            ));
            let mut set = BranchSet::Cooperative(unordered);
            set.join_next().await // allow-test-wait: futures::executor::block_on has no Tokio runtime for timeout; deterministic in-memory join
        });
        let value = result
            .expect("branch remains")
            .expect("cooperative join yields Ok");
        assert_eq!(
            value, 99,
            "Ready value must be discarded when box cleanup panics"
        );
    }

    #[test]
    fn branch_set_cooperative_disposal_panic_is_contained() {
        block_on(scope(BranchConcurrency::Cooperative, async {
            let mut set = BranchSet::<u32>::new().expect("cooperative needs no runtime");
            set.spawn(
                PendingWithPanickingGuard {
                    _guard: PanicOnDrop,
                },
                |_raw| 0,
            );
            set.abort_all();
        }));
    }

    #[test]
    fn branch_set_cooperative_inherits_lineage_ancestors_only() {
        let (parent, children): (ChainLineage, Vec<ChainLineage>) = block_on(scope(
            BranchConcurrency::Cooperative,
            child_chain(async {
                let parent = current_chain();
                let mut set =
                    BranchSet::<ChainLineage>::new().expect("cooperative needs no runtime");
                for _ in 0..2 {
                    set.spawn(async { current_chain() }, |_raw| current_chain());
                }
                let mut children = Vec::new();
                for _ in 0..2 {
                    let joined = set
                        .join_next()
                        .await // allow-test-wait: futures::executor::block_on has no Tokio runtime for timeout; deterministic in-memory join
                        .expect("branch remains")
                        .expect("cooperative join yields Ok");
                    children.push(joined);
                }
                (parent, children)
            }),
        ));
        let first = &children[0];
        let second = &children[1];
        assert_ne!(first, &parent);
        assert_ne!(second, &parent);
        assert!(first.covers(&parent), "child must cover its ancestor");
        assert!(second.covers(&parent), "child must cover its ancestor");
        assert_ne!(first, second, "siblings must diverge");
        assert!(!first.covers(second));
        assert!(!second.covers(first));
    }
}
