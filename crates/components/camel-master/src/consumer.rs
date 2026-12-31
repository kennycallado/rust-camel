use std::sync::Arc;
use std::time::Duration;

use camel_api::{CamelError, MetricsCollector, PlatformService};
use camel_component_api::SecurityContext;
use camel_component_api::{Component, NetworkRetryPolicy};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub(crate) struct MasterConsumer {
    pub(crate) lock_name: String,
    pub(crate) delegate_uri: String,
    pub(crate) delegate_component: Arc<dyn Component>,
    pub(crate) metrics: Arc<dyn MetricsCollector>,
    pub(crate) platform_service: Arc<dyn PlatformService>,
    pub(crate) drain_timeout: Duration,
    pub(crate) reconnect: NetworkRetryPolicy,
    pub(crate) leadership_task: Option<JoinHandle<Result<(), CamelError>>>,
    pub(crate) result_rx: Option<tokio::sync::oneshot::Receiver<Result<(), String>>>,
    pub(crate) stop_token: Option<CancellationToken>,
    pub(crate) runtime: Arc<dyn camel_component_api::RuntimeObservability>,
    /// Forwarded route security context (master-security-forwarding): stored
    /// from `Consumer::set_security_context` and cloned into every delegate
    /// consumer created on leadership gain.
    pub(crate) security_context: Option<SecurityContext>,
    /// Per-fixture test observability (Task 1.3); cfg(test)-only.
    #[cfg(test)]
    pub(crate) observability: Arc<crate::tests::Observability>,
}

impl MasterConsumer {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        lock_name: String,
        delegate_uri: String,
        delegate_component: Arc<dyn Component>,
        metrics: Arc<dyn MetricsCollector>,
        platform_service: Arc<dyn PlatformService>,
        drain_timeout: Duration,
        reconnect: NetworkRetryPolicy,
        runtime: Arc<dyn camel_component_api::RuntimeObservability>,
    ) -> Self {
        Self {
            lock_name,
            delegate_uri,
            delegate_component,
            metrics,
            platform_service,
            drain_timeout,
            reconnect,
            leadership_task: None,
            result_rx: None,
            stop_token: None,
            runtime,
            security_context: None,
            #[cfg(test)]
            observability: Arc::new(crate::tests::Observability::default()),
        }
    }
}

pub(crate) enum DelegateState {
    Inactive,
    Active {
        run_token: CancellationToken,
        handle: JoinHandle<Result<(), CamelError>>,
        /// Handle to the epoch-stamping bridge task. Joined by `stop_delegate`
        /// within `drain_timeout`. Aborted on timeout to prevent detached
        /// tasks from sending stale exchanges.
        bridge_handle: Option<JoinHandle<()>>,
        /// Leader epoch this delegate was reconciled at (the value the
        /// epoch-stamping bridge carries). A `StartedLeading` delivery whose
        /// published epoch equals this stamp is an idempotent no-op; a
        /// differing epoch forces a full re-reconciliation. See ADR-0035.
        epoch: u64,
    },
}
