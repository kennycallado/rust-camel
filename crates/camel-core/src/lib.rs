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
pub mod destination_template;
pub mod health_registry;
pub mod host_profile;
pub(crate) mod hot_reload;
pub mod idempotent;
pub mod language_registry;
pub mod lifecycle;
mod registry;
// Re-export idempotent registry types for use in lifecycle layers (which
// are forbidden by the hexagonal boundary test from importing
// `crate::registry::` directly). Use `crate::IdempotentRegistry` etc.
#[cfg(test)]
pub(crate) use registry::IdempotentRepositoryEntry;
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

    /// Install the branch mode scope around an ad-hoc pipeline — the same
    /// wrapper every pipeline entry uses.
    pub fn scoped_pipeline(
        pipeline: camel_api::BoxProcessor,
        mode: camel_api::BranchConcurrency,
    ) -> camel_api::BoxProcessor {
        crate::lifecycle::adapters::branch_mode::BranchModeScope::wrap(pipeline, mode)
    }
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

/// Verification-oracle entry point for the pure route lifecycle replay and
/// compaction core (ADR-0107, ADR-0018).
///
/// Hidden from public docs; exposed solely for the workspace-excluded
/// `verification/` differential oracle.
#[doc(hidden)]
pub mod lifecycle_replay_core {
    pub use crate::lifecycle::domain::replay::{
        CompactCutoffs, ReplayState, apply_route_event, compact_cutoffs, compact_entries,
        replay_log, replay_step,
    };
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
pub use host_profile::{
    EngineLanguage, ExtensionKind, HostProfile, NamedExtensions, NoExtensions, RegistryExtensions,
    ResolvedExtension, RestrictedProfile,
};
pub use language_registry::from_config as languages_from_config;
pub use template::TemplateRegistry;

// Re-export route controller types from camel-api (they live there to avoid cyclic dependencies).
pub use camel_api::CamelError;
pub use camel_api::{RouteAction, RouteController, RouteStatus};

impl From<lifecycle::domain::DomainError> for CamelError {
    fn from(e: lifecycle::domain::DomainError) -> Self {
        match e {
            lifecycle::domain::DomainError::HostCapability(err) => CamelError::HostCapability(err),
            lifecycle::domain::DomainError::TraceAttribute(err) => CamelError::TraceAttribute(err),
            other => CamelError::RouteError(other.to_string()),
        }
    }
}

impl From<crate::language_registry::LanguageRegistryError> for CamelError {
    fn from(e: crate::language_registry::LanguageRegistryError) -> Self {
        CamelError::Config(e.to_string())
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

    /// The typed load-time rejection must survive the domain → API crossing
    /// with every violation intact: callers match on the variant, so a
    /// stringified `RouteError` is a behaviour loss.
    #[test]
    fn domain_error_round_trips_host_capability() {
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

        let outbound: CamelError = DomainError::HostCapability(typed.clone()).into();

        let carried = match outbound {
            CamelError::HostCapability(carried) => carried,
            other => panic!("host capability rejection was flattened: {other:?}"),
        };

        assert_eq!(carried.profile, "worker");
        assert_eq!(carried.violations.len(), 1);
        let violation = &carried.violations[0];
        assert_eq!(violation.route_id, "r1");
        assert_eq!(violation.location, "steps[0].delay");
        assert_eq!(
            violation.requirement,
            HostRequirement::Capability(HostCapability::AsyncSleep)
        );
        assert_eq!(violation.kind, Unavailability::AbsentFromBackend);
        assert_eq!(violation.reason, "no timers");
        assert_eq!(violation.needed_for, "delay");
        assert_eq!(carried, typed);
    }
}
