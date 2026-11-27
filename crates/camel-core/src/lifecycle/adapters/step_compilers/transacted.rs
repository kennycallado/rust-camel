//! The `Transacted` compiler arm (sqltrans-exec 1.2).
//!
//! Lowers a [`BuilderStep::Transacted`] block into a RUNNING
//! [`TransactedSegment`]: the block datasource resolves through the shared
//! [`crate::TransactionManagerRegistry`] (`ManagerMissing` when absent or
//! unregistered — fail closed, never skipped), the children compile
//! recursively through `compile_children_segments`, and ONE scope id per
//! compiled block is baked via [`TransactedSegment::with_baked_scope`] so
//! every execution of the block (and every clone) installs the SAME
//! [`JoinScope`] the joined-sql steps compare against.
//!
//! The segment itself owns the block lifecycle (admission → body race →
//! 604d finalization); this arm is pure lowering — it never opens a session.

use std::sync::Arc;

use camel_api::{CamelError, OutcomeSegment};

use crate::lifecycle::adapters::route_compiler::compose_outcome_segment;
use crate::lifecycle::application::route_definition::BuilderStep;
use crate::transacted_segment::{TransactedSegment, next_join_scope};

use super::{
    CompilationContext, CompileOutcome, CompiledStep, StepCompiler, StepCompilerRegistry,
    pack_lifecycles,
};

/// Compile `BuilderStep::Transacted { datasource, steps }` into a
/// [`CompiledStep::Segment`] wrapping the running block segment.
pub(crate) struct TransactedCompiler;

impl StepCompiler for TransactedCompiler {
    fn compile(
        &self,
        step: BuilderStep,
        _step_index: usize,
        ctx: &CompilationContext,
        registry: &StepCompilerRegistry,
    ) -> Result<CompileOutcome, CamelError> {
        let BuilderStep::Transacted { datasource, steps } = step else {
            return Ok(CompileOutcome::NotHandled(step));
        };

        // Fail closed on an absent/unregistered datasource: the typed
        // `ManagerMissing` names it; there is no fallback and no skip.
        let manager = match ctx.transaction_managers {
            Some(managers) => crate::resolve_transaction_manager(managers, &datasource),
            None => Err(camel_api::TransactionError::ManagerMissing {
                datasource: datasource.clone(),
            }),
        }
        .map_err(CamelError::from)?;

        // ONE scope id per COMPILED block: stable across executions and
        // shared by clones, so joined steps can bake against it. Allocated
        // BEFORE the body lowers: the derived context carries it, and the
        // wrap sites read it at child-compile time.
        let scope = next_join_scope();

        // Derived context for the block body: identical compilation
        // environment, plus the block membership the send-step wrap sites
        // consult (`join_scope_baked`). `intercept` is owned, so it clones.
        let derived = CompilationContext {
            producer_ctx: ctx.producer_ctx,
            rt: Arc::clone(&ctx.rt),
            languages: ctx.languages,
            beans: ctx.beans,
            function_invoker: ctx.function_invoker.clone(),
            component_ctx: Arc::clone(&ctx.component_ctx),
            route_id: ctx.route_id,
            staging_mode: ctx.staging_mode,
            idempotent_repositories: ctx.idempotent_repositories,
            claim_check_repositories: ctx.claim_check_repositories,
            cache_repositories: ctx.cache_repositories,
            transaction_managers: ctx.transaction_managers,
            transacted_block: Some((datasource.clone(), scope)),
            intercept: ctx.intercept.clone(),
        };

        // Lower the block body: recursive step compilation into
        // outcome-aware pipelines, collecting nested lifecycle handles.
        // Children compile through `compile_children` → `self`, so the
        // block membership propagates transitively into nested EIPs.
        let (children, lifecycles) = derived.compile_children_segments(steps, registry)?;
        let body = compose_outcome_segment(children);

        let segment = TransactedSegment::new(datasource, manager, body).with_baked_scope(scope);

        Ok(CompileOutcome::Matched(CompiledStep::Segment {
            segment: OutcomeSegment::new(Box::new(segment)),
            body_contract: None,
            lifecycle: pack_lifecycles(lifecycles),
            label: None,
        }))
    }
}
