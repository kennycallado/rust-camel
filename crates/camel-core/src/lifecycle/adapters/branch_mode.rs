//! Carries the host-selected [`BranchConcurrency`] to the parallel EIPs of a
//! route.
//!
//! The parallel EIPs read the mode from a task-local, so something has to
//! install it around every exchange the route runs. This wrapper does that for
//! the compiled pipeline. It is only applied when the profile selects a mode
//! other than the default, so native pipelines are not wrapped at all.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use camel_api::branch_concurrency::{self, BranchConcurrency};
use camel_api::{BoxProcessor, CamelError, Exchange};
use tower::Service;

#[derive(Clone)]
pub(crate) struct BranchModeScope {
    inner: BoxProcessor,
    mode: BranchConcurrency,
}

impl BranchModeScope {
    pub(crate) fn wrap(inner: BoxProcessor, mode: BranchConcurrency) -> BoxProcessor {
        BoxProcessor::new(Self { inner, mode })
    }
}

impl Service<Exchange> for BranchModeScope {
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, exchange: Exchange) -> Self::Future {
        let fut = self.inner.call(exchange);
        Box::pin(branch_concurrency::scope(self.mode, fut))
    }
}
