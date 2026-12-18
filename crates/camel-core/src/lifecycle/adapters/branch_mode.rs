//! Carries the host-selected [`BranchConcurrency`] to the parallel EIPs of a
//! route.
//!
//! The parallel EIPs read the mode from a task-local, so something has to
//! install it around every exchange the route runs. This wrapper does that for
//! the compiled pipeline. It is applied at EVERY pipeline entry INCLUDING the
//! default mode (isolation precedence): a default pipeline never inherits an
//! enclosing cooperative scope. The spike's conditional skip for the default
//! mode is deliberately NOT reproduced.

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

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use camel_api::branch_concurrency::{self, BranchConcurrency};
    use camel_api::{BoxProcessor, BoxProcessorExt, Exchange, Message};
    use tower::Service;

    use super::BranchModeScope;

    fn recording_probe(slot: Arc<Mutex<Option<BranchConcurrency>>>) -> BoxProcessor {
        BoxProcessor::from_fn(move |exchange: Exchange| {
            let slot = Arc::clone(&slot);
            async move {
                *slot.lock().expect("probe slot") = Some(branch_concurrency::current());
                Ok(exchange)
            }
        })
    }

    async fn run_wrapped(
        wrap: impl FnOnce(BoxProcessor, BranchConcurrency) -> BoxProcessor,
        wrapped_mode: BranchConcurrency,
        ambient: BranchConcurrency,
    ) -> Option<BranchConcurrency> {
        let slot = Arc::new(Mutex::new(None));
        let mut wrapped = wrap(recording_probe(Arc::clone(&slot)), wrapped_mode);
        branch_concurrency::scope(ambient, async move {
            let _ = wrapped
                .call(Exchange::new(Message::new("probe")))
                .await
                .expect("probe call");
        })
        .await;
        *slot.lock().expect("probe slot")
    }

    #[tokio::test]
    async fn branch_mode_scope_installs_the_mode() {
        assert_eq!(
            run_wrapped(
                BranchModeScope::wrap,
                BranchConcurrency::Cooperative,
                BranchConcurrency::Tasks,
            )
            .await,
            Some(BranchConcurrency::Cooperative),
            "wrapper mode must override the ambient Tasks scope"
        );
        assert_eq!(
            run_wrapped(
                BranchModeScope::wrap,
                BranchConcurrency::Tasks,
                BranchConcurrency::Cooperative,
            )
            .await,
            Some(BranchConcurrency::Tasks),
            "wrapper mode must override the ambient Cooperative scope"
        );
    }

    #[tokio::test]
    async fn scoped_pipeline_public_helper_matches_wrapper() {
        assert_eq!(
            run_wrapped(
                crate::route::scoped_pipeline,
                BranchConcurrency::Cooperative,
                BranchConcurrency::Tasks,
            )
            .await,
            Some(BranchConcurrency::Cooperative),
            "scoped_pipeline mode must override the ambient Tasks scope"
        );
        assert_eq!(
            run_wrapped(
                crate::route::scoped_pipeline,
                BranchConcurrency::Tasks,
                BranchConcurrency::Cooperative,
            )
            .await,
            Some(BranchConcurrency::Tasks),
            "scoped_pipeline mode must override the ambient Cooperative scope"
        );
    }
}
