//! Transform step compilers: Enrich, PollEnrich.
//!
//! These steps enrich or transform the exchange by resolving external data
//! through producers or polling consumers.

use camel_api::SpanKindHint;
use std::time::Duration;

use camel_api::{BoxProcessor, CamelError};
use camel_endpoint::parse_uri;
use camel_processor::{EnrichService, PollEnrichService};

use super::{
    CompilationContext, CompileOutcome, CompiledStep, StepCompiler, StepCompilerRegistry,
    resolve_producer,
};
use crate::lifecycle::adapters::join_scope_baked::bake_join_scope;
use crate::lifecycle::adapters::step_resolution::resolve_enrichment_strategy;
use crate::lifecycle::application::route_definition::BuilderStep;

pub(crate) struct TransformsCompiler;

impl StepCompiler for TransformsCompiler {
    fn compile(
        &self,
        step: BuilderStep,
        _step_index: usize,
        ctx: &CompilationContext,
        _registry: &StepCompilerRegistry,
    ) -> Result<CompileOutcome, CamelError> {
        match step {
            // ── Enrich ──
            BuilderStep::Enrich { uri, strategy, .. } => {
                super::guard_static_destination("enrich", &uri)?;
                let producer = resolve_producer(ctx, &uri)?;
                // Enrich has no intercept lookup, so `uri` IS the effective
                // send URI the join-scope wrap judges (sqltrans-exec 1.3).
                let producer = bake_join_scope(ctx, &uri, producer);
                let strategy_arc = resolve_enrichment_strategy(strategy)?;
                let svc = EnrichService::new(producer, strategy_arc);
                Ok(CompileOutcome::Matched(CompiledStep::Process {
                    kind_hint: SpanKindHint::Internal,
                    processor: BoxProcessor::new(svc),
                    body_contract: None,
                    lifecycle: None,
                    label: None,
                    to_uri: None,
                }))
            }

            // ── PollEnrich ──
            BuilderStep::PollEnrich {
                uri,
                strategy,
                timeout_ms,
            } => {
                super::guard_static_destination("poll_enrich", &uri)?;
                let parsed = parse_uri(&uri)?;
                let component = ctx
                    .component_ctx
                    .resolve_component(&parsed.scheme)
                    .ok_or_else(|| CamelError::ComponentNotFound(parsed.scheme.clone()))?;
                let endpoint = component.create_endpoint(&uri, ctx.component_ctx.as_ref())?;
                let poller = endpoint.polling_consumer().ok_or_else(|| {
                    CamelError::EndpointCreationFailed(format!(
                        "pollEnrich requires an endpoint that exposes a PollingConsumer; `{}` does not",
                        uri
                    ))
                })?;
                let timeout = Duration::from_millis(timeout_ms.unwrap_or(5000));
                let strategy_arc = resolve_enrichment_strategy(strategy)?;
                let svc = PollEnrichService::new(poller, timeout, strategy_arc);
                Ok(CompileOutcome::Matched(CompiledStep::Process {
                    kind_hint: SpanKindHint::Internal,
                    processor: BoxProcessor::new(svc),
                    body_contract: None,
                    lifecycle: None,
                    label: None,
                    to_uri: None,
                }))
            }

            _ => Ok(CompileOutcome::NotHandled(step)),
        }
    }
}

#[cfg(test)]
mod tests {
    //! Compile-boundary guard tests for the enrichment arms.
    //!
    //! These two keep `unknown-scheme:` URIs ON PURPOSE. The minimal core
    //! scope has no polling-capable component, so on the RED baseline the
    //! compilation fails with the WRONG error (`ComponentNotFound` for
    //! `enrich`, the same for `poll_enrich`). That is the recorded red: it
    //! proves the guard must fire BEFORE `parse_uri`/component resolution and
    //! name the step/token instead. Silent acceptance for the poll_enrich
    //! surface is carried by the builder file-based poll_enrich test, where a
    //! real component resolves the templated URI.

    use super::*;
    use crate::ClaimCheckRegistry;
    use crate::IdempotentRegistry;
    use crate::lifecycle::adapters::step_resolution::FunctionStagingMode;
    use camel_bean::BeanRegistry;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    /// No component resolves: an un-guarded arm fails on resolution.
    struct EmptyComponentContext;

    impl camel_component_api::ComponentContext for EmptyComponentContext {
        fn resolve_component(
            &self,
            _scheme: &str,
        ) -> Option<Arc<dyn camel_component_api::Component>> {
            None
        }
        fn resolve_language(&self, _name: &str) -> Option<Arc<dyn camel_language_api::Language>> {
            None
        }
        fn metrics(&self) -> Arc<dyn camel_api::MetricsCollector> {
            Arc::new(camel_api::NoOpMetrics)
        }
        fn platform_service(&self) -> Arc<dyn camel_api::PlatformService> {
            Arc::new(camel_api::NoopPlatformService::default())
        }
        fn register_route_health_check(
            &self,
            _route_id: &str,
            _check: Arc<dyn camel_api::AsyncHealthCheck>,
        ) {
        }
        fn unregister_route_health_check(&self, _route_id: &str) {}
    }

    /// Compiles one enrichment step through `TransformsCompiler`.
    fn compile_transform_step(step: BuilderStep) -> Result<Option<CompiledStep>, CamelError> {
        let pc = camel_api::ProducerContext::default();
        let rt: Arc<dyn camel_component_api::RuntimeObservability> =
            Arc::new(camel_component_api::test_support::NoopRuntimeObservability);
        let languages: super::super::SharedLanguageRegistry = Arc::new(Mutex::new(HashMap::new()));
        let beans: Arc<Mutex<BeanRegistry>> = Arc::new(Mutex::new(BeanRegistry::new()));
        let component_ctx: Arc<dyn camel_component_api::ComponentContext> =
            Arc::new(EmptyComponentContext);
        let staging = FunctionStagingMode::DirectAdd;
        let idempotent_repositories = IdempotentRegistry::new();
        let claim_check_repositories = ClaimCheckRegistry::new();
        let cache_repositories = crate::CacheRegistry::new();

        let ctx = CompilationContext {
            producer_ctx: &pc,
            rt,
            languages: &languages,
            beans: &beans,
            function_invoker: None,
            component_ctx,
            route_id: None,
            staging_mode: &staging,
            idempotent_repositories: &idempotent_repositories,
            claim_check_repositories: &claim_check_repositories,
            cache_repositories: &cache_repositories,
            transaction_managers: None,
            transacted_block: None,
            intercept: crate::intercept::InterceptRules::default(),
        };

        let mut registry = StepCompilerRegistry::new();
        registry.register(Box::new(TransformsCompiler));
        registry.compile_step(step, 0, &ctx)
    }

    fn assert_rejection_contains(message: &str, fragments: &[&str]) {
        for fragment in fragments {
            assert!(
                message.contains(fragment),
                "rejection {message:?} must contain {fragment:?}"
            );
        }
    }

    #[test]
    fn compile_rejects_templated_enrich_uri() {
        let message = match compile_transform_step(BuilderStep::Enrich {
            uri: "unknown-scheme:x/${header.id}".into(),
            strategy: None,
            timeout_ms: None,
        }) {
            Ok(_) => panic!("a templated Enrich URI must be rejected at compile time"),
            Err(err) => err.to_string(),
        };
        assert_rejection_contains(
            &message,
            &[
                "step 'enrich'",
                "enrichment merges the reply",
                "namespace 'header'",
                "routing_slip",
                "recipient_list",
            ],
        );
    }

    #[test]
    fn compile_rejects_templated_poll_enrich_uri() {
        let message = match compile_transform_step(BuilderStep::PollEnrich {
            uri: "unknown-scheme:x/${header.id}".into(),
            strategy: None,
            timeout_ms: Some(100),
        }) {
            Ok(_) => panic!("a templated PollEnrich URI must be rejected at compile time"),
            Err(err) => err.to_string(),
        };
        assert_rejection_contains(
            &message,
            &[
                "step 'poll_enrich'",
                "enrichment merges the reply",
                "namespace 'header'",
                "routing_slip",
                "recipient_list",
            ],
        );
    }
}
