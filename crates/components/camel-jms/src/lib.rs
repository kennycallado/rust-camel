//! JMS component for rust-camel — Apache ActiveMQ / Artemis bridge via Tower services.
//!
//! # Behavior changes (Phase B hardening)
//!
//! - **No automatic resend on transport errors** (breaking): Previously a send
//!   transport error triggered a channel refresh + automatic retry. The retry
//!   could duplicate non-idempotent writes. Now the channel is refreshed but
//!   the original error is returned to the caller. Callers that want retry
//!   semantics must implement it at the route level.
//! - **max_bridges enforcement is now race-free**: Concurrent `get_or_create_slot`
//!   calls are serialized during admission to prevent exceeding the configured
//!   limit.
//! - **Broker URLs are redacted in logs**: Userinfo (`user:pass@`) is replaced
//!   with `***@` before logging.

pub mod bundle;
pub mod component;
pub mod config;
pub mod consumer;
pub mod diagnostics;
pub mod headers;
pub mod health;
pub(crate) mod metadata;
pub mod producer;
#[cfg(feature = "otel")]
mod trace_context;

pub use bundle::JmsBundle;
pub use camel_bridge::process::BrokerType;
pub use component::{
    BRIDGE_TRANSPORT_ERROR_PREFIX, BridgeSlot, BridgeState, CapabilityRequirements, JmsBridgePool,
    JmsComponent, is_bridge_transport_error,
};
#[cfg(feature = "schema")]
pub use config::JmsPoolHealthConfig;
pub use config::default_bridge_cache_dir;
pub use config::{
    AcknowledgementMode, BrokerConfig, DestinationType, ExchangePattern, HealthBrokerProbeMode,
    JmsEndpointConfig, JmsPoolConfig, JmsTransactionMode,
};
pub use health::JmsHealthCheck;

/// Version of the Java bridge binary this crate is compatible with.
pub const BRIDGE_VERSION: &str = "0.9.1";

#[cfg(test)]
mod bridge_client_test;

pub mod proto {
    // Generated from the crate-local `proto/jms_bridge.proto`, which mirrors
    // the Java bridge proto (minus the Java `option` lines) and carries the
    // settlement `Complete` RPC added in task 3.1.
    tonic::include_proto!("jms_bridge");
}
