use std::fmt;

use camel_api::{HostCapabilityError, TraceAttributeError};

/// Error type for lifecycle commands handled by the domain layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DomainError {
    /// An invalid state transition from `from` to `to`.
    InvalidTransition {
        /// The state the entity was in.
        from: String,
        /// The state the command attempted to reach.
        to: String,
    },
    /// An entity was not found: `id`.
    NotFound(String),
    /// An entity already exists: `id`.
    AlreadyExists(String),
    /// An invalid state: `msg`.
    InvalidState(String),
    /// A route was rejected by the host profile it was admitted under.
    ///
    /// Carried typed so the rejection crosses the domain and the registration
    /// port without being flattened into text.
    HostCapability(HostCapabilityError),
    /// A route declared invalid trace attributes.
    ///
    /// Carried typed so the grammar rejection crosses the domain and the
    /// registration port without being flattened into text.
    TraceAttribute(TraceAttributeError),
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
            DomainError::HostCapability(err) => write!(f, "{err}"),
            DomainError::TraceAttribute(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for DomainError {}
