//! # Camel Core
//!
//! This crate provides the core functionality for the Apache Camel implementation in Rust.
//!
//! ## Tracer EIP
//!
//! The Tracer Enterprise Integration Pattern (EIP) provides automatic message flow tracing
//! throughout your Camel routes. It captures detailed information about each step as messages
//! flow through the integration routes, helping with debugging, monitoring, and observability.
//!
//! ### Configuration
//!
//! You can configure the tracer in your `Camel.toml` file:
//!
//! ```toml
//! [observability.tracer]
//! enabled = true
//! detail_level = "minimal"  # minimal | medium | full
//!
//! [observability.tracer.outputs.stdout]
//! enabled = true
//! format = "json"
//! ```
//!
//! Or enable it programmatically:
//!
//! ```ignore
//! use camel_core::CamelContext;
//! let mut ctx = CamelContext::builder().build().await.unwrap();
//! ctx.set_tracing(true).await;
//! ```
//!
//! ### Trace Data
//!
//! `camel_tracer` log records include `duration_ms`, `timestamp`, and `status`.
//! OpenTelemetry span attributes include `messaging.system`, `route_id`, and
//! `correlation_id` on root spans. Step and segment spans also include
//! `step_index`.
//!
//! ### Detail Levels
//!
//! The tracer supports three levels of detail:
//!
//! - **Minimal**: Includes only the base fields listed above
//! - **Medium**: Includes the base fields plus:
//!   - `headers_count`: Number of message headers
//!   - `body_type`: Type of the message body
//!   - `has_error`: Whether the message contains an error
//!   - `output_body_type`: Type of the output body after processing
//! - **Full**: Includes all fields from Minimal and Medium plus:
//!   - Up to 3 message headers (`header_0`, `header_1`, `header_2`)
//!
//! //! Configuration types for the Tracer EIP live in `camel-core` rather than `camel-config`
//! //! to avoid a circular dependency — `camel-config` depends on `camel-core`.
//!
pub mod cache;
pub mod claim_check;
pub mod component_metadata_catalog;
pub mod context;
mod context_builder;
pub mod datasource;
pub mod health_registry;
pub(crate) mod hot_reload;
pub mod idempotent;
pub mod language_registry;
pub mod lifecycle;
mod registry;
// Re-export idempotent registry types for use in lifecycle layers (which
// are forbidden by the hexagonal boundary test from importing
// `crate::registry::` directly). Use `crate::IdempotentRegistry` etc.
pub(crate) use registry::{
    CacheRegistry, ClaimCheckRegistry, IdempotentRegistry, SharedCacheRegistry,
    SharedClaimCheckRegistry, SharedIdempotentRegistry,
};
// Public transaction-manager registry surface. Dark in slice 1 — nothing
// registers a manager; camel-sql registers per datasource in slice 2
// (rc-qv2iz.6).
pub use registry::{RegistryError, TransactionManagerRegistry, resolve_transaction_manager};
// Test-only doubles shared between the registry and `RuntimeBus` suites.
#[cfg(test)]
pub(crate) use registry::test_support;
pub mod intercept;
pub mod route_capability;
pub(crate) mod shared;
pub mod startup_validation;
pub mod step;
pub mod template;
pub mod transacted_segment;
pub mod transacted_walk;

#[cfg(feature = "export-internal-adapters")]
pub mod route {
    pub use crate::lifecycle::adapters::route_compiler::{
        PipelineRuntimeCtx, RouteChannelService, TracerPipelineGating, compose_pipeline,
        compose_pipeline_with_contracts, compose_pipeline_with_handler, compose_traced_pipeline,
    };
    pub use crate::lifecycle::adapters::route_types::Route;
    pub use crate::lifecycle::adapters::step_compilers::CompiledStep;
    pub use crate::lifecycle::application::route_definition::*;
    pub use crate::lifecycle::domain::route::RouteSpec;
}

#[cfg(feature = "export-internal-adapters")]
pub mod route_controller {
    pub use crate::lifecycle::adapters::route_controller::*;
    pub use crate::lifecycle::adapters::route_controller_trait::{
        BindExposureAcks, enforce_bind_exposure_gate,
    };
}

pub mod supervising_route_controller {
    pub use crate::lifecycle::adapters::controller_actor::spawn_supervision_task;
}

pub mod reload_watcher {
    pub use crate::hot_reload::adapters::reload_watcher::*;
    pub use crate::hot_reload::application::FunctionReloadContext;
    pub use crate::hot_reload::application::execute_reload_actions;
    pub use crate::hot_reload::domain::ReloadAction;
}

pub use crate::hot_reload::adapters::ReloadWatcher;
pub use crate::hot_reload::application::FunctionReloadContext;
pub use crate::hot_reload::application::execute_reload_actions;
pub use crate::hot_reload::domain::ReloadAction;
#[cfg(feature = "export-internal-adapters")]
pub use crate::idempotent::RedbIdempotentRepository;
pub use crate::language_registry::LanguageRegistryError;
pub use crate::lifecycle::adapters::controller_actor::RouteControllerHandle;
pub use crate::lifecycle::adapters::controller_actor::spawn_controller_actor;
pub use crate::lifecycle::adapters::controller_actor::spawn_supervision_task;
#[cfg(feature = "export-internal-adapters")]
pub use crate::lifecycle::adapters::exchange_uow::ExchangeUoWLayer;
#[cfg(feature = "export-internal-adapters")]
pub use crate::lifecycle::adapters::redb_journal::{
    JournalDurability, JournalEntry, JournalInspectFilter, RedbJournalOptions,
    RedbRuntimeEventJournal,
};
/// Compiles a route's [`camel_api::security_policy::RouteSecurityPlan`] for transports
/// that live outside this crate (a host-specific ingress needs the same plan the
/// built-in consumers get).
pub use crate::lifecycle::adapters::route_security::compile_route_security_plan;

#[cfg(feature = "export-internal-adapters")]
pub use crate::lifecycle::adapters::route_controller::DefaultRouteController;
#[cfg(feature = "export-internal-adapters")]
pub use crate::lifecycle::adapters::route_types::Route;
#[cfg(feature = "export-internal-adapters")]
pub use crate::lifecycle::adapters::{
    InMemoryCommandDedup, InMemoryEventPublisher, InMemoryProjectionStore, InMemoryRouteRepository,
    InMemoryRuntimeStore, RuntimeExecutionAdapter,
};
pub use crate::lifecycle::application::ports::{
    CommandDedupPort, EventPublisherPort, InFlightCountResult, ProjectionStorePort,
    RouteRepositoryPort, RouteStatusProjection, RuntimeEventJournalPort, RuntimeExecutionPort,
    RuntimeUnitOfWorkPort,
};
pub use crate::lifecycle::application::runtime_bus::RuntimeBus;
pub use crate::lifecycle::application::{BuilderStep, RouteDefinition};
pub use crate::lifecycle::domain::{
    RouteLifecycleCommand, RouteRuntimeAggregate, RouteRuntimeState, RuntimeEvent,
};
pub use crate::shared::components::domain::Registry;
pub use crate::shared::components::domain::RegistryComponentContext;
pub use crate::shared::observability::adapters::TracingProcessor;
pub use crate::shared::observability::domain::{
    DetailLevel, FileOutput, MetricsLeversConfig, OutputFormat, StdoutOutput, TracerConfig,
    TracerOutputs,
};
pub use context::CamelContext;
pub use language_registry::from_config as languages_from_config;
pub use template::TemplateRegistry;

// Re-export route controller types from camel-api (they live there to avoid cyclic dependencies).
pub use camel_api::CamelError;
pub use camel_api::{RouteAction, RouteController, RouteStatus};

impl From<lifecycle::domain::DomainError> for CamelError {
    fn from(e: lifecycle::domain::DomainError) -> Self {
        match e {
            lifecycle::domain::DomainError::Capability(err) => CamelError::Capability(err),
            other => CamelError::RouteError(other.to_string()),
        }
    }
}

impl From<crate::language_registry::LanguageRegistryError> for CamelError {
    fn from(e: crate::language_registry::LanguageRegistryError) -> Self {
        CamelError::Config(e.to_string())
    }
}
