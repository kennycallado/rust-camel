/// Internal runtime event contract used by domain/application/ports.
///
/// API-layer event types can map to this contract at crate boundaries.
/// Serde lives in the adapter ring (`runtime_event_record`), not on the entity
/// (ADR-0045 §4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeEvent {
    RouteRegistered { route_id: String },
    RouteStartRequested { route_id: String },
    RouteStarted { route_id: String },
    RouteFailed { route_id: String, error: String },
    RouteStopped { route_id: String },
    RouteSuspended { route_id: String },
    RouteResumed { route_id: String },
    RouteReloaded { route_id: String },
    RouteRemoved { route_id: String },
}

impl RuntimeEvent {
    /// Returns the identifier of the route affected by this lifecycle event.
    #[must_use]
    pub fn route_id(&self) -> &str {
        match self {
            Self::RouteRegistered { route_id }
            | Self::RouteStartRequested { route_id }
            | Self::RouteStarted { route_id }
            | Self::RouteFailed { route_id, .. }
            | Self::RouteStopped { route_id }
            | Self::RouteSuspended { route_id }
            | Self::RouteResumed { route_id }
            | Self::RouteReloaded { route_id }
            | Self::RouteRemoved { route_id } => route_id,
        }
    }
}
