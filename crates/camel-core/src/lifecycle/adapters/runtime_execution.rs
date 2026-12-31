use async_trait::async_trait;

use camel_api::{CamelError, HealthStatus};

use crate::lifecycle::adapters::controller_actor::RouteControllerHandle;
use crate::lifecycle::application::RouteDefinition;
use crate::lifecycle::application::ports::{InFlightCountResult, RuntimeExecutionPort};
use crate::lifecycle::domain::DomainError;
/// Runtime side-effect adapter backed by the technical route controller.
#[derive(Clone)]
pub struct RuntimeExecutionAdapter {
    controller: RouteControllerHandle,
}

impl RuntimeExecutionAdapter {
    pub fn new(controller: RouteControllerHandle) -> Self {
        Self { controller }
    }
}

fn to_domain(e: CamelError) -> DomainError {
    match e {
        CamelError::HostCapability(err) => DomainError::HostCapability(err),
        CamelError::TraceAttribute(err) => DomainError::TraceAttribute(err),
        other => DomainError::InvalidState(other.to_string()),
    }
}

#[async_trait]
impl RuntimeExecutionPort for RuntimeExecutionAdapter {
    async fn register_route(&self, definition: RouteDefinition) -> Result<(), DomainError> {
        self.controller
            .add_route(definition)
            .await
            .map_err(to_domain)
    }

    async fn start_route(&self, route_id: &str) -> Result<(), DomainError> {
        self.controller
            .start_route(route_id)
            .await
            .map_err(to_domain)
    }

    async fn stop_route(
        &self,
        route_id: &str,
        stop_budget: Option<std::time::Duration>,
    ) -> Result<(), DomainError> {
        self.controller
            .stop_route_with_budget(route_id, stop_budget)
            .await
            .map_err(to_domain)
    }

    async fn suspend_route(&self, route_id: &str) -> Result<(), DomainError> {
        self.controller
            .suspend_route(route_id)
            .await
            .map_err(to_domain)
    }

    async fn resume_route(&self, route_id: &str) -> Result<(), DomainError> {
        self.controller
            .resume_route(route_id)
            .await
            .map_err(to_domain)
    }

    async fn reload_route(&self, route_id: &str) -> Result<(), DomainError> {
        self.controller
            .restart_route(route_id)
            .await
            .map_err(to_domain)
    }

    async fn remove_route(&self, route_id: &str) -> Result<(), DomainError> {
        self.controller
            .remove_route(route_id)
            .await
            .map_err(to_domain)
    }

    async fn in_flight_count(&self, route_id: &str) -> Result<InFlightCountResult, DomainError> {
        Ok(
            match self
                .controller
                .in_flight_count(route_id)
                .await
                .map_err(to_domain)?
            {
                Some(count) => InFlightCountResult::InFlightCount {
                    route_id: route_id.to_string(),
                    count,
                },
                None => InFlightCountResult::RouteNotFound {
                    route_id: route_id.to_string(),
                },
            },
        )
    }

    async fn list_endpoints(&self) -> Result<Vec<String>, DomainError> {
        self.controller.list_endpoints().await.map_err(to_domain)
    }

    async fn routes_for_endpoint(&self, uri: &str) -> Result<Vec<String>, DomainError> {
        self.controller
            .routes_for_endpoint(uri)
            .await
            .map_err(to_domain)
    }

    async fn health_check_endpoint(&self, uri: &str) -> Result<HealthStatus, DomainError> {
        self.controller
            .health_check_endpoint(uri)
            .await
            .map_err(to_domain)
    }
}

#[cfg(test)]
mod tests {
    use camel_api::HostCapability;
    use camel_api::HostCapabilityError;
    use camel_api::HostCapabilityViolation;
    use camel_api::HostRequirement;
    use camel_api::Unavailability;

    use crate::CamelError;
    use crate::lifecycle::domain::DomainError;

    /// The adapter is the registration crossing's first hop: flattening the
    /// typed rejection to `InvalidState(text)` here loses it before the
    /// domain even sees it.
    #[test]
    fn runtime_execution_keeps_the_variant_typed() {
        let typed = HostCapabilityError {
            profile: "worker".to_string(),
            violations: vec![HostCapabilityViolation {
                route_id: "r1".to_string(),
                location: "steps[0].delay".to_string(),
                requirement: HostRequirement::Capability(HostCapability::AsyncSleep),
                kind: Unavailability::AbsentFromBackend,
                reason: "no timers".to_string(),
                needed_for: "delay",
            }],
        };

        match super::to_domain(CamelError::HostCapability(typed.clone())) {
            DomainError::HostCapability(carried) => assert_eq!(carried, typed),
            other => panic!("host capability rejection was flattened: {other:?}"),
        }
    }
}
