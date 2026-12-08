//! ControllerComponentContext — a thin [`ComponentContext`] implementation used
//! inside [`DefaultRouteController`](super::route_controller::DefaultRouteController)
//! for endpoint resolution and observability during route compilation and startup.

use std::sync::Arc;

use camel_api::metrics::MetricsCollector;
use camel_api::{AsyncHealthCheck, ComponentMetricsLevers, InFlightGauge, PlatformService};
use camel_component_api::ComponentContext;
use camel_processor::aggregator::SharedLanguageRegistry;

use crate::health_registry::HealthCheckRegistry;
use crate::shared::components::domain::Registry;

/// A [`ComponentContext`] that delegates to the controller's registries.
pub(crate) struct ControllerComponentContext {
    registry: Arc<std::sync::Mutex<Registry>>,
    languages: SharedLanguageRegistry,
    metrics: Arc<dyn MetricsCollector>,
    platform_service: Arc<dyn PlatformService>,
    health_registry: Arc<HealthCheckRegistry>,
    route_id: Option<String>,
    /// Snapshot of the `[observability.metrics].components` levers at
    /// pipeline assembly — the production seam for
    /// [`RuntimeObservability::component_metrics`] (lever-gated family).
    component_metric_levers: ComponentMetricsLevers,
    /// Context-global accepted-not-completed gauge (drainclaim):
    /// `Some` on production paths whose `Arc<dyn RuntimeObservability>`
    /// reaches `create_producer`, so producers can mint `InFlightClaim`s.
    /// Default `None` keeps test-only contexts uncounted.
    in_flight: Option<Arc<InFlightGauge>>,
}

impl ControllerComponentContext {
    pub(crate) fn new(
        registry: Arc<std::sync::Mutex<Registry>>,
        languages: SharedLanguageRegistry,
        metrics: Arc<dyn MetricsCollector>,
        platform_service: Arc<dyn PlatformService>,
        health_registry: Arc<HealthCheckRegistry>,
        route_id: Option<String>,
        component_metric_levers: ComponentMetricsLevers,
    ) -> Self {
        Self {
            registry,
            languages,
            metrics,
            platform_service,
            health_registry,
            route_id,
            component_metric_levers,
            in_flight: None,
        }
    }

    /// Install the context-global accepted-not-completed gauge
    /// (drainclaim). Production construction sites chain this with the
    /// SAME `Arc<InFlightGauge>` the `CamelContext` exposes through
    /// `total_in_flight()`.
    pub(crate) fn with_in_flight(self, counter: Arc<InFlightGauge>) -> Self {
        let mut this = self;
        this.in_flight = Some(counter);
        this
    }
}

/// Boundary decision (rc-4bfnk): `shutdown_token` intentionally keeps the
/// trait's `None` default — no per-call token consumer is reachable through
/// this context. The only production callers of the trait method are wasm
/// `producer.rs:150` and `bean.rs:58` in `camel-component-wasm`, which
/// resolve from the registration-time slot-bound `RegistryComponentContext`
/// (see `camel-bundles` lib.rs:421-429 and `camel-cli` run.rs:385-393).
/// Snapshotting here would be dead code plus a stale-across-stop/start
/// hazard.
impl ComponentContext for ControllerComponentContext {
    fn resolve_component(&self, scheme: &str) -> Option<Arc<dyn camel_component_api::Component>> {
        self.registry.lock().ok()?.get(scheme)
    }

    fn resolve_language(&self, name: &str) -> Option<Arc<dyn camel_language_api::Language>> {
        self.languages
            .lock()
            .ok()?
            .get(name)
            .map(|entry| Arc::clone(entry.language()))
    }

    fn metrics(&self) -> Arc<dyn MetricsCollector> {
        Arc::clone(&self.metrics)
    }

    fn platform_service(&self) -> Arc<dyn PlatformService> {
        Arc::clone(&self.platform_service)
    }

    fn register_route_health_check(&self, route_id: &str, check: Arc<dyn AsyncHealthCheck>) {
        self.health_registry.register_for_route(route_id, check);
    }

    fn unregister_route_health_check(&self, route_id: &str) {
        self.health_registry.unregister_for_route(route_id);
    }

    fn route_id(&self) -> Option<&str> {
        self.route_id.as_deref()
    }

    fn component_metric_levers(&self) -> ComponentMetricsLevers {
        self.component_metric_levers.clone()
    }

    fn in_flight_counter(&self) -> Option<Arc<InFlightGauge>> {
        self.in_flight.clone()
    }
}

#[cfg(test)]
#[path = "controller_component_context_tests.rs"]
mod tests;
