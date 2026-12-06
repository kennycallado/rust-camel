//! Concurrent branch execution, with the mode chosen by the host.
//!
//! Parallel EIPs (split, multicast, recipient list) run their branches as
//! concurrent async work. The host selects how with
//! [`camel_api::branch_concurrency::BranchConcurrency`]; this module only
//! reads that selection and never infers it from the ambient Tokio runtime.
//!
//! - `Tasks` (the default, and the only mode native pipelines use): each
//!   branch is a spawned task. Without an ambient runtime [`BranchSet::new`]
//!   returns a typed error instead of panicking at the first spawn.
//! - `Cooperative`: the branches are polled together from the calling task by
//!   [`FuturesUnordered`]. Works with no runtime at all.
//!
//! The full behavioural table (task-locals, panics, ordering, early
//! termination, cancellation) is in the [`camel_api::branch_concurrency`]
//! module documentation; `tests/cooperative_branches.rs` pins it for both
//! modes.

use std::future::Future;
use std::pin::Pin;

use camel_api::CamelError;
use camel_api::branch_concurrency::BranchConcurrency;
use futures::stream::{FuturesUnordered, StreamExt};
use tokio::task::{JoinError, JoinSet};

type CooperativeBranch<T> = Pin<Box<dyn Future<Output = T> + Send>>;

pub(crate) enum BranchSet<T> {
    Tasks(JoinSet<T>),
    Cooperative(FuturesUnordered<CooperativeBranch<T>>),
}

impl<T: Send + 'static> BranchSet<T> {
    /// Create a set in the mode the host selected for this exchange.
    ///
    /// Fails, without panicking, when the host selected `Tasks` but there is
    /// no Tokio runtime to spawn on: that is a host misconfiguration, and the
    /// message says so.
    pub(crate) fn new() -> Result<Self, CamelError> {
        match camel_api::branch_concurrency::current() {
            BranchConcurrency::Cooperative => Ok(Self::Cooperative(FuturesUnordered::new())),
            // `Tasks`, and any mode added later that this crate does not know.
            _ => {
                if tokio::runtime::Handle::try_current().is_ok() {
                    Ok(Self::Tasks(JoinSet::new()))
                } else {
                    Err(CamelError::ProcessorError(
                        "parallel branches need a Tokio runtime under BranchConcurrency::Tasks; \
                         run the route inside a runtime or have the host select \
                         BranchConcurrency::Cooperative"
                            .to_string(),
                    ))
                }
            }
        }
    }

    pub(crate) fn spawn<F>(&mut self, branch: F)
    where
        F: Future<Output = T> + Send + 'static,
    {
        match self {
            Self::Tasks(set) => {
                set.spawn(branch);
            }
            Self::Cooperative(set) => set.push(Box::pin(branch)),
        }
    }

    pub(crate) async fn join_next(&mut self) -> Option<Result<T, JoinError>> {
        match self {
            Self::Tasks(set) => set.join_next().await,
            Self::Cooperative(set) => set.next().await.map(Ok),
        }
    }

    pub(crate) fn abort_all(&mut self) {
        match self {
            Self::Tasks(set) => set.abort_all(),
            Self::Cooperative(set) => set.clear(),
        }
    }
}
