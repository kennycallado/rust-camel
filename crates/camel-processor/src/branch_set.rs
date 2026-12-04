//! Concurrent branch execution with or without a Tokio runtime.
//!
//! Parallel EIPs (split, multicast, recipient list) run their branches as
//! concurrent async work. Inside a Tokio runtime each branch is a spawned
//! task, exactly as before. With no runtime (for example a single-threaded
//! `wasm32` host), the branches are polled together from the calling task by
//! [`FuturesUnordered`] instead of panicking at the first spawn.
//!
//! The mode follows the ambient runtime: callers do not choose it, and native
//! behaviour is unchanged because native pipelines always run inside one.
//!
//! Observable differences in cooperative mode (documented, not hidden):
//! - branches run on the caller's task and inherit its task-locals (the
//!   cancel token), where spawned tasks do not;
//! - there is no preemption or CPU parallelism, so a CPU-bound branch delays
//!   its siblings; I/O-bound branches overlap as usual;
//! - a panicking branch unwinds through the caller instead of surfacing as a
//!   `JoinError`;
//! - dropping the set drops unfinished branches, which is the same
//!   cancel-on-drop guarantee `JoinSet` gives.

use std::future::Future;
use std::pin::Pin;

use futures::stream::{FuturesUnordered, StreamExt};
use tokio::task::{JoinError, JoinSet};

type CooperativeBranch<T> = Pin<Box<dyn Future<Output = T> + Send>>;

pub(crate) enum BranchSet<T> {
    Tasks(JoinSet<T>),
    Cooperative(FuturesUnordered<CooperativeBranch<T>>),
}

impl<T: Send + 'static> BranchSet<T> {
    pub(crate) fn new() -> Self {
        if tokio::runtime::Handle::try_current().is_ok() {
            Self::Tasks(JoinSet::new())
        } else {
            Self::Cooperative(FuturesUnordered::new())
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
