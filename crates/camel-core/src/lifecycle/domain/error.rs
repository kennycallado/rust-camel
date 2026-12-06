use std::fmt;

/// A failure of a route lifecycle command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DomainError {
    /// A lifecycle command is not allowed from the route's current state.
    InvalidTransition {
        /// State the route was in.
        from: String,
        /// State the command tried to reach.
        to: String,
    },
    /// No route with this id.
    NotFound(String),
    /// A route with this id is already registered.
    AlreadyExists(String),
    /// The operation failed for a reason carried as text.
    InvalidState(String),
    /// The host's execution profile rejected the route. Kept typed so the
    /// registration port does not flatten it into text.
    Capability(camel_api::capability::CapabilityError),
}

impl fmt::Display for DomainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DomainError::InvalidTransition { from, to } => {
                write!(f, "invalid transition: {from} -> {to}")
            }
            DomainError::NotFound(id) => write!(f, "not found: {id}"),
            DomainError::AlreadyExists(id) => write!(f, "already exists: {id}"),
            DomainError::InvalidState(msg) => write!(f, "invalid state: {msg}"),
            DomainError::Capability(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for DomainError {}
