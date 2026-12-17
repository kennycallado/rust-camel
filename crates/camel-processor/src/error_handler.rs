use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use tower::{Layer, Service, ServiceExt};

use camel_api::clock;
use camel_api::error_handler::{
    BoundaryKind, ExceptionDisposition, ExceptionPolicy, HEADER_REDELIVERED,
    HEADER_REDELIVERY_COUNTER, HEADER_REDELIVERY_MAX_COUNTER, PolicyId, RetryOutcome,
    StepDisposition,
};
use camel_api::{
    BoxProcessor, CamelError, Exchange, ORIGINAL_CONTENT_TYPE_INHERITED_EXTENSION,
    OriginalContentTypeInherited, PROPERTY_HTTP_CONTENT_TYPE_INHERITED, PipelineOutcome,
    SyncBoxProcessor, Value,
};

/// `true` for the domain/client-fault variant owned by the business-error
/// policy (no declarative redelivery, breaker-neutral, info/warn logging).
fn is_business(error: &CamelError) -> bool {
    matches!(error.primary(), CamelError::Business { .. })
}

/// `true` when the error's primary is a graceful consumer stop.
///
/// bd `rc-ddw4c` carry contract: classification reads
/// [`CamelError::primary`], so a cleanup carry resolves to the failure that
/// actually stopped the route. `camel-processor` cannot depend on
/// `camel-core`'s copy of this helper (dependency direction); every copy
/// (camel-core's `is_graceful_stop`, this one, and camel-direct's consumer
/// predicate) must stay identical.
fn is_graceful_stop(error: &CamelError) -> bool {
    matches!(error.primary(), CamelError::ConsumerStopping)
}

/// `true` when a cleanup carry's primary is a graceful consumer stop.
///
/// The outer-shape guard is deliberate: a bare `ConsumerStopping` keeps its
/// pre-existing retry-hook path (mission requirement "no behaviour change for a
/// bare error"). The rule itself reads the primary (bd `rc-ddw4c`).
fn is_carry_graceful_stop(error: &CamelError) -> bool {
    matches!(error, CamelError::WithCleanup { .. }) && is_graceful_stop(error)
}

/// Error a dispatch-cancelled retry hook reports, preserving an incoming carry.
///
/// Replacing a carry with a fresh [`CamelError::ConsumerStopping`] drops the
/// primary and the cleanup context (bd `rc-ddw4c`); a bare error still yields
/// the bare stop exactly as before.
fn dispatch_cancel_error(error: CamelError) -> CamelError {
    if matches!(error, CamelError::WithCleanup { .. }) {
        error
    } else {
        CamelError::ConsumerStopping
    }
}

/// Emit the business-error info record for an error handled in place, i.e.
/// without a delegate dispatch (clause `on_steps`, or a handled/continued
/// disposition with no producer configured).
///
/// Only `code` and `kind` are structured; `message` and `data` are never
/// serialized into the record.
fn log_business_handled(error: &CamelError) {
    if let CamelError::Business { code, kind, .. } = error.primary() {
        tracing::info!(code = %code, kind = %kind, "business error handled");
    }
}

/// Emit the warn record for a business error propagating with no handler or
/// dead-letter channel configured. `code`/`kind` only.
fn log_business_propagated(error: &CamelError) {
    if let CamelError::Business { code, kind, .. } = error.primary() {
        tracing::warn!(
            code = %code,
            kind = %kind,
            "business error propagated with no handler or dead-letter channel"
        );
    }
}

/// Emit the business-error record for a resolved disposition that never
/// reaches a delegate dispatch.
///
/// When a producer is configured the dispatch site (`send_to_handler`) owns
/// the record instead, so each business-error handling outcome is logged
/// exactly once at the site that performs it (I2 carve-out).
///
/// A PROPAGATING business error is logged at DEBUG only when the transport
/// owns the reply record: either on a seam route (`seam_business`: the route
/// carries an `http_error_mapping`, business-error-model Task 2.2) or on a
/// route whose consumer IS the HTTP transport (`reply_seam`: any HTTP reply
/// route, plain or rest-lowered — a compile-time route flag threaded from the
/// route's `from` scheme, bd rc-c3vds). The transport's reply finalizer owns
/// the single info/warn propagate record, so the handler must never double it
/// (owner decision Q7).
fn log_business_disposition(
    error: &CamelError,
    disposition: ExceptionDisposition,
    has_producer: bool,
    seam_business: bool,
    reply_seam: bool,
) {
    if has_producer {
        return;
    }
    match disposition {
        ExceptionDisposition::Handled | ExceptionDisposition::Continued => {
            log_business_handled(error);
        }
        ExceptionDisposition::Propagate if seam_business || reply_seam => {
            if let CamelError::Business { code, kind, .. } = error.primary() {
                tracing::debug!(
                    code = %code,
                    kind = %kind,
                    "business error propagating to the HTTP reply seam (finalizer owns the record)"
                );
            }
        }
        _ => log_business_propagated(error),
    }
}

async fn execute_on_steps(
    original: Exchange,
    original_err: CamelError,
    on_steps: &SyncBoxProcessor,
    disposition: ExceptionDisposition,
    handler: Option<BoxProcessor>,
) -> Result<Exchange, CamelError> {
    let snapshot = original.branch_clone();
    let mut ex = original;
    ex.set_error(original_err.clone());
    let mut pipeline = on_steps.clone_inner();
    let step_result = async {
        let svc = pipeline.ready().await?;
        svc.call(ex).await
    }
    .await;

    match step_result {
        Ok(mut ex) => {
            if disposition == ExceptionDisposition::Handled {
                // Layer-level handling is its own business-error log site: no
                // disposition record was emitted for this path, so log the
                // in-place outcome here (I2 carve-out; same message as the
                // clause-level handled site).
                log_business_handled(&original_err);
                ex.handle_error();
                Ok(ex)
            } else {
                // Propagate or Continued — steps execute for side-effects (e.g. logging) but
                // the modified exchange is discarded and the original error propagated.
                Err(original_err)
            }
        }
        Err(_) => {
            // log-policy: handler-owned
            tracing::warn!(error = %original_err, "on_steps pipeline failed, falling back to handler/DLC");
            let mut ex = snapshot;
            ex.set_error(original_err.clone());
            forward_or_propagate(ex, handler, original_err).await
        }
    }
}

/// Invoke a processor: readiness check + call, unified into a single Result.
///
/// Readiness errors and call errors are both returned as `Err(CamelError)`,
/// allowing the pipeline's recovery loop to handle them uniformly.
pub async fn invoke_processor(
    svc: &mut BoxProcessor,
    ex: Exchange,
) -> Result<Exchange, CamelError> {
    match svc.ready().await {
        Ok(ready) => ready.call(ex).await,
        Err(err) => Err(err),
    }
}

/// Route-level error handler owning ALL error handling logic.
///
/// Single owner of DLC, retry, onException policies. Called from
/// `RouteChannelService` (boundary errors) and `run_steps` (step errors).
#[async_trait::async_trait]
pub trait RouteErrorHandler: Send + Sync {
    /// Match a policy for the given error. Called once before retry.
    fn match_policy(&self, err: &CamelError) -> Option<PolicyId>;

    /// Phase 1: Retry the failed step.
    async fn retry_step(
        &self,
        policy: Option<PolicyId>,
        step: &mut dyn camel_api::error_handler::RetryableStep,
        original: Exchange,
        error: CamelError,
    ) -> RetryOutcome;

    /// Phase 2: Determine step disposition after retry exhaustion.
    async fn handle_step(
        &self,
        policy: Option<PolicyId>,
        exchange: Exchange,
        error: CamelError,
    ) -> Result<StepDisposition, CamelError>;

    /// Handle boundary (infrastructure) errors.
    async fn handle_boundary(
        &self,
        kind: BoundaryKind,
        exchange: Exchange,
        error: CamelError,
    ) -> Result<Exchange, CamelError>;
}

/// Default implementation of RouteErrorHandler.
/// Owns DLC producer exclusively. Encapsulates retry/onException/DLC logic.
///
/// Uses `SyncBoxProcessor` internally so the handler is `Send + Sync` as required
/// by the `RouteErrorHandler` trait.
pub struct DefaultRouteErrorHandler {
    pub(crate) dlc_producer: Option<SyncBoxProcessor>,
    pub(crate) policies: Vec<(ExceptionPolicy, Option<SyncBoxProcessor>)>,
    /// When true, restore the original Message (body and headers, pre-route, pre-mutation)
    /// before forwarding to the DLC/handler. The original message is stashed by
    /// `RouteChannelService::call` as the `ORIGINAL_MESSAGE_EXTENSION` extension.
    pub use_original_message: bool,
    /// HTTP reply-seam bypass (business-error-model Task 2.2, review C1):
    /// when the route carries an `http_error_mapping` (the transport owns the
    /// business-error reply), BUSINESS errors never dispatch to the synthetic
    /// Handled catch-all or the default dead-letter producer — the error
    /// propagates with its error intact so the reply finalizer can map it.
    /// Author-authored clauses keep their dispositions and explicit
    /// `handled_by` producers; non-business errors are untouched.
    business_seam_bypass: bool,
    /// Reply-ownership flag (business-error-model, owner decision Q7): the
    /// route's consumer IS the HTTP transport (`http`/`https` scheme), so its
    /// replies finalize through the transport's reply finalizer and that
    /// finalizer owns the single unmatched-propagate record — the handler
    /// logs DEBUG only. Compile-time route flag threaded through
    /// `resolve_error_handler`; deliberately independent of
    /// [`Self::business_seam_bypass`], which keys the DLC bypass on the
    /// route's `http_error_mapping`.
    reply_seam: bool,
    /// Index of the synthetic catch-all Handled policy resolved from a bare
    /// DLC config (no explicit policies). `None` when every policy is
    /// author-authored. Only consulted when `business_seam_bypass` is on.
    synthetic_policy: Option<usize>,
}

impl DefaultRouteErrorHandler {
    pub fn new(
        dlc_producer: Option<BoxProcessor>,
        policies: Vec<(ExceptionPolicy, Option<BoxProcessor>)>,
    ) -> Self {
        Self {
            dlc_producer: dlc_producer.map(SyncBoxProcessor::new),
            policies: policies
                .into_iter()
                .map(|(p, prod)| (p, prod.map(SyncBoxProcessor::new)))
                .collect(),
            use_original_message: false,
            business_seam_bypass: false,
            reply_seam: false,
            synthetic_policy: None,
        }
    }

    /// Enable restoration of the original message before forwarding to DLC.
    pub fn with_use_original_message(mut self, enabled: bool) -> Self {
        self.use_original_message = enabled;
        self
    }

    /// Enable the HTTP reply-seam bypass (business-error-model Task 2.2).
    ///
    /// `synthetic_policy` is the index of the synthetic catch-all Handled
    /// policy (see [`Self::business_seam_bypass`]); `None` when all policies
    /// are author-authored.
    pub fn with_business_seam_bypass(
        mut self,
        enabled: bool,
        synthetic_policy: Option<usize>,
    ) -> Self {
        self.business_seam_bypass = enabled;
        self.synthetic_policy = synthetic_policy;
        self
    }

    /// Declare the route's consumer as the HTTP transport (bd rc-c3vds): the
    /// route's replies finalize through the transport's reply finalizer, so
    /// an unmatched propagate is transport-owned and the handler logs DEBUG
    /// only. See [`Self::reply_seam`].
    pub fn with_reply_seam(mut self, enabled: bool) -> Self {
        self.reply_seam = enabled;
        self
    }

    /// Restore the original message from the `CamelOriginalMessage` extension if
    /// `use_original_message` is enabled. Called immediately before `send_to_handler`
    /// dispatch in both `handle_step` and `handle_boundary`.
    fn restore_original_message_if_enabled(&self, exchange: &mut Exchange) {
        if self.use_original_message
            && let Some(orig) =
                exchange.get_extension::<camel_api::Message>(camel_api::ORIGINAL_MESSAGE_EXTENSION)
        {
            exchange.input = orig.clone();

            // Provenance capture always replaces the snapshot at route entry, so
            // the stored snapshot — including its absence — is authoritative for
            // the inherited marker on the restored message. Never infer from
            // header presence.
            let inherited = exchange
                .get_extension::<OriginalContentTypeInherited>(
                    ORIGINAL_CONTENT_TYPE_INHERITED_EXTENSION,
                )
                .is_some_and(|snapshot| snapshot.0);
            if inherited {
                exchange.set_property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED, Value::Bool(true));
            } else {
                exchange.remove_property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED);
            }
        }
    }

    /// Resolve (disposition, producer) for a matched policy.
    /// Shared by handle_step and handle_boundary.
    ///
    /// `seam_business` is `business_seam_bypass && is_business(error)`: a
    /// business error on a mapping-carrying route never falls back to the
    /// default dead-letter producer — neither the unmatched arm nor the
    /// matched-clause arm (`policy_producer.or(dlc)`), while an explicit
    /// `handled_by` producer still dispatches.
    fn resolve_producer(
        &self,
        policy: Option<PolicyId>,
        seam_business: bool,
    ) -> (ExceptionDisposition, Option<BoxProcessor>) {
        let dlc = if seam_business {
            None
        } else {
            self.dlc_producer.as_ref().map(|p| p.clone_inner())
        };
        match policy {
            Some(PolicyId(idx)) => match self.policies.get(idx) {
                Some((p, prod)) => (
                    p.disposition,
                    prod.as_ref().map(|p| p.clone_inner()).or(dlc),
                ),
                None => (ExceptionDisposition::Propagate, dlc),
            },
            None => (ExceptionDisposition::Propagate, dlc),
        }
    }
}

#[async_trait::async_trait]
impl RouteErrorHandler for DefaultRouteErrorHandler {
    fn match_policy(&self, err: &CamelError) -> Option<PolicyId> {
        for (idx, (p, _)) in self.policies.iter().enumerate() {
            if !(p.matches)(err.primary()) {
                continue;
            }
            // Seam bypass (business-error-model Task 2.2, review C1): the
            // synthetic Handled catch-all never consumes a BUSINESS error on
            // a mapping-carrying route — suppressing the producer must not
            // clear the error, so the exchange reaches the reply arm carrying
            // it and the transport's finalizer maps it.
            if self.business_seam_bypass && is_business(err) && self.synthetic_policy == Some(idx) {
                continue;
            }
            return Some(PolicyId(idx));
        }
        None
    }

    async fn retry_step(
        &self,
        policy: Option<PolicyId>,
        step: &mut dyn camel_api::error_handler::RetryableStep,
        original: Exchange,
        error: CamelError,
    ) -> RetryOutcome {
        // Business errors are never redelivered by the declarative engine:
        // clause-level and route-level retry blocks produce zero attempts
        // (the disposition still runs via `handle_step`). Broker-level
        // client redelivery is a transport concern and is untouched.
        if is_business(&error) {
            return RetryOutcome::Exhausted {
                exchange: original,
                error,
                policy,
            };
        }
        // A carried graceful stop is final: the carry is returned intact
        // (primary, cleanup uncertainty, outcome) and never redelivered, and no
        // fresh `ConsumerStopping` is synthesised (bd rc-ddw4c). A bare stop
        // keeps its pre-existing path.
        if is_carry_graceful_stop(&error) {
            return RetryOutcome::Exhausted {
                exchange: original,
                error,
                policy,
            };
        }
        let Some(PolicyId(idx)) = policy else {
            return RetryOutcome::Exhausted {
                exchange: original,
                error,
                policy: None,
            };
        };
        let Some((policy_def, _)) = self.policies.get(idx) else {
            return RetryOutcome::Exhausted {
                exchange: original,
                error,
                policy,
            };
        };
        let Some(ref backoff) = policy_def.retry else {
            return RetryOutcome::Exhausted {
                exchange: original,
                error,
                policy,
            };
        };

        // Dispatch cancellation (dispatch-cancellation Task 4): the hook is
        // read only BETWEEN attempts — an active attempt is never aborted.
        // The route-stop token is deliberately out of scope for this file.
        if step.dispatch_cancelled() {
            return RetryOutcome::Exhausted {
                exchange: original,
                error: dispatch_cancel_error(error),
                policy,
            };
        }

        // Track the latest failure: from the second iteration onward the
        // pre-invoke hook must classify the previous attempt's error, not the
        // initial one (bd rc-ddw4c).
        let mut error = error;

        for attempt in 0..backoff.max_attempts {
            let delay = backoff.delay_for(attempt);
            clock::sleep(delay).await;
            // Between attempts again: a dispatch cancelled during the
            // backoff sleep skips this redelivery (pre-invoke hook).
            if step.dispatch_cancelled() {
                return RetryOutcome::Exhausted {
                    exchange: original,
                    error: dispatch_cancel_error(error),
                    policy,
                };
            }

            let mut ex = original.branch_clone();
            ex.input.set_header(HEADER_REDELIVERED, Value::Bool(true));
            ex.input.set_header(
                HEADER_REDELIVERY_COUNTER,
                Value::Number((attempt + 1).into()),
            );
            ex.input.set_header(
                HEADER_REDELIVERY_MAX_COUNTER,
                Value::Number(backoff.max_attempts.into()),
            );

            match step.invoke(ex).await {
                PipelineOutcome::Completed(exchange) => {
                    return RetryOutcome::Recovered(exchange);
                }
                PipelineOutcome::Stopped(stopped_ex) => {
                    return RetryOutcome::Stopped(stopped_ex);
                }
                PipelineOutcome::Failed(retry_err) => {
                    // A retry that ends in a business error stops the loop
                    // immediately: business errors get zero redeliveries even
                    // when the INITIAL error was retryable (task 1.6). The
                    // pre-redelivery snapshot is returned so no
                    // `CamelRedelivered` header leaks into the disposition.
                    if is_business(&retry_err) {
                        return RetryOutcome::Exhausted {
                            exchange: original,
                            error: retry_err,
                            policy,
                        };
                    }
                    // A graceful carry produced by an attempt must not be
                    // redelivered while attempts remain (bd rc-ddw4c).
                    if is_carry_graceful_stop(&retry_err) {
                        return RetryOutcome::Exhausted {
                            exchange: original,
                            error: retry_err,
                            policy,
                        };
                    }
                    if attempt + 1 == backoff.max_attempts {
                        let mut final_ex = original;
                        final_ex
                            .input
                            .set_header(HEADER_REDELIVERED, Value::Bool(true));
                        final_ex.input.set_header(
                            HEADER_REDELIVERY_COUNTER,
                            Value::Number(backoff.max_attempts.into()),
                        );
                        final_ex.input.set_header(
                            HEADER_REDELIVERY_MAX_COUNTER,
                            Value::Number(backoff.max_attempts.into()),
                        );
                        return RetryOutcome::Exhausted {
                            exchange: final_ex,
                            error: retry_err,
                            policy,
                        };
                    }
                    // The attempt failed and the loop would continue:
                    // between attempts, a dispatch cancelled during the
                    // invoke stops the redelivery here.
                    if step.dispatch_cancelled() {
                        return RetryOutcome::Exhausted {
                            exchange: original,
                            error: dispatch_cancel_error(retry_err),
                            policy,
                        };
                    }
                    // The next pre-invoke hook must classify this attempt's
                    // failure, not a stale initial one (bd rc-ddw4c).
                    error = retry_err;
                }
            }
        }

        RetryOutcome::Exhausted {
            exchange: original,
            error,
            policy,
        }
    }

    async fn handle_step(
        &self,
        policy: Option<PolicyId>,
        mut exchange: Exchange,
        error: CamelError,
    ) -> Result<StepDisposition, CamelError> {
        let seam_business = self.business_seam_bypass && is_business(&error);
        let (disposition, producer) = self.resolve_producer(policy, seam_business);
        log_business_disposition(
            &error,
            disposition,
            producer.is_some(),
            seam_business,
            self.reply_seam,
        );

        // rc-fu1of: a non-matching policy with no DLC silently propagates —
        // the operator sees "handler never ran" with no signal why. Emit a
        // diagnostic naming the error kind so `kind:` vocabulary gaps are
        // discoverable. debug! (not warn!): non-matching is an expected,
        // selective-policy path, and this fires per failed exchange.
        if policy.is_none() && producer.is_none() {
            tracing::debug!(
                kind = %error.variant_name(),
                "no on_exceptions policy matched and no dead-letter channel configured; propagating error"
            );
        }

        // Run on_steps if present (using the SAME policy identified by PolicyId).
        // Skip on_steps for Propagate disposition to prevent double side-effects:
        // on_steps results would be discarded (snapshot restored), and the DLC
        // handler fires next — causing duplicate message production.
        if !matches!(disposition, ExceptionDisposition::Propagate)
            && let Some(PolicyId(idx)) = policy
            && let Some((p, _)) = self.policies.get(idx)
            && let Some(ref steps) = p.on_steps
        {
            let snapshot = exchange.branch_clone();
            exchange.set_error(error.clone());
            let mut step_pipeline = steps.clone_inner();
            let step_result = async {
                let svc = step_pipeline.ready().await?;
                svc.call(exchange).await
            }
            .await;
            match step_result {
                Ok(mut ex) => match disposition {
                    ExceptionDisposition::Handled => {
                        ex.handle_error();
                        // A producer suppresses the disposition record (the
                        // dispatch site owns it), but this path returns
                        // before any dispatch — log the in-place outcome.
                        if producer.is_some() {
                            log_business_handled(&error);
                        }
                        return Ok(StepDisposition::Handled(ex));
                    }
                    ExceptionDisposition::Continued => {
                        ex.clear_error();
                        if producer.is_some() {
                            log_business_handled(&error);
                        }
                        return Ok(StepDisposition::Continued(ex));
                    }
                    // Propagate and any future variant restore the snapshot
                    // and fall through to the DLC/handler path.
                    _ => {
                        exchange = snapshot;
                    }
                },
                Err(_) => {
                    exchange = snapshot;
                }
            }
        }

        // No on_steps, on_steps failed, or Propagate — forward to DLC/handler.
        // BIND the returned exchange (must use handler output).
        self.restore_original_message_if_enabled(&mut exchange);
        exchange.set_error(error.clone());
        match send_to_handler(exchange, producer).await {
            Ok(handler_ex) => match disposition {
                ExceptionDisposition::Handled => {
                    let mut ex = handler_ex;
                    ex.clear_error();
                    Ok(StepDisposition::Handled(ex))
                }
                ExceptionDisposition::Continued => {
                    let mut ex = handler_ex;
                    ex.clear_error();
                    Ok(StepDisposition::Continued(ex))
                }
                // Propagate and any future variant forward the error.
                _ => Ok(StepDisposition::Propagate(error)),
            },
            // Delegate failure (rc-ntpof): the ORIGINAL step error
            // propagates — a failed delegate must never surface as a
            // successful Handled/Continued disposition.
            Err(_delegate) => Ok(StepDisposition::Propagate(error)),
        }
    }

    async fn handle_boundary(
        &self,
        boundary_kind: BoundaryKind,
        mut exchange: Exchange,
        error: CamelError,
    ) -> Result<Exchange, CamelError> {
        // Boundary errors: match policy, run on_steps, forward to DLC.
        // Disposition mapping:
        //   Handled → clear error, return Ok(exchange)
        //   Propagate | Continued → forward to DLC, return Ok(exchange_with_error)
        //   (Continued at boundary = Propagate — no next step to continue to)
        let policy = self.match_policy(&error);
        let seam_business = self.business_seam_bypass && is_business(&error);
        let (disposition, producer) = self.resolve_producer(policy, seam_business);
        log_business_disposition(
            &error,
            disposition,
            producer.is_some(),
            seam_business,
            self.reply_seam,
        );

        // rc-fu1of: a non-matching policy with no DLC silently propagates —
        // the operator sees "handler never ran" with no signal why. Emit a
        // diagnostic naming the error kind so `kind:` vocabulary gaps are
        // discoverable. debug! (not warn!): non-matching is an expected,
        // selective-policy path, and this fires per failed exchange.
        // (Parity with handle_step; boundary adds which gate raised the error.)
        if policy.is_none() && producer.is_none() {
            tracing::debug!(
                boundary = ?boundary_kind,
                kind = %error.variant_name(),
                "no on_exceptions policy matched and no dead-letter channel configured; propagating error"
            );
        }

        // Run on_steps if present (shared logic with handle_step).
        // Skip on_steps for Propagate/Continued disposition to prevent double
        // side-effects: on_steps results would be discarded (snapshot restored),
        // and the DLC handler fires next — causing duplicate message production.
        // At boundary level, Continued maps to Propagate semantics.
        if !matches!(
            disposition,
            ExceptionDisposition::Propagate | ExceptionDisposition::Continued
        ) && let Some(PolicyId(idx)) = policy
            && let Some((p, _)) = self.policies.get(idx)
            && let Some(ref steps) = p.on_steps
        {
            let snapshot = exchange.branch_clone();
            exchange.set_error(error.clone());
            let mut step_pipeline = steps.clone_inner();
            let step_result = async {
                let svc = step_pipeline.ready().await?;
                svc.call(exchange).await
            }
            .await;
            match step_result {
                Ok(mut ex) => match disposition {
                    ExceptionDisposition::Handled => {
                        ex.handle_error();
                        // A producer suppresses the disposition record (the
                        // dispatch site owns it), but this path returns
                        // before any dispatch — log the in-place outcome.
                        if producer.is_some() {
                            log_business_handled(&error);
                        }
                        return Ok(ex);
                    }
                    // Propagate | Continued and any future variant restore the snapshot.
                    _ => {
                        exchange = snapshot;
                    }
                },
                Err(_) => {
                    exchange = snapshot;
                }
            }
        }

        // Forward to DLC/handler — BIND returned exchange
        self.restore_original_message_if_enabled(&mut exchange);
        exchange.set_error(error.clone());
        match send_to_handler(exchange, producer).await {
            Ok(handler_ex) => match disposition {
                ExceptionDisposition::Handled => {
                    let mut ex = handler_ex;
                    ex.clear_error();
                    Ok(ex)
                }
                // Propagate | Continued and any future variant forward the error.
                _ => {
                    let mut ex = handler_ex;
                    ex.set_error(error);
                    Ok(ex)
                }
            },
            // Delegate failure (rc-ntpof): the ORIGINAL boundary error
            // propagates — the delegate error is only logged and recorded
            // on the span, never replaces the original.
            Err(_delegate) => Err(error),
        }
    }
}

/// Tower Layer that wraps a pipeline with error handling behaviour.
///
/// Constructed with already-resolved producers; URI resolution happens in `camel-core`.
pub struct ErrorHandlerLayer {
    /// Resolved DLC producer (None = log only).
    dlc_producer: Option<BoxProcessor>,
    /// Policies with their resolved `handled_by` producers.
    policies: Vec<(ExceptionPolicy, Option<BoxProcessor>)>,
}

impl ErrorHandlerLayer {
    /// Create the layer with pre-resolved producers.
    pub fn new(
        dlc_producer: Option<BoxProcessor>,
        policies: Vec<(ExceptionPolicy, Option<BoxProcessor>)>,
    ) -> Self {
        Self {
            dlc_producer,
            policies,
        }
    }
}

impl<S> Layer<S> for ErrorHandlerLayer
where
    S: Service<Exchange, Response = Exchange, Error = CamelError> + Send + Clone + 'static,
    S::Future: Send + 'static,
{
    type Service = ErrorHandlerService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        ErrorHandlerService {
            inner,
            dlc_producer: self.dlc_producer.clone(),
            policies: self
                .policies
                .iter()
                .map(|(p, prod)| (p.clone(), prod.clone()))
                .collect(),
        }
    }
}

/// Tower Service that absorbs pipeline errors by retrying and/or forwarding to a DLC.
///
/// Pipeline errors are absorbed: the returned `Ok` exchange will have
/// `has_error() == true` if the pipeline ultimately failed. A DELEGATE
/// failure (DLC/handler readiness or call error) is the one exception: it
/// surfaces as `Err(original_error)` so a broken delegate can never mask
/// the original failure as success (rc-ntpof).
pub struct ErrorHandlerService<S> {
    inner: S,
    dlc_producer: Option<BoxProcessor>,
    policies: Vec<(ExceptionPolicy, Option<BoxProcessor>)>,
}

impl<S: Clone> Clone for ErrorHandlerService<S> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            dlc_producer: self.dlc_producer.clone(),
            policies: self
                .policies
                .iter()
                .map(|(p, prod)| (p.clone(), prod.clone()))
                .collect(),
        }
    }
}

impl<S> ErrorHandlerService<S>
where
    S: Service<Exchange, Response = Exchange, Error = CamelError> + Send + Clone + 'static,
    S::Future: Send + 'static,
{
    /// Create the service directly (used in unit tests; in production use the Layer).
    pub fn new(
        inner: S,
        dlc_producer: Option<BoxProcessor>,
        policies: Vec<(ExceptionPolicy, Option<BoxProcessor>)>,
    ) -> Self {
        Self {
            inner,
            dlc_producer,
            policies,
        }
    }
}

impl<S> Service<Exchange> for ErrorHandlerService<S>
where
    S: Service<Exchange, Response = Exchange, Error = CamelError> + Send + Clone + 'static,
    S::Future: Send + 'static,
{
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        // Preserve backpressure (Pending) but never leak readiness errors upward.
        // Readiness errors are deferred to call(), where they go through the same
        // retry/onException/DLC path as call() errors. This is safe because call()
        // re-checks readiness on a fresh inner clone via inner.ready().await.
        match self.inner.poll_ready(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(_)) => Poll::Ready(Ok(())),
            Poll::Ready(Ok(())) => Poll::Ready(Ok(())),
        }
    }

    fn call(&mut self, exchange: Exchange) -> Self::Future {
        let mut inner = self.inner.clone();
        let dlc = self.dlc_producer.clone();
        let policies: Vec<(ExceptionPolicy, Option<BoxProcessor>)> = self
            .policies
            .iter()
            .map(|(p, prod)| (p.clone(), prod.clone()))
            .collect();

        Box::pin(async move {
            let original = exchange.branch_clone();
            let result = match inner.ready().await {
                Ok(svc) => svc.call(exchange).await,
                Err(e) => Err(e), // readiness error — enters retry/DLC/onException path below
            };

            let mut err = match result {
                Ok(ex) => return Ok(ex),
                Err(e) => e,
            };

            // Find the first matching policy.
            let matched = policies
                .into_iter()
                .find(|(p, _)| (p.matches)(err.primary()));

            if let Some((policy, policy_producer)) = matched {
                // Retry if configured — never for business errors (the
                // declarative engine does not redeliver them).
                if let Some(ref backoff) = policy.retry
                    && !is_business(&err)
                {
                    for attempt in 0..backoff.max_attempts {
                        let delay = backoff.delay_for(attempt);
                        clock::sleep(delay).await;

                        // Set redelivery headers
                        let mut ex = original.branch_clone();
                        ex.input.set_header(HEADER_REDELIVERED, Value::Bool(true));
                        ex.input.set_header(
                            HEADER_REDELIVERY_COUNTER,
                            Value::Number((attempt + 1).into()),
                        );
                        ex.input.set_header(
                            HEADER_REDELIVERY_MAX_COUNTER,
                            Value::Number(backoff.max_attempts.into()),
                        );

                        let result = match inner.ready().await {
                            Ok(svc) => svc.call(ex).await,
                            Err(e) => Err(e), // readiness error — enters retry exhaustion path
                        };
                        match result {
                            Ok(ex) => return Ok(ex),
                            Err(retry_err) => {
                                // A retry that ends in a business error stops
                                // the loop immediately: business errors get
                                // zero redeliveries even when the INITIAL
                                // error was retryable (task 1.6). The policy
                                // disposition still runs below, on the
                                // pre-redelivery snapshot.
                                if is_business(&retry_err) {
                                    err = retry_err;
                                    break;
                                }
                                if attempt + 1 == backoff.max_attempts {
                                    // Retries exhausted — send to handler.
                                    let mut original = original.branch_clone();
                                    original
                                        .input
                                        .set_header(HEADER_REDELIVERED, Value::Bool(true));
                                    original.input.set_header(
                                        HEADER_REDELIVERY_COUNTER,
                                        Value::Number(backoff.max_attempts.into()),
                                    );
                                    original.input.set_header(
                                        HEADER_REDELIVERY_MAX_COUNTER,
                                        Value::Number(backoff.max_attempts.into()),
                                    );
                                    if let Some(ref steps) = policy.on_steps {
                                        let handler = policy_producer.clone().or(dlc.clone());
                                        return execute_on_steps(
                                            original,
                                            retry_err,
                                            steps,
                                            policy.disposition,
                                            handler,
                                        )
                                        .await;
                                    }
                                    original.set_error(retry_err.clone());
                                    let handler = policy_producer.or(dlc);
                                    return forward_or_propagate(original, handler, retry_err)
                                        .await;
                                }
                            }
                        }
                    }
                }
                // No retry configured (or 0 attempts) — send to policy handler or DLC.
                if let Some(ref steps) = policy.on_steps {
                    let handler = policy_producer.or(dlc);
                    return execute_on_steps(original, err, steps, policy.disposition, handler)
                        .await;
                }
                let mut ex = original.branch_clone();
                ex.set_error(err.clone());
                let handler = policy_producer.or(dlc);
                forward_or_propagate(ex, handler, err).await
            } else {
                // No matching policy — forward directly to DLC.
                let mut ex = original;
                ex.set_error(err.clone());
                forward_or_propagate(ex, dlc, err).await
            }
        })
    }
}

/// Record the delegate error on the current span, if one is active and
/// declares an `error` field. The span carries the DELEGATE error while the
/// system-broken log structures BOTH errors (rc-ntpof).
///
/// Shared with the `do_try` arms (bd rc-zgbqq): the catch-failure envelope
/// records the catch error on the active span the same way.
pub(crate) fn record_span_error(delegate_err: &CamelError) {
    let span = tracing::Span::current();
    if !span.is_none() {
        span.record("error", tracing::field::display(delegate_err));
    }
}

/// Forward a failed exchange to the DLC/handler delegate, mapping the
/// result so the ORIGINAL error always wins (rc-ntpof).
///
/// A DELEGATE failure (readiness or call error) is logged and recorded on
/// the span inside `send_to_handler`; here it is discarded and
/// `original_error` propagated instead — a failed delegate must never
/// surface as a successful exchange nor replace the original error.
async fn forward_or_propagate(
    exchange: Exchange,
    producer: Option<BoxProcessor>,
    original_error: CamelError,
) -> Result<Exchange, CamelError> {
    // Non-seam propagate log site (business-error-model 1.6): the handler is
    // configured but its policy chain produced no producer. `code`/`kind`
    // only — `message`/`data` are never serialized.
    if producer.is_none() {
        log_business_propagated(&original_error);
    }
    match send_to_handler(exchange, producer).await {
        Ok(ex) => Ok(ex),
        Err(_delegate) => Err(original_error),
    }
}

async fn send_to_handler(
    exchange: Exchange,
    producer: Option<BoxProcessor>,
) -> Result<Exchange, CamelError> {
    match producer {
        None => {
            // The terminal system-broken record is a non-business diagnostic:
            // business errors surface only via the debug/info/warn policy
            // sites (raise, handled, propagate), never as ERROR (task 1.6).
            if !matches!(
                exchange.error.as_ref().map(CamelError::primary),
                Some(CamelError::Business { .. })
            ) {
                // log-policy: system-broken
                tracing::error!(
                    error = ?exchange.error,
                    "Exchange failed; the configured error handler has no delegate for this error"
                );
            }
            Ok(exchange)
        }
        Some(mut prod) => {
            // Delegate dispatch is its own business-error log site (I2
            // carve-out): `code`/`kind` only — `message`/`data` are never
            // serialized. The disposition path stays silent when a producer
            // is configured so this record is never duplicated.
            if let Some(CamelError::Business { code, kind, .. }) =
                exchange.error.as_ref().map(CamelError::primary)
            {
                tracing::info!(code = %code, kind = %kind, "business error sent to handler");
            }
            match prod.ready().await {
                Err(e) => {
                    // BOTH the original exchange error and the delegate
                    // failure are structured; the span records the DELEGATE
                    // error (rc-ntpof).
                    // log-policy: system-broken
                    tracing::error!(
                        original_error = ?exchange.error,
                        delegate_error = %e,
                        "DLC/handler not ready"
                    );
                    record_span_error(&e);
                    Err(e)
                }
                Ok(svc) => match svc.call(exchange.branch_clone()).await {
                    Ok(ex) => Ok(ex),
                    Err(e) => {
                        // BOTH the original exchange error and the delegate
                        // failure are structured; the span records the
                        // DELEGATE error (rc-ntpof).
                        // log-policy: system-broken
                        tracing::error!(
                            original_error = ?exchange.error,
                            delegate_error = %e,
                            "DLC/handler call failed"
                        );
                        record_span_error(&e);
                        // The delegate error is returned to the caller so no
                        // path can mistake a failed delegate for success.
                        Err(e)
                    }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camel_api::{
        BoxProcessor, BoxProcessorExt, CamelError, Exchange, Message, OutcomePipeline,
        OutcomeSegment, PipelineOutcome, RetryableStep, SyncBoxProcessor, TransactionError,
        TransactionOutcome, Value, error_handler::RedeliveryPolicy,
    };
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    };
    use std::time::Duration;
    use tower::ServiceExt;

    fn make_exchange() -> Exchange {
        Exchange::new(Message::new("test"))
    }

    fn failing_processor() -> BoxProcessor {
        BoxProcessor::from_fn(|_ex| {
            Box::pin(async { Err(CamelError::ProcessorError("boom".into())) })
        })
    }

    fn ok_processor() -> BoxProcessor {
        BoxProcessor::from_fn(|ex| Box::pin(async move { Ok(ex) }))
    }

    fn fail_n_times(n: u32) -> BoxProcessor {
        let count = Arc::new(AtomicU32::new(0));
        BoxProcessor::from_fn(move |ex| {
            let count = Arc::clone(&count);
            Box::pin(async move {
                let c = count.fetch_add(1, Ordering::SeqCst);
                if c < n {
                    Err(CamelError::ProcessorError(format!("attempt {c}")))
                } else {
                    Ok(ex)
                }
            })
        })
    }

    /// Retryable-step double for the graceful-carry hooks: counts invocations
    /// and dispatch-cancel checks so each test pins which hook fired.
    struct CountingRetryableStep {
        calls: Arc<AtomicU32>,
        result: Option<CamelError>,
        dispatch_cancelled_after: Option<u32>,
        checks: Arc<AtomicU32>,
    }

    impl RetryableStep for CountingRetryableStep {
        fn invoke<'a>(
            &'a mut self,
            exchange: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let outcome = if self.result.is_none() {
                PipelineOutcome::Completed(exchange)
            } else {
                PipelineOutcome::Failed(self.result.clone().expect("configured result"))
            };
            Box::pin(async move { outcome })
        }

        fn dispatch_cancelled(&self) -> bool {
            let n = self.checks.fetch_add(1, Ordering::SeqCst) + 1;
            self.dispatch_cancelled_after
                .is_some_and(|limit| n >= limit)
        }
    }

    /// Policy with a short live backoff, so the retry loop has a branch to take.
    fn retry_policy() -> ExceptionPolicy {
        let mut policy = ExceptionPolicy::new(|_| true);
        policy.retry = Some(
            RedeliveryPolicy::new(3)
                .with_initial_delay(Duration::from_millis(1))
                .with_max_delay(Duration::from_millis(2)),
        );
        policy
    }

    #[tokio::test]
    async fn test_ok_passthrough() {
        let svc = ErrorHandlerService::new(ok_processor(), None, vec![]);
        let result = svc.oneshot(make_exchange()).await;
        assert!(result.is_ok());
        assert!(!result.unwrap().has_error());
    }

    #[tokio::test]
    async fn test_error_goes_to_dlc() {
        let received = Arc::new(std::sync::Mutex::new(Vec::<Exchange>::new()));
        let received_clone = Arc::clone(&received);
        let dlc = BoxProcessor::from_fn(move |ex: Exchange| {
            let r = Arc::clone(&received_clone);
            Box::pin(async move {
                r.lock().unwrap().push(ex.clone());
                Ok(ex)
            })
        });

        let svc = ErrorHandlerService::new(failing_processor(), Some(dlc), vec![]);
        let result = svc.oneshot(make_exchange()).await;
        assert!(result.is_ok());
        let ex = result.unwrap();
        assert!(ex.has_error());
        assert_eq!(received.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn test_retry_recovers() {
        let inner = fail_n_times(2);
        let policy = ExceptionPolicy {
            matches: Arc::new(|_| true),
            retry: Some(RedeliveryPolicy {
                max_attempts: 3,
                initial_delay: Duration::from_millis(1),
                multiplier: 1.0,
                max_delay: Duration::from_millis(10),
                jitter_factor: 0.0,
            }),
            handled_by: None,
            on_steps: None,
            disposition: ExceptionDisposition::Propagate,
        };
        let svc = ErrorHandlerService::new(inner, None, vec![(policy, None)]);
        let result = svc.oneshot(make_exchange()).await;
        assert!(result.is_ok());
        assert!(!result.unwrap().has_error());
    }

    #[tokio::test]
    async fn test_retry_exhausted_goes_to_dlc() {
        let inner = fail_n_times(10);
        let received = Arc::new(std::sync::Mutex::new(0u32));
        let received_clone = Arc::clone(&received);
        let dlc = BoxProcessor::from_fn(move |ex: Exchange| {
            let r = Arc::clone(&received_clone);
            Box::pin(async move {
                *r.lock().unwrap() += 1;
                Ok(ex)
            })
        });
        let policy = ExceptionPolicy {
            matches: Arc::new(|_| true),
            retry: Some(RedeliveryPolicy {
                max_attempts: 2,
                initial_delay: Duration::from_millis(1),
                multiplier: 1.0,
                max_delay: Duration::from_millis(10),
                jitter_factor: 0.0,
            }),
            handled_by: None,
            on_steps: None,
            disposition: ExceptionDisposition::Propagate,
        };
        let svc = ErrorHandlerService::new(inner, Some(dlc), vec![(policy, None)]);
        let result = svc.oneshot(make_exchange()).await;
        assert!(result.is_ok());
        assert!(result.unwrap().has_error());
        assert_eq!(*received.lock().unwrap(), 1);
    }

    #[test]
    fn test_poll_ready_delegates_to_inner() {
        use std::sync::atomic::AtomicBool;

        /// A service that returns `Pending` on the first `poll_ready`, then `Ready`.
        #[derive(Clone)]
        struct DelayedReadyService {
            ready: Arc<AtomicBool>,
        }

        impl Service<Exchange> for DelayedReadyService {
            type Response = Exchange;
            type Error = CamelError;
            type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

            fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
                if self.ready.fetch_or(true, Ordering::SeqCst) {
                    // Already marked ready (second+ call) → Ready
                    Poll::Ready(Ok(()))
                } else {
                    // First call → Pending, schedule a wake
                    cx.waker().wake_by_ref();
                    Poll::Pending
                }
            }

            fn call(&mut self, ex: Exchange) -> Self::Future {
                Box::pin(async move { Ok(ex) })
            }
        }

        let waker = futures::task::noop_waker();
        let mut cx = Context::from_waker(&waker);

        let inner = DelayedReadyService {
            ready: Arc::new(AtomicBool::new(false)),
        };
        let mut svc = ErrorHandlerService::new(inner, None, vec![]);

        // First poll_ready: inner returns Pending, so ErrorHandlerService must too.
        let first = Pin::new(&mut svc).poll_ready(&mut cx);
        assert!(first.is_pending(), "expected Pending on first poll_ready");

        // Second poll_ready: inner returns Ready, so ErrorHandlerService must too.
        let second = Pin::new(&mut svc).poll_ready(&mut cx);
        assert!(second.is_ready(), "expected Ready on second poll_ready");
    }

    #[tokio::test]
    async fn test_no_matching_policy_uses_dlc() {
        let received = Arc::new(std::sync::Mutex::new(0u32));
        let received_clone = Arc::clone(&received);
        let dlc = BoxProcessor::from_fn(move |ex: Exchange| {
            let r = Arc::clone(&received_clone);
            Box::pin(async move {
                *r.lock().unwrap() += 1;
                Ok(ex)
            })
        });
        let policy = ExceptionPolicy::new(|e| matches!(e, CamelError::Io(_)));
        let svc = ErrorHandlerService::new(failing_processor(), Some(dlc), vec![(policy, None)]);
        let result = svc.oneshot(make_exchange()).await;
        assert!(result.is_ok());
        assert_eq!(*received.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn test_redelivery_headers_are_set() {
        use camel_api::error_handler::{
            HEADER_REDELIVERED, HEADER_REDELIVERY_COUNTER, HEADER_REDELIVERY_MAX_COUNTER,
            RedeliveryPolicy,
        };

        let inner = fail_n_times(10);
        let received = Arc::new(std::sync::Mutex::new(None));
        let received_clone = Arc::clone(&received);
        let dlc = BoxProcessor::from_fn(move |ex: Exchange| {
            let r = Arc::clone(&received_clone);
            Box::pin(async move {
                *r.lock().unwrap() = Some(ex.clone());
                Ok(ex)
            })
        });

        let policy = ExceptionPolicy {
            matches: Arc::new(|_| true),
            retry: Some(RedeliveryPolicy {
                max_attempts: 2,
                initial_delay: Duration::from_millis(1),
                multiplier: 1.0,
                max_delay: Duration::from_millis(10),
                jitter_factor: 0.0,
            }),
            handled_by: None,
            on_steps: None,
            disposition: ExceptionDisposition::Propagate,
        };

        let svc = ErrorHandlerService::new(inner, Some(dlc), vec![(policy, None)]);
        let _ = svc.oneshot(make_exchange()).await.unwrap();

        let ex = received.lock().unwrap().take().unwrap();
        assert_eq!(
            ex.input.header(HEADER_REDELIVERED),
            Some(&Value::Bool(true))
        );
        assert_eq!(
            ex.input.header(HEADER_REDELIVERY_COUNTER),
            Some(&Value::Number(2.into()))
        );
        assert_eq!(
            ex.input.header(HEADER_REDELIVERY_MAX_COUNTER),
            Some(&Value::Number(2.into()))
        );
    }

    #[tokio::test]
    async fn test_jitter_produces_varying_delays_in_retry_flow() {
        use std::time::Instant;

        let inner = fail_n_times(10);
        let received = Arc::new(std::sync::Mutex::new(None));
        let received_clone = Arc::clone(&received);
        let dlc = BoxProcessor::from_fn(move |ex: Exchange| {
            let r = Arc::clone(&received_clone);
            Box::pin(async move {
                *r.lock().unwrap() = Some(ex.clone());
                Ok(ex)
            })
        });

        let policy = ExceptionPolicy {
            matches: Arc::new(|_| true),
            retry: Some(RedeliveryPolicy {
                max_attempts: 5,
                initial_delay: Duration::from_millis(20),
                multiplier: 1.0,
                max_delay: Duration::from_millis(100),
                jitter_factor: 0.5,
            }),
            handled_by: None,
            on_steps: None,
            disposition: ExceptionDisposition::Propagate,
        };

        let start = Instant::now();
        let svc = ErrorHandlerService::new(inner, Some(dlc), vec![(policy, None)]);
        let _ = svc.oneshot(make_exchange()).await.unwrap();
        let elapsed = start.elapsed();

        assert!(
            received.lock().unwrap().is_some(),
            "DLC should have received exchange"
        );

        assert!(
            elapsed >= Duration::from_millis(50),
            "5 retries with 20ms base delay should take at least 50ms (with jitter low bound)"
        );

        assert!(
            elapsed <= Duration::from_millis(500),
            "5 retries with 20ms base delay + 50% jitter should not exceed 500ms"
        );
    }

    #[tokio::test]
    async fn test_on_steps_handled_true_consumes_error() {
        use tower::ServiceExt;

        let steps_pipeline = BoxProcessor::new(tower::service_fn(|mut ex: Exchange| {
            ex.input.body = camel_api::Body::Bytes("handled".into());
            async move { Ok(ex) }
        }));
        let policy = ExceptionPolicy {
            matches: Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: Some(SyncBoxProcessor::new(steps_pipeline)),
            disposition: ExceptionDisposition::Handled,
        };
        let inner = tower::service_fn(|_ex: Exchange| async {
            Err::<Exchange, CamelError>(CamelError::RouteError("fail".to_string()))
        });
        let mut svc = ErrorHandlerService::new(inner, None, vec![(policy, None)]);
        let ex = Exchange::default();
        let result = svc.ready().await.unwrap().call(ex).await.unwrap();
        assert!(result.error.is_none(), "handled:true should clear error");
        assert!(matches!(result.input.body, camel_api::Body::Bytes(_)));
    }

    #[tokio::test]
    async fn test_on_steps_handled_false_propagates_error() {
        use tower::ServiceExt;

        let steps_pipeline = BoxProcessor::new(tower::service_fn(|mut ex: Exchange| {
            ex.input.body = camel_api::Body::Bytes("handled".into());
            async move { Ok(ex) }
        }));
        let policy = ExceptionPolicy {
            matches: Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: Some(SyncBoxProcessor::new(steps_pipeline)),
            disposition: ExceptionDisposition::Propagate,
        };
        let inner = tower::service_fn(|_ex: Exchange| async {
            Err::<Exchange, CamelError>(CamelError::RouteError("fail".to_string()))
        });
        let mut svc = ErrorHandlerService::new(inner, None, vec![(policy, None)]);
        let ex = Exchange::default();
        let result = svc.ready().await.unwrap().call(ex).await;
        assert!(result.is_err(), "handled:false should propagate error");
    }

    // --- Readiness error capture tests ---
    //
    // ErrorHandlerService must capture readiness errors (poll_ready returning Err)
    // and route them through retry/onException/DLC instead of propagating raw.

    /// A service whose `poll_ready` always returns `Ready(Err(...))` but whose
    /// `call` returns `Ok`. This simulates a permanently-not-ready endpoint.
    #[derive(Clone)]
    struct ReadinessFailService {
        error: CamelError,
    }

    impl ReadinessFailService {
        fn new(error: CamelError) -> Self {
            Self { error }
        }
    }

    impl Service<Exchange> for ReadinessFailService {
        type Response = Exchange;
        type Error = CamelError;
        type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

        fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Err(self.error.clone()))
        }

        fn call(&mut self, ex: Exchange) -> Self::Future {
            // call() should never be reached if poll_ready returns Err,
            // but Tower's ready().await on a clone will re-encounter the readiness error.
            Box::pin(async move { Ok(ex) })
        }
    }

    #[tokio::test]
    async fn test_readiness_error_goes_to_dlc() {
        let readiness_err = CamelError::ProcessorError("readiness-fail".into());
        let inner = ReadinessFailService {
            error: readiness_err,
        };

        let received = Arc::new(std::sync::Mutex::new(Vec::<Exchange>::new()));
        let received_clone = Arc::clone(&received);
        let dlc = BoxProcessor::from_fn(move |ex: Exchange| {
            let r = Arc::clone(&received_clone);
            Box::pin(async move {
                r.lock().unwrap().push(ex.clone());
                Ok(ex)
            })
        });

        let svc = ErrorHandlerService::new(inner, Some(dlc), vec![]);
        let result = svc.oneshot(make_exchange()).await;

        // The error must be absorbed (Ok), not propagated raw (Err).
        assert!(
            result.is_ok(),
            "readiness error should be captured and sent to DLC, got: {:?}",
            result
        );
        let ex = result.unwrap();
        assert!(ex.has_error(), "exchange should carry the readiness error");
        assert_eq!(
            received.lock().unwrap().len(),
            1,
            "DLC should have received the exchange exactly once"
        );
    }

    #[tokio::test]
    async fn test_readiness_error_goes_to_matching_policy() {
        let readiness_err = CamelError::ProcessorError("readiness-fail".into());
        let inner = ReadinessFailService {
            error: readiness_err,
        };

        let steps_pipeline = BoxProcessor::new(tower::service_fn(|mut ex: Exchange| {
            ex.input.body = camel_api::Body::Bytes("handled-readiness".into());
            async move { Ok(ex) }
        }));
        let policy = ExceptionPolicy {
            matches: Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: Some(SyncBoxProcessor::new(steps_pipeline)),
            disposition: ExceptionDisposition::Handled,
        };

        let svc = ErrorHandlerService::new(inner, None, vec![(policy, None)]);
        let result = svc.oneshot(make_exchange()).await;

        // The error must be absorbed and routed to the on_steps handler.
        assert!(
            result.is_ok(),
            "readiness error should be captured by policy, got: {:?}",
            result
        );
        let ex = result.unwrap();
        assert!(ex.error.is_none(), "handled:true should clear error");
        assert!(
            matches!(ex.input.body, camel_api::Body::Bytes(_)),
            "on_steps should have modified the body"
        );
    }

    #[test]
    fn test_poll_ready_converts_readiness_error_to_ok() {
        let readiness_err = CamelError::ProcessorError("readiness-fail".into());
        let inner = ReadinessFailService {
            error: readiness_err,
        };
        let mut svc = ErrorHandlerService::new(inner, None, vec![]);

        let waker = futures::task::noop_waker();
        let mut cx = Context::from_waker(&waker);

        // poll_ready must NOT propagate the readiness error — convert to Ok.
        let poll = Pin::new(&mut svc).poll_ready(&mut cx);
        match poll {
            Poll::Ready(Ok(())) => { /* correct */ }
            Poll::Ready(Err(e)) => panic!("poll_ready leaked readiness error: {:?}", e),
            Poll::Pending => panic!("poll_ready should be Ready for readiness errors"),
        }
    }

    // --- invoke_processor tests ---

    #[tokio::test]
    async fn test_invoke_processor_returns_ok_on_success() {
        let mut svc = ok_processor();
        let ex = make_exchange();
        let result = invoke_processor(&mut svc, ex).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_invoke_processor_captures_readiness_error() {
        let mut failing_ready: BoxProcessor = BoxProcessor::new(ReadinessFailService::new(
            CamelError::ProcessorError("not ready".into()),
        ));
        let ex = make_exchange();
        let result = invoke_processor(&mut failing_ready, ex).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_on_steps_handled_true_clears_exception_properties() {
        use tower::ServiceExt;

        let steps_pipeline = BoxProcessor::new(tower::service_fn(|mut ex: Exchange| {
            ex.input.body = camel_api::Body::Bytes("handled".into());
            async move { Ok(ex) }
        }));
        let policy = ExceptionPolicy {
            matches: Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: Some(SyncBoxProcessor::new(steps_pipeline)),
            disposition: ExceptionDisposition::Handled,
        };
        let inner = tower::service_fn(|_ex: Exchange| async {
            Err::<Exchange, CamelError>(CamelError::RouteError("fail".to_string()))
        });
        let mut svc = ErrorHandlerService::new(inner, None, vec![(policy, None)]);
        let ex = Exchange::default();
        let result = svc.ready().await.unwrap().call(ex).await.unwrap();
        assert!(result.error.is_none(), "handled:true should clear error");
        assert!(
            !result
                .properties
                .contains_key(camel_api::exchange::PROPERTY_EXCEPTION_MESSAGE),
            "handled:true should clear exception properties"
        );
        assert!(
            !result
                .properties
                .contains_key(camel_api::exchange::PROPERTY_EXCEPTION_KIND),
            "handled:true should clear exception kind property"
        );
        assert!(
            !result
                .properties
                .contains_key(camel_api::exchange::PROPERTY_EXCEPTION_CAUGHT),
            "handled:true should clear exception caught property"
        );
    }

    // ── DefaultRouteErrorHandler tests ──

    #[test]
    fn test_match_policy_returns_id_for_matching_error() {
        let handler = DefaultRouteErrorHandler::new(
            None,
            vec![(
                ExceptionPolicy::new(|e| matches!(e, CamelError::ProcessorError(_))),
                None,
            )],
        );
        let id = handler.match_policy(&CamelError::ProcessorError("test".into()));
        assert_eq!(id, Some(PolicyId(0)));
    }

    #[test]
    fn test_match_policy_returns_none_for_unmatched() {
        let handler = DefaultRouteErrorHandler::new(None, vec![]);
        let id = handler.match_policy(&CamelError::ProcessorError("test".into()));
        assert_eq!(id, None);
    }

    // ── retry_step tests ──

    #[tokio::test]
    async fn test_retry_step_succeeds_on_second_attempt() {
        let mut policy = ExceptionPolicy::new(|_| true);
        policy.retry = Some(RedeliveryPolicy::new(3));
        let handler = DefaultRouteErrorHandler::new(None, vec![(policy, None)]);
        let mut step = fail_n_times(1); // fails once, then succeeds
        let ex = make_exchange();
        let outcome = handler
            .retry_step(
                Some(PolicyId(0)),
                &mut step,
                ex,
                CamelError::ProcessorError("attempt 0".into()),
            )
            .await;
        assert!(matches!(outcome, RetryOutcome::Recovered(_)));
    }

    #[tokio::test]
    async fn test_retry_step_exhausted_when_all_fail() {
        let mut policy = ExceptionPolicy::new(|_| true);
        policy.retry = Some(RedeliveryPolicy::new(3));
        let handler = DefaultRouteErrorHandler::new(None, vec![(policy, None)]);
        let mut step = failing_processor();
        let ex = make_exchange();
        let outcome = handler
            .retry_step(
                Some(PolicyId(0)),
                &mut step,
                ex,
                CamelError::ProcessorError("boom".into()),
            )
            .await;
        assert!(matches!(outcome, RetryOutcome::Exhausted { .. }));
    }

    #[tokio::test]
    async fn test_retry_step_no_policy_returns_exhausted_immediately() {
        let handler = DefaultRouteErrorHandler::new(None, vec![]);
        let mut step = ok_processor();
        let ex = make_exchange();
        let outcome = handler
            .retry_step(
                None,
                &mut step,
                ex,
                CamelError::ProcessorError("boom".into()),
            )
            .await;
        assert!(matches!(
            outcome,
            RetryOutcome::Exhausted { policy: None, .. }
        ));
    }

    #[tokio::test]
    async fn retry_step_does_not_retry_a_carried_graceful_stop() {
        let handler = DefaultRouteErrorHandler::new(None, vec![(retry_policy(), None)]);
        let calls = Arc::new(AtomicU32::new(0));
        let checks = Arc::new(AtomicU32::new(0));
        let mut step = CountingRetryableStep {
            calls: Arc::clone(&calls),
            result: None,
            dispatch_cancelled_after: None,
            checks: Arc::clone(&checks),
        };
        let incoming =
            CamelError::ConsumerStopping.with_cleanup(cleanup(), TransactionOutcome::Detached);

        let outcome = handler
            .retry_step(Some(PolicyId(0)), &mut step, make_exchange(), incoming)
            .await;

        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "a carried graceful stop must never be redelivered"
        );
        match outcome {
            RetryOutcome::Exhausted { error, policy, .. } => {
                assert_eq!(policy, Some(PolicyId(0)), "the incoming policy id is kept");
                match error {
                    CamelError::WithCleanup {
                        primary,
                        cleanup: carried_cleanup,
                        outcome: carried_outcome,
                    } => {
                        assert!(matches!(*primary, CamelError::ConsumerStopping));
                        assert_eq!(carried_cleanup, cleanup());
                        assert_eq!(carried_outcome, TransactionOutcome::Detached);
                    }
                    other => panic!("expected the carry intact, got {other:?}"),
                }
            }
            other => panic!("expected Exhausted, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn retry_step_does_not_redeliver_a_carried_graceful_stop_from_an_attempt() {
        let handler = DefaultRouteErrorHandler::new(None, vec![(retry_policy(), None)]);
        let calls = Arc::new(AtomicU32::new(0));
        let checks = Arc::new(AtomicU32::new(0));
        let mut step = CountingRetryableStep {
            calls: Arc::clone(&calls),
            result: Some(
                CamelError::ConsumerStopping.with_cleanup(cleanup(), TransactionOutcome::Detached),
            ),
            dispatch_cancelled_after: None,
            checks: Arc::clone(&checks),
        };

        let outcome = handler
            .retry_step(
                Some(PolicyId(0)),
                &mut step,
                make_exchange(),
                CamelError::ProcessorError("initial".into()),
            )
            .await;

        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "an attempt's carried stop must stop the loop after one invocation"
        );
        match outcome {
            RetryOutcome::Exhausted {
                exchange,
                error,
                policy,
            } => {
                assert_eq!(policy, Some(PolicyId(0)), "the incoming policy id is kept");
                assert!(
                    exchange.input.header(HEADER_REDELIVERED).is_none(),
                    "the attempt's carry is exhausted before any redelivery header is set"
                );
                match error {
                    CamelError::WithCleanup {
                        primary,
                        cleanup: carried_cleanup,
                        outcome: carried_outcome,
                    } => {
                        assert!(matches!(*primary, CamelError::ConsumerStopping));
                        assert_eq!(carried_cleanup, cleanup());
                        assert_eq!(carried_outcome, TransactionOutcome::Detached);
                    }
                    other => panic!("expected the attempt's carry intact, got {other:?}"),
                }
            }
            other => panic!("expected Exhausted, got {other:?}"),
        }
    }

    /// "Retries" here means the ordinary retry decision runs: a carried
    /// business error follows the business policy (zero declarative
    /// redeliveries) and comes back as the same carry — the graceful branch
    /// must not swallow it.
    #[tokio::test]
    async fn retry_step_still_retries_a_carried_business_error() {
        let handler = DefaultRouteErrorHandler::new(None, vec![(retry_policy(), None)]);
        let calls = Arc::new(AtomicU32::new(0));
        let checks = Arc::new(AtomicU32::new(0));
        let mut step = CountingRetryableStep {
            calls: Arc::clone(&calls),
            result: None,
            dispatch_cancelled_after: None,
            checks: Arc::clone(&checks),
        };
        let incoming = CamelError::Business {
            code: "ORDER_NOT_FOUND".into(),
            kind: "not-found".into(),
            message: "m".into(),
            data: None,
        }
        .with_cleanup(cleanup(), TransactionOutcome::Detached);

        let outcome = handler
            .retry_step(Some(PolicyId(0)), &mut step, make_exchange(), incoming)
            .await;

        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "business errors are never redelivered"
        );
        match outcome {
            RetryOutcome::Exhausted { error, policy, .. } => {
                assert_eq!(policy, Some(PolicyId(0)));
                match error {
                    CamelError::WithCleanup { primary, .. } => match *primary {
                        CamelError::Business { code, kind, .. } => {
                            assert_eq!(code, "ORDER_NOT_FOUND");
                            assert_eq!(kind, "not-found");
                        }
                        other => panic!("expected the business carry, got {other:?}"),
                    },
                    other => panic!("expected the business carry, got {other:?}"),
                }
            }
            other => panic!("expected Exhausted, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn retry_step_graceful_rule_is_scoped_to_a_stop_carry() {
        let handler = DefaultRouteErrorHandler::new(None, vec![(retry_policy(), None)]);

        // (a) a carry over a technical primary keeps the ordinary path.
        let calls = Arc::new(AtomicU32::new(0));
        let checks = Arc::new(AtomicU32::new(0));
        let mut step = CountingRetryableStep {
            calls: Arc::clone(&calls),
            result: None,
            dispatch_cancelled_after: None,
            checks: Arc::clone(&checks),
        };
        let carried_technical = CamelError::ProcessorError("boom".into())
            .with_cleanup(cleanup(), TransactionOutcome::Detached);
        let outcome = handler
            .retry_step(
                Some(PolicyId(0)),
                &mut step,
                make_exchange(),
                carried_technical,
            )
            .await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(matches!(outcome, RetryOutcome::Recovered(_)));

        // (b) a bare stop keeps its pre-existing path.
        let calls = Arc::new(AtomicU32::new(0));
        let checks = Arc::new(AtomicU32::new(0));
        let mut step = CountingRetryableStep {
            calls: Arc::clone(&calls),
            result: None,
            dispatch_cancelled_after: None,
            checks: Arc::clone(&checks),
        };
        let outcome = handler
            .retry_step(
                Some(PolicyId(0)),
                &mut step,
                make_exchange(),
                CamelError::ConsumerStopping,
            )
            .await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(matches!(outcome, RetryOutcome::Recovered(_)));

        // (c) the rule's scope: a carry over a stop only.
        let carried_business = CamelError::Business {
            code: "ORDER_NOT_FOUND".into(),
            kind: "not-found".into(),
            message: "m".into(),
            data: None,
        }
        .with_cleanup(cleanup(), TransactionOutcome::Detached);
        let carried_stop =
            CamelError::ConsumerStopping.with_cleanup(cleanup(), TransactionOutcome::Detached);
        assert!(!super::is_carry_graceful_stop(&carried_business));
        assert!(!super::is_carry_graceful_stop(
            &CamelError::ConsumerStopping
        ));
        assert!(super::is_carry_graceful_stop(&carried_stop));
    }

    #[tokio::test]
    async fn retry_step_dispatch_hook_preserves_a_carried_technical_error() {
        let handler = DefaultRouteErrorHandler::new(None, vec![(retry_policy(), None)]);
        let calls = Arc::new(AtomicU32::new(0));
        let checks = Arc::new(AtomicU32::new(0));
        let mut step = CountingRetryableStep {
            calls: Arc::clone(&calls),
            result: None,
            dispatch_cancelled_after: Some(1),
            checks: Arc::clone(&checks),
        };
        let incoming = CamelError::ProcessorError("boom".into())
            .with_cleanup(cleanup(), TransactionOutcome::Detached);

        let outcome = handler
            .retry_step(Some(PolicyId(0)), &mut step, make_exchange(), incoming)
            .await;

        assert_eq!(calls.load(Ordering::SeqCst), 0);
        match outcome {
            RetryOutcome::Exhausted { error, .. } => match error {
                CamelError::WithCleanup {
                    primary,
                    cleanup: carried_cleanup,
                    outcome: carried_outcome,
                } => {
                    assert!(matches!(*primary, CamelError::ProcessorError(m) if m == "boom"));
                    assert_eq!(carried_cleanup, cleanup());
                    assert_eq!(carried_outcome, TransactionOutcome::Detached);
                }
                other => panic!("expected the carry intact, got {other:?}"),
            },
            other => panic!("expected Exhausted, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn retry_step_dispatch_hook_preserves_a_carry_between_attempts() {
        let handler = DefaultRouteErrorHandler::new(None, vec![(retry_policy(), None)]);
        let calls = Arc::new(AtomicU32::new(0));
        let checks = Arc::new(AtomicU32::new(0));
        let mut step = CountingRetryableStep {
            calls: Arc::clone(&calls),
            result: None,
            dispatch_cancelled_after: Some(2),
            checks: Arc::clone(&checks),
        };
        let incoming = CamelError::ProcessorError("initial".into())
            .with_cleanup(cleanup(), TransactionOutcome::Detached);

        let outcome = handler
            .retry_step(Some(PolicyId(0)), &mut step, make_exchange(), incoming)
            .await;

        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            checks.load(Ordering::SeqCst),
            2,
            "the hook must fire on the pre-invoke check after the backoff sleep"
        );
        match outcome {
            RetryOutcome::Exhausted { error, .. } => match error {
                CamelError::WithCleanup {
                    primary,
                    cleanup: carried_cleanup,
                    outcome: carried_outcome,
                } => {
                    assert!(matches!(*primary, CamelError::ProcessorError(m) if m == "initial"));
                    assert_eq!(carried_cleanup, cleanup());
                    assert_eq!(carried_outcome, TransactionOutcome::Detached);
                }
                other => panic!("expected the initial carry intact, got {other:?}"),
            },
            other => panic!("expected Exhausted, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn retry_step_dispatch_hook_preserves_a_carry_after_an_attempt() {
        let handler = DefaultRouteErrorHandler::new(None, vec![(retry_policy(), None)]);
        let calls = Arc::new(AtomicU32::new(0));
        let checks = Arc::new(AtomicU32::new(0));
        let mut step = CountingRetryableStep {
            calls: Arc::clone(&calls),
            result: Some(
                CamelError::ProcessorError("attempt".into())
                    .with_cleanup(cleanup(), TransactionOutcome::Detached),
            ),
            dispatch_cancelled_after: Some(3),
            checks: Arc::clone(&checks),
        };

        let outcome = handler
            .retry_step(
                Some(PolicyId(0)),
                &mut step,
                make_exchange(),
                CamelError::ProcessorError("initial".into()),
            )
            .await;

        assert_eq!(calls.load(Ordering::SeqCst), 1);
        match outcome {
            RetryOutcome::Exhausted { error, .. } => match error {
                CamelError::WithCleanup {
                    primary,
                    cleanup: carried_cleanup,
                    outcome: carried_outcome,
                } => {
                    assert!(matches!(*primary, CamelError::ProcessorError(m) if m == "attempt"));
                    assert_eq!(carried_cleanup, cleanup());
                    assert_eq!(carried_outcome, TransactionOutcome::Detached);
                }
                other => panic!("expected the attempt's carry intact, got {other:?}"),
            },
            other => panic!("expected Exhausted, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn retry_step_dispatch_hook_preserves_a_carry_from_the_latest_attempt() {
        let handler = DefaultRouteErrorHandler::new(None, vec![(retry_policy(), None)]);
        let calls = Arc::new(AtomicU32::new(0));
        let checks = Arc::new(AtomicU32::new(0));
        let mut step = CountingRetryableStep {
            calls: Arc::clone(&calls),
            result: Some(
                CamelError::ProcessorError("attempt".into())
                    .with_cleanup(cleanup(), TransactionOutcome::Detached),
            ),
            // 1 pre-loop, 2 pre-invoke attempt 0, 3 post-attempt 0,
            // 4 pre-invoke attempt 1.
            dispatch_cancelled_after: Some(4),
            checks: Arc::clone(&checks),
        };

        let outcome = handler
            .retry_step(
                Some(PolicyId(0)),
                &mut step,
                make_exchange(),
                CamelError::ProcessorError("initial".into()),
            )
            .await;

        assert_eq!(calls.load(Ordering::SeqCst), 1);
        match outcome {
            RetryOutcome::Exhausted { error, .. } => match error {
                CamelError::WithCleanup {
                    primary,
                    cleanup: carried_cleanup,
                    outcome: carried_outcome,
                } => {
                    assert!(matches!(*primary, CamelError::ProcessorError(m) if m == "attempt"));
                    assert_eq!(carried_cleanup, cleanup());
                    assert_eq!(carried_outcome, TransactionOutcome::Detached);
                }
                other => panic!("expected the latest attempt's carry intact, got {other:?}"),
            },
            other => panic!("expected Exhausted, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn retry_step_dispatch_hook_still_synthesises_stop_for_a_bare_error() {
        let handler = DefaultRouteErrorHandler::new(None, vec![(retry_policy(), None)]);
        let calls = Arc::new(AtomicU32::new(0));
        let checks = Arc::new(AtomicU32::new(0));
        let mut step = CountingRetryableStep {
            calls: Arc::clone(&calls),
            result: None,
            dispatch_cancelled_after: Some(1),
            checks: Arc::clone(&checks),
        };

        let outcome = handler
            .retry_step(
                Some(PolicyId(0)),
                &mut step,
                make_exchange(),
                CamelError::ProcessorError("boom".into()),
            )
            .await;

        assert_eq!(calls.load(Ordering::SeqCst), 0);
        match outcome {
            RetryOutcome::Exhausted { error, .. } => {
                assert!(matches!(error, CamelError::ConsumerStopping));
            }
            other => panic!("expected Exhausted, got {other:?}"),
        }
    }

    // ── handle_step tests ──

    #[tokio::test]
    async fn test_handle_step_propagate_sends_to_dlc() {
        let dlc = BoxProcessor::from_fn(|ex| Box::pin(async move { Ok(ex) }));
        let handler = DefaultRouteErrorHandler::new(Some(dlc), vec![]);
        let ex = make_exchange();
        let result = handler
            .handle_step(None, ex, CamelError::ProcessorError("boom".into()))
            .await;
        assert!(matches!(result, Ok(StepDisposition::Propagate(_))));
    }

    #[tokio::test]
    async fn test_handle_step_handled_uses_handler_output() {
        let handler_producer = BoxProcessor::from_fn(|mut ex| {
            Box::pin(async move {
                ex.input.set_header("processed_by", Value::Bool(true));
                Ok(ex)
            })
        });
        let policy = ExceptionPolicy {
            matches: std::sync::Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: None,
            disposition: ExceptionDisposition::Handled,
        };
        let handler = DefaultRouteErrorHandler::new(None, vec![(policy, Some(handler_producer))]);
        let mut ex = make_exchange();
        ex.set_error(CamelError::ProcessorError("boom".into()));
        let result = handler
            .handle_step(
                Some(PolicyId(0)),
                ex,
                CamelError::ProcessorError("boom".into()),
            )
            .await;
        match result {
            Ok(StepDisposition::Handled(ex)) => {
                assert!(!ex.has_error(), "error should be cleared");
                assert_eq!(
                    ex.input.header("processed_by"),
                    Some(&Value::Bool(true)),
                    "should use handler's output exchange"
                );
            }
            other => panic!("expected Handled, got {:?}", other.is_ok()),
        }
    }

    #[tokio::test]
    async fn test_handle_step_continued_clears_error() {
        let policy = ExceptionPolicy {
            matches: std::sync::Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: None,
            disposition: ExceptionDisposition::Continued,
        };
        let handler = DefaultRouteErrorHandler::new(None, vec![(policy, None)]);
        let mut ex = make_exchange();
        ex.set_error(CamelError::ProcessorError("boom".into()));
        let result = handler
            .handle_step(
                Some(PolicyId(0)),
                ex,
                CamelError::ProcessorError("boom".into()),
            )
            .await;
        match result {
            Ok(StepDisposition::Continued(ex)) => assert!(!ex.has_error()),
            other => panic!("expected Continued, got {:?}", other.is_ok()),
        }
    }

    #[tokio::test]
    async fn test_handle_step_with_on_steps_handled() {
        let steps_pipeline = BoxProcessor::new(tower::service_fn(|mut ex: Exchange| {
            ex.input.body = camel_api::Body::Bytes("on_steps_ran".into());
            async move { Ok(ex) }
        }));
        let policy = ExceptionPolicy {
            matches: std::sync::Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: Some(SyncBoxProcessor::new(steps_pipeline)),
            disposition: ExceptionDisposition::Handled,
        };
        let handler = DefaultRouteErrorHandler::new(None, vec![(policy, None)]);
        let mut ex = make_exchange();
        ex.set_error(CamelError::ProcessorError("boom".into()));
        let result = handler
            .handle_step(
                Some(PolicyId(0)),
                ex,
                CamelError::ProcessorError("boom".into()),
            )
            .await;
        match result {
            Ok(StepDisposition::Handled(ex)) => {
                assert!(!ex.has_error(), "error should be cleared");
                assert!(
                    matches!(ex.input.body, camel_api::Body::Bytes(_)),
                    "on_steps should have modified the body"
                );
            }
            other => panic!("expected Handled, got: {}", other.is_ok()),
        }
    }

    #[tokio::test]
    async fn test_handle_step_dlc_failure_propagates() {
        let failing_dlc = BoxProcessor::from_fn(|_| {
            Box::pin(async { Err(CamelError::ProcessorError("dlc broken".into())) })
        });
        let handler = DefaultRouteErrorHandler::new(Some(failing_dlc), vec![]);
        let ex = make_exchange();
        let result = handler
            .handle_step(None, ex, CamelError::ProcessorError("original".into()))
            .await;
        assert!(
            matches!(result, Ok(StepDisposition::Propagate(_))),
            "DLC failure should still return Propagate with original error"
        );
    }

    // ── handle_boundary tests ──

    #[tokio::test]
    async fn test_handle_boundary_security_error_goes_to_dlc() {
        let dlc_count = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let count_clone = dlc_count.clone();
        let dlc = BoxProcessor::from_fn(move |ex| {
            let c = count_clone.clone();
            Box::pin(async move {
                c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(ex)
            })
        });
        let handler = DefaultRouteErrorHandler::new(Some(dlc), vec![]);
        let ex = make_exchange();
        let result = handler
            .handle_boundary(
                BoundaryKind::Security,
                ex,
                CamelError::Unauthorized("denied".into()),
            )
            .await;
        assert!(result.is_ok());
        assert_eq!(dlc_count.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn test_handle_boundary_handled_clears_error() {
        let policy = ExceptionPolicy {
            matches: std::sync::Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: None,
            disposition: ExceptionDisposition::Handled,
        };
        let handler = DefaultRouteErrorHandler::new(None, vec![(policy, None)]);
        let ex = make_exchange();
        let result = handler
            .handle_boundary(
                BoundaryKind::Security,
                ex,
                CamelError::Unauthorized("denied".into()),
            )
            .await;
        assert!(result.is_ok());
        assert!(
            !result.unwrap().has_error(),
            "Handled disposition should clear error"
        );
    }

    #[tokio::test]
    async fn test_handle_boundary_propagate_preserves_error() {
        let policy = ExceptionPolicy {
            matches: std::sync::Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: None,
            disposition: ExceptionDisposition::Propagate,
        };
        let handler = DefaultRouteErrorHandler::new(None, vec![(policy, None)]);
        let ex = make_exchange();
        let result = handler
            .handle_boundary(
                BoundaryKind::CircuitBreaker,
                ex,
                CamelError::CircuitOpen("open".into()),
            )
            .await;
        assert!(result.is_ok(), "boundary errors always return Ok");
        assert!(
            result.unwrap().has_error(),
            "Propagate disposition should preserve error"
        );
    }

    #[tokio::test]
    async fn test_handle_boundary_continued_preserves_error_like_propagate() {
        let dlc_count = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let count_clone = dlc_count.clone();
        let dlc = BoxProcessor::from_fn(move |ex| {
            let c = count_clone.clone();
            Box::pin(async move {
                c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(ex)
            })
        });
        let policy = ExceptionPolicy {
            matches: std::sync::Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: None,
            disposition: ExceptionDisposition::Continued,
        };
        let handler = DefaultRouteErrorHandler::new(Some(dlc), vec![(policy, None)]);
        let ex = make_exchange();
        let result = handler
            .handle_boundary(
                BoundaryKind::Security,
                ex,
                CamelError::Unauthorized("denied".into()),
            )
            .await;
        assert!(result.is_ok(), "boundary errors always return Ok");
        assert!(
            result.unwrap().has_error(),
            "Continued at boundary should preserve error"
        );
        assert_eq!(
            dlc_count.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "DLC should be called"
        );
    }

    #[tokio::test]
    async fn test_handle_boundary_with_on_steps_handled() {
        let steps_pipeline = BoxProcessor::new(tower::service_fn(|mut ex: Exchange| {
            ex.input.body = camel_api::Body::Bytes("on_steps_ran".into());
            async move { Ok(ex) }
        }));
        let policy = ExceptionPolicy {
            matches: std::sync::Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: Some(SyncBoxProcessor::new(steps_pipeline)),
            disposition: ExceptionDisposition::Handled,
        };
        let handler = DefaultRouteErrorHandler::new(None, vec![(policy, None)]);
        let ex = make_exchange();
        let result = handler
            .handle_boundary(
                BoundaryKind::Security,
                ex,
                CamelError::Unauthorized("denied".into()),
            )
            .await;
        assert!(result.is_ok(), "boundary errors always return Ok");
        let ex = result.unwrap();
        assert!(!ex.has_error(), "Handled disposition should clear error");
        assert!(
            matches!(ex.input.body, camel_api::Body::Bytes(_)),
            "on_steps should have modified the body"
        );
    }

    #[tokio::test]
    async fn retry_step_segment_stop_maps_to_retry_outcome_stopped() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        #[derive(Clone)]
        struct StoppingSegment {
            n: Arc<AtomicUsize>,
        }
        impl OutcomePipeline for StoppingSegment {
            fn clone_box(&self) -> Box<dyn OutcomePipeline> {
                Box::new(self.clone())
            }
            fn run<'a>(
                &'a mut self,
                ex: Exchange,
            ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
                let n = self.n.clone();
                Box::pin(async move {
                    n.fetch_add(1, Ordering::SeqCst);
                    PipelineOutcome::Stopped(ex)
                })
            }
        }

        let call_count = Arc::new(AtomicUsize::new(0));
        let seg = OutcomeSegment::new(Box::new(StoppingSegment {
            n: call_count.clone(),
        }));
        let mut retryable: Box<dyn RetryableStep> = Box::new(seg);

        let mut policy = ExceptionPolicy::new(|_e: &CamelError| true);
        policy.retry = Some(RedeliveryPolicy::new(3));
        let handler = DefaultRouteErrorHandler::new(None, vec![(policy, None)]);

        let original = Exchange::new(Message::new("retry-me"));
        let err = CamelError::ProcessorError("trigger retry".into());
        let outcome = handler
            .retry_step(Some(PolicyId(0)), retryable.as_mut(), original, err)
            .await;

        assert!(
            matches!(outcome, RetryOutcome::Stopped(_)),
            "Segment Stop must map to RetryOutcome::Stopped, got {:?}",
            outcome
        );
        assert_eq!(
            call_count.load(Ordering::SeqCst),
            1,
            "Stop must short-circuit retry — only 1 invoke expected, got {}",
            call_count.load(Ordering::SeqCst)
        );
    }

    #[tokio::test]
    async fn retry_step_new_signature_works_with_dlc_producer() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        #[derive(Clone)]
        struct CountingProducer {
            count: Arc<AtomicUsize>,
            succeed_on: usize,
        }
        impl tower::Service<Exchange> for CountingProducer {
            type Response = Exchange;
            type Error = CamelError;
            type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;
            fn poll_ready(
                &mut self,
                _cx: &mut std::task::Context<'_>,
            ) -> std::task::Poll<Result<(), Self::Error>> {
                std::task::Poll::Ready(Ok(()))
            }
            fn call(&mut self, ex: Exchange) -> Self::Future {
                let n = self.count.fetch_add(1, Ordering::SeqCst);
                let succeed_on = self.succeed_on;
                Box::pin(async move {
                    if n >= succeed_on {
                        Ok(ex)
                    } else {
                        Err(CamelError::ProcessorError("retry".into()))
                    }
                })
            }
        }

        let count = Arc::new(AtomicUsize::new(0));
        let producer = CountingProducer {
            count: count.clone(),
            succeed_on: 2,
        };
        let sync_bp = SyncBoxProcessor::new(BoxProcessor::new(producer));
        let bp1 = sync_bp.clone_inner();
        let bp2 = sync_bp.clone_inner();
        let mut retryable1: Box<dyn RetryableStep> = Box::new(bp1);
        let mut retryable2: Box<dyn RetryableStep> = Box::new(bp2);

        let ex = Exchange::new(Message::new("dlc"));
        let outcome1 = retryable1.invoke(ex.clone()).await;
        let outcome2 = retryable2.invoke(ex).await;
        assert!(matches!(outcome1, PipelineOutcome::Failed(_)));
        assert!(matches!(outcome2, PipelineOutcome::Failed(_)));
        assert_eq!(
            count.load(Ordering::SeqCst),
            2,
            "DLC producer must be invoked exactly twice through SyncBoxProcessor"
        );
        drop(retryable1);
        drop(retryable2);
        drop(sync_bp);
    }

    // ── use_original_message tests ──

    #[tokio::test]
    async fn test_use_original_message_restores_body_before_dlc() {
        // Verifies that when the extension is set, handle_step restores the
        // original message body before the DLC sees it.
        let dlc_received = Arc::new(std::sync::Mutex::new(None::<Exchange>));
        let dlc_received_clone = Arc::clone(&dlc_received);
        let dlc = BoxProcessor::from_fn(move |ex: Exchange| {
            let r = Arc::clone(&dlc_received_clone);
            Box::pin(async move {
                *r.lock().unwrap() = Some(ex.clone());
                Ok(ex)
            })
        });

        let mut handler = DefaultRouteErrorHandler::new(Some(dlc), vec![]);
        handler.use_original_message = true;

        // Build exchange with original body, stash it, then mutate.
        let mut ex = make_exchange();
        ex.input = Message::new("original-body");

        // Simulate RouteChannelService stashing the original message.
        let original: Arc<Message> = Arc::new(ex.input.clone());
        ex.set_extension(camel_api::ORIGINAL_MESSAGE_EXTENSION, original);

        // Mutate the body (simulating a pipeline step that transforms then fails).
        ex.input.body = camel_api::Body::Bytes("mutated-body".into());

        // Call handle_step — the restore should fire before send_to_handler.
        let result = handler
            .handle_step(None, ex, CamelError::ProcessorError("boom".into()))
            .await;
        assert!(matches!(result, Ok(StepDisposition::Propagate(_))));

        // The DLC must have received the exchange with the ORIGINAL body.
        let received = dlc_received
            .lock()
            .unwrap()
            .take()
            .expect("DLC should have been called");
        let received_text = match &received.input.body {
            camel_api::Body::Text(s) => s.clone(),
            camel_api::Body::Bytes(b) => String::from_utf8_lossy(b).to_string(),
            camel_api::Body::Json(v) => v.to_string(),
            _ => String::new(),
        };
        assert_eq!(
            received_text, "original-body",
            "DLC should receive original message body, not mutated version"
        );
    }

    #[tokio::test]
    async fn test_use_original_message_handle_boundary_restores_before_dlc() {
        let dlc_received = Arc::new(std::sync::Mutex::new(None::<Exchange>));
        let dlc_received_clone = Arc::clone(&dlc_received);
        let dlc = BoxProcessor::from_fn(move |ex: Exchange| {
            let r = Arc::clone(&dlc_received_clone);
            Box::pin(async move {
                *r.lock().unwrap() = Some(ex.clone());
                Ok(ex)
            })
        });

        let mut handler = DefaultRouteErrorHandler::new(Some(dlc), vec![]);
        handler.use_original_message = true;

        let mut ex = make_exchange();
        ex.input = Message::new("orig-boundary");

        let original: Arc<Message> = Arc::new(ex.input.clone());
        ex.set_extension(camel_api::ORIGINAL_MESSAGE_EXTENSION, original);

        // Mutate body before boundary error.
        ex.input.body = camel_api::Body::Bytes("mutated-boundary".into());

        let result = handler
            .handle_boundary(
                BoundaryKind::Security,
                ex,
                CamelError::Unauthorized("denied".into()),
            )
            .await;
        assert!(result.is_ok());

        let received = dlc_received
            .lock()
            .unwrap()
            .take()
            .expect("DLC should have been called");
        let received_text = match &received.input.body {
            camel_api::Body::Text(s) => s.clone(),
            camel_api::Body::Bytes(b) => String::from_utf8_lossy(b).to_string(),
            camel_api::Body::Json(v) => v.to_string(),
            _ => String::new(),
        };
        assert_eq!(
            received_text, "orig-boundary",
            "handle_boundary should restore original message before sending to DLC"
        );
    }

    #[tokio::test]
    async fn test_use_original_message_false_does_not_restore() {
        // When use_original_message is false (default), the mutation should PASS THROUGH.
        let dlc_received = Arc::new(std::sync::Mutex::new(None::<Exchange>));
        let dlc_received_clone = Arc::clone(&dlc_received);
        let dlc = BoxProcessor::from_fn(move |ex: Exchange| {
            let r = Arc::clone(&dlc_received_clone);
            Box::pin(async move {
                *r.lock().unwrap() = Some(ex.clone());
                Ok(ex)
            })
        });

        let handler = DefaultRouteErrorHandler::new(Some(dlc), vec![]);
        // use_original_message defaults to false

        let mut ex = make_exchange();
        ex.input = Message::new("original-body");

        // Stash still set but flag is false — must be ignored.
        let original: Arc<Message> = Arc::new(ex.input.clone());
        ex.set_extension(camel_api::ORIGINAL_MESSAGE_EXTENSION, original);

        // Mutate the body.
        ex.input.body = camel_api::Body::Bytes("mutated-body".into());

        let result = handler
            .handle_step(None, ex, CamelError::ProcessorError("boom".into()))
            .await;
        assert!(matches!(result, Ok(StepDisposition::Propagate(_))));

        let received = dlc_received
            .lock()
            .unwrap()
            .take()
            .expect("DLC should have been called");
        let received_text = match &received.input.body {
            camel_api::Body::Text(s) => s.clone(),
            camel_api::Body::Bytes(b) => String::from_utf8_lossy(b).to_string(),
            camel_api::Body::Json(v) => v.to_string(),
            _ => String::new(),
        };
        assert_eq!(
            received_text, "mutated-body",
            "When use_original_message=false, DLC should see the mutated body"
        );
    }

    // ── http-content-type-provenance: restoration restores the marker ──

    fn handled_policy() -> ExceptionPolicy {
        ExceptionPolicy {
            matches: Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: None,
            disposition: ExceptionDisposition::Handled,
        }
    }

    fn body_text(body: &camel_api::Body) -> String {
        match body {
            camel_api::Body::Text(s) => s.clone(),
            camel_api::Body::Bytes(b) => String::from_utf8_lossy(b).to_string(),
            camel_api::Body::Json(v) => v.to_string(),
            _ => String::new(),
        }
    }

    #[tokio::test]
    async fn restore_reinstates_marker_for_untouched_original() {
        let handler = DefaultRouteErrorHandler::new(None, vec![(handled_policy(), None)])
            .with_use_original_message(true);

        let mut original = Message::new("original-body");
        original.set_header("Content-Type", "application/xml");

        let mut ex = make_exchange();
        ex.input = original.clone();
        ex.set_extension(camel_api::ORIGINAL_MESSAGE_EXTENSION, Arc::new(original));
        ex.set_extension(
            camel_api::ORIGINAL_CONTENT_TYPE_INHERITED_EXTENSION,
            Arc::new(camel_api::OriginalContentTypeInherited(true)),
        );

        // Simulate a route step that wrote Content-Type and cleared provenance:
        // the untouched original snapshot must restore both.
        ex.input.set_header("Content-Type", "application/json");
        ex.remove_property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED);

        let disposition = handler
            .handle_step(
                Some(PolicyId(0)),
                ex,
                CamelError::ProcessorError("boom".into()),
            )
            .await
            .expect("handle_step should succeed");
        let StepDisposition::Handled(ex) = disposition else {
            panic!("expected Handled disposition");
        };

        assert_eq!(body_text(&ex.input.body), "original-body");
        assert_eq!(
            ex.input.header("Content-Type"),
            Some(&Value::String("application/xml".into()))
        );
        assert_eq!(
            ex.property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED),
            Some(&Value::Bool(true)),
            "restoring an inherited original must reinstate the marker"
        );
    }

    #[tokio::test]
    async fn restore_removes_live_marker_when_snapshot_false() {
        let handler = DefaultRouteErrorHandler::new(None, vec![(handled_policy(), None)])
            .with_use_original_message(true);

        // Original without a Content-Type header: route wrote it, so provenance
        // is authoritative false and the restored exchange must not claim it.
        let original = Message::new("original-body");

        let mut ex = make_exchange();
        ex.input = original.clone();
        ex.set_extension(camel_api::ORIGINAL_MESSAGE_EXTENSION, Arc::new(original));
        ex.set_extension(
            camel_api::ORIGINAL_CONTENT_TYPE_INHERITED_EXTENSION,
            Arc::new(camel_api::OriginalContentTypeInherited(false)),
        );
        ex.set_property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED, Value::Bool(true));

        let disposition = handler
            .handle_step(
                Some(PolicyId(0)),
                ex,
                CamelError::ProcessorError("boom".into()),
            )
            .await
            .expect("handle_step should succeed");
        let StepDisposition::Handled(ex) = disposition else {
            panic!("expected Handled disposition");
        };

        assert_eq!(
            ex.property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED),
            None,
            "a stored false snapshot must clear a live marker"
        );
    }

    #[tokio::test]
    async fn restore_clears_marker_when_snapshot_absent() {
        let handler = DefaultRouteErrorHandler::new(None, vec![(handled_policy(), None)])
            .with_use_original_message(true);

        // Message stashed without provenance capture: capture always replaces,
        // so absent snapshot is authoritative and clears the live marker.
        let original = Message::new("original-body");

        let mut ex = make_exchange();
        ex.input = original.clone();
        ex.set_extension(camel_api::ORIGINAL_MESSAGE_EXTENSION, Arc::new(original));
        ex.set_property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED, Value::Bool(true));

        let disposition = handler
            .handle_step(
                Some(PolicyId(0)),
                ex,
                CamelError::ProcessorError("boom".into()),
            )
            .await
            .expect("handle_step should succeed");
        let StepDisposition::Handled(ex) = disposition else {
            panic!("expected Handled disposition");
        };

        assert_eq!(
            ex.property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED),
            None,
            "an absent provenance snapshot must clear a live marker"
        );
    }

    #[tokio::test]
    async fn restore_without_use_original_message_leaves_marker_untouched() {
        let handler = DefaultRouteErrorHandler::new(None, vec![(handled_policy(), None)]);
        // use_original_message defaults to false: restoration must not run.

        let mut original = Message::new("original-body");
        original.set_header("Content-Type", "application/xml");

        let mut ex = make_exchange();
        ex.input = original.clone();
        ex.set_extension(camel_api::ORIGINAL_MESSAGE_EXTENSION, Arc::new(original));
        ex.input = Message::new("mutated-body");
        ex.set_property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED, Value::Bool(true));

        let disposition = handler
            .handle_step(
                Some(PolicyId(0)),
                ex,
                CamelError::ProcessorError("boom".into()),
            )
            .await
            .expect("handle_step should succeed");
        let StepDisposition::Handled(ex) = disposition else {
            panic!("expected Handled disposition");
        };

        assert_eq!(
            body_text(&ex.input.body),
            "mutated-body",
            "restoration must not run when use_original_message is disabled"
        );
        assert_eq!(
            ex.property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED),
            Some(&Value::Bool(true)),
            "restoration must not run when use_original_message is disabled"
        );
    }

    // ── D-M17: Propagate must skip on_steps (prevents double side-effects) ──

    #[tokio::test]
    async fn propagate_skips_on_steps_in_handle_step() {
        let on_steps_called = Arc::new(AtomicU32::new(0));
        let on_steps_called_clone = on_steps_called.clone();
        let steps_pipeline = BoxProcessor::new(tower::service_fn(move |mut ex: Exchange| {
            let c = on_steps_called_clone.clone();
            Box::pin(async move {
                c.fetch_add(1, Ordering::SeqCst);
                ex.input.body = camel_api::Body::Bytes("on_steps_ran".into());
                Ok(ex)
            })
        }));
        let dlc_called = Arc::new(AtomicU32::new(0));
        let dlc_called_clone = dlc_called.clone();
        let dlc = BoxProcessor::from_fn(move |ex: Exchange| {
            let c = dlc_called_clone.clone();
            Box::pin(async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(ex)
            })
        });
        let policy = ExceptionPolicy {
            matches: std::sync::Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: Some(SyncBoxProcessor::new(steps_pipeline)),
            disposition: ExceptionDisposition::Propagate,
        };
        let handler = DefaultRouteErrorHandler::new(Some(dlc), vec![(policy, None)]);
        let mut ex = make_exchange();
        ex.set_error(CamelError::ProcessorError("boom".into()));
        let result = handler
            .handle_step(
                Some(PolicyId(0)),
                ex,
                CamelError::ProcessorError("boom".into()),
            )
            .await;
        assert!(
            matches!(result, Ok(StepDisposition::Propagate(_))),
            "Propagate disposition should return Propagate"
        );
        assert_eq!(
            on_steps_called.load(Ordering::SeqCst),
            0,
            "on_steps must NOT be called when disposition is Propagate (double side-effect bug)"
        );
        assert_eq!(
            dlc_called.load(Ordering::SeqCst),
            1,
            "DLC should still be called when disposition is Propagate"
        );
    }

    #[tokio::test]
    async fn propagate_skips_on_steps_in_handle_boundary() {
        let on_steps_called = Arc::new(AtomicU32::new(0));
        let on_steps_called_clone = on_steps_called.clone();
        let steps_pipeline = BoxProcessor::new(tower::service_fn(move |mut ex: Exchange| {
            let c = on_steps_called_clone.clone();
            Box::pin(async move {
                c.fetch_add(1, Ordering::SeqCst);
                ex.input.body = camel_api::Body::Bytes("on_steps_ran".into());
                Ok(ex)
            })
        }));
        let dlc_called = Arc::new(AtomicU32::new(0));
        let dlc_called_clone = dlc_called.clone();
        let dlc = BoxProcessor::from_fn(move |ex: Exchange| {
            let c = dlc_called_clone.clone();
            Box::pin(async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(ex)
            })
        });
        let policy = ExceptionPolicy {
            matches: std::sync::Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: Some(SyncBoxProcessor::new(steps_pipeline)),
            disposition: ExceptionDisposition::Propagate,
        };
        let handler = DefaultRouteErrorHandler::new(Some(dlc), vec![(policy, None)]);
        let ex = make_exchange();
        let result = handler
            .handle_boundary(
                BoundaryKind::CircuitBreaker,
                ex,
                CamelError::CircuitOpen("open".into()),
            )
            .await;
        assert!(result.is_ok(), "boundary errors always return Ok");
        assert!(
            result.unwrap().has_error(),
            "Propagate disposition should preserve error"
        );
        assert_eq!(
            on_steps_called.load(Ordering::SeqCst),
            0,
            "on_steps must NOT be called when disposition is Propagate (double side-effect bug)"
        );
        assert_eq!(
            dlc_called.load(Ordering::SeqCst),
            1,
            "DLC should still be called when disposition is Propagate"
        );
    }

    // ── Delegate-failure contract tests (rc-ntpof) ──
    //
    // A failing delegate (DLC/handler producer) must NEVER surface as a
    // successful exchange or disposition: the ORIGINAL error always
    // propagates, every path.

    /// Delegate producer whose `call` always fails with a distinct error.
    fn failing_delegate() -> BoxProcessor {
        BoxProcessor::from_fn(|_| {
            Box::pin(async { Err(CamelError::ProcessorError("delegate-broken".into())) })
        })
    }

    /// Handler with one match-any policy (Handled disposition) and the
    /// given `handled_by` producer.
    fn handled_policy_with(producer: Option<BoxProcessor>) -> DefaultRouteErrorHandler {
        let policy = ExceptionPolicy {
            matches: std::sync::Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: None,
            disposition: ExceptionDisposition::Handled,
        };
        DefaultRouteErrorHandler::new(None, vec![(policy, producer)])
    }

    fn assert_propagates_original(result: &Result<StepDisposition, CamelError>) {
        assert!(
            matches!(
                result,
                Ok(StepDisposition::Propagate(CamelError::ProcessorError(m)))
                    if m == "original-err"
            ),
            "delegate failure must propagate the ORIGINAL error, got: {:?}",
            result
                .as_ref()
                .map(|d| d_variant_name(d))
                .unwrap_or_default()
        );
    }

    /// Test-only: short label of a StepDisposition for panic messages.
    fn d_variant_name(d: &StepDisposition) -> &'static str {
        match d {
            StepDisposition::Propagate(_) => "Propagate",
            StepDisposition::Handled(_) => "Handled",
            StepDisposition::Continued(_) => "Continued",
            _ => "other",
        }
    }

    #[tokio::test]
    async fn delegate_call_failure_with_handled_propagates_original() {
        // Prevent callsite-interest poisoning of the system-broken error!
        // callsites before this test executes them (see ensure_global_registry).
        ensure_global_registry();
        let handler = handled_policy_with(Some(failing_delegate()));
        let result = handler
            .handle_step(
                Some(PolicyId(0)),
                make_exchange(),
                CamelError::ProcessorError("original-err".into()),
            )
            .await;
        assert_propagates_original(&result);
    }

    #[test]
    fn delegate_failure_emits_system_broken_log_and_span_error() {
        let handler = handled_policy_with(Some(failing_delegate()));
        let mut ex = make_exchange();
        ex.set_error(CamelError::ProcessorError("original-err".into()));
        let (result, captured, span_records) = capture_debugs_with_span_records(|| {
            // Declared `error` field so send_to_handler's span record lands.
            let span = tracing::info_span!("delegate_failure_test", error = tracing::field::Empty);
            let _guard = span.enter();
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("current-thread runtime")
                .block_on(handler.handle_step(
                    Some(PolicyId(0)),
                    ex,
                    CamelError::ProcessorError("original-err".into()),
                ))
        });
        assert!(
            matches!(result, Ok(StepDisposition::Propagate(_))),
            "delegate failure must propagate, got: {}",
            result
                .as_ref()
                .map(|d| d_variant_name(d))
                .unwrap_or("Err(..)")
        );
        // (i) system-broken record structuring BOTH errors.
        assert!(
            captured.iter().any(|line| {
                line.contains("DLC/handler call failed")
                    && line.contains("original-err")
                    && line.contains("delegate-broken")
            }),
            "expected system-broken log structuring BOTH errors, captured: {captured:?}"
        );
        // (ii) the span recorded the `error` field with the DELEGATE error.
        assert!(
            span_records.iter().any(|line| {
                line.contains("error=")
                    && line.contains("delegate-broken")
                    && !line.contains("original-err")
            }),
            "expected span error record carrying the DELEGATE error, span records: {span_records:?}"
        );
    }

    #[tokio::test]
    async fn retry_exhausted_then_delegate_failure_propagates_original() {
        // Prevent callsite-interest poisoning of the system-broken error!
        // callsites before this test executes them (see ensure_global_registry).
        ensure_global_registry();
        let policy = ExceptionPolicy {
            matches: std::sync::Arc::new(|_| true),
            retry: Some(RedeliveryPolicy {
                max_attempts: 1,
                initial_delay: Duration::from_millis(1),
                multiplier: 1.0,
                max_delay: Duration::from_millis(10),
                jitter_factor: 0.0,
            }),
            handled_by: None,
            on_steps: None,
            disposition: ExceptionDisposition::Handled,
        };
        let svc = ErrorHandlerService::new(
            failing_processor(),
            Some(failing_delegate()),
            vec![(policy, None)],
        );
        let result = svc.oneshot(make_exchange()).await;
        assert!(
            matches!(&result, Err(CamelError::ProcessorError(m)) if m == "boom"),
            "retry-exhausted ORIGINAL error must surface as Err, got: {:?}",
            result.map(|ex| ex.has_error())
        );
    }

    #[tokio::test]
    async fn on_steps_fallback_delegate_failure_propagates_original() {
        // Prevent callsite-interest poisoning of the system-broken error!
        // callsites before this test executes them (see ensure_global_registry).
        ensure_global_registry();
        // on_steps pipeline itself fails → handle_step's on_steps Err arm
        // falls through to the send_to_handler forward → delegate also
        // fails → the ORIGINAL step error must propagate.
        let policy = ExceptionPolicy {
            matches: std::sync::Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: Some(SyncBoxProcessor::new(failing_processor())),
            disposition: ExceptionDisposition::Handled,
        };
        let handler = DefaultRouteErrorHandler::new(None, vec![(policy, Some(failing_delegate()))]);
        let result = handler
            .handle_step(
                Some(PolicyId(0)),
                make_exchange(),
                CamelError::ProcessorError("original-err".into()),
            )
            .await;
        assert_propagates_original(&result);
    }

    #[tokio::test]
    async fn no_match_dlc_delegate_failure_propagates_original() {
        // Prevent callsite-interest poisoning of the system-broken error!
        // callsites before this test executes them (see ensure_global_registry).
        ensure_global_registry();
        // No policy matches → the no-match DLC forward fires → DLC fails →
        // the ORIGINAL error surfaces as Err (never an Ok exchange masking
        // the failure).
        let policy = ExceptionPolicy::new(|e| matches!(e, CamelError::Io(_)));
        let svc = ErrorHandlerService::new(
            failing_processor(),
            Some(failing_delegate()),
            vec![(policy, None)],
        );
        let result = svc.oneshot(make_exchange()).await;
        assert!(
            matches!(&result, Err(CamelError::ProcessorError(m)) if m == "boom"),
            "no-match DLC delegate failure must surface the ORIGINAL error as Err, got: {:?}",
            result.map(|ex| ex.has_error())
        );
    }

    #[tokio::test]
    async fn delegate_ready_failure_propagates_original() {
        // Prevent callsite-interest poisoning of the system-broken error!
        // callsites before this test executes them (see ensure_global_registry).
        ensure_global_registry();
        let not_ready: BoxProcessor = BoxProcessor::new(ReadinessFailService::new(
            CamelError::ProcessorError("delegate-not-ready".into()),
        ));
        let handler = handled_policy_with(Some(not_ready));
        let result = handler
            .handle_step(
                Some(PolicyId(0)),
                make_exchange(),
                CamelError::ProcessorError("original-err".into()),
            )
            .await;
        assert_propagates_original(&result);
    }

    #[tokio::test]
    async fn delegate_failure_with_continued_propagates_original() {
        // Prevent callsite-interest poisoning of the system-broken error!
        // callsites before this test executes them (see ensure_global_registry).
        ensure_global_registry();
        let policy = ExceptionPolicy {
            matches: std::sync::Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: None,
            disposition: ExceptionDisposition::Continued,
        };
        let handler = DefaultRouteErrorHandler::new(None, vec![(policy, Some(failing_delegate()))]);
        let result = handler
            .handle_step(
                Some(PolicyId(0)),
                make_exchange(),
                CamelError::ProcessorError("original-err".into()),
            )
            .await;
        assert_propagates_original(&result);
    }

    #[tokio::test]
    async fn boundary_delegate_failure_returns_original_err() {
        // Prevent callsite-interest poisoning of the system-broken error!
        // callsites before this test executes them (see ensure_global_registry).
        ensure_global_registry();
        let handler = DefaultRouteErrorHandler::new(Some(failing_delegate()), vec![]);
        let result = handler
            .handle_boundary(
                BoundaryKind::Security,
                make_exchange(),
                CamelError::Unauthorized("denied".into()),
            )
            .await;
        assert!(
            matches!(&result, Err(CamelError::Unauthorized(m)) if m == "denied"),
            "boundary delegate failure must return the ORIGINAL boundary error, got: {:?}",
            result
        );
    }

    #[tokio::test]
    async fn tap_policy_without_handled_propagates() {
        // Tap semantics: delegate + default disposition (Propagate) — the
        // delegate fires for side-effects, and the ORIGINAL error still
        // propagates.
        let delegate_hits = Arc::new(AtomicU32::new(0));
        let hits = Arc::clone(&delegate_hits);
        let tap_delegate = BoxProcessor::from_fn(move |ex: Exchange| {
            let h = Arc::clone(&hits);
            Box::pin(async move {
                h.fetch_add(1, Ordering::SeqCst);
                Ok(ex)
            })
        });
        let policy = ExceptionPolicy {
            matches: std::sync::Arc::new(|_| true),
            retry: None,
            handled_by: None,
            on_steps: None,
            disposition: ExceptionDisposition::Propagate,
        };
        let handler = DefaultRouteErrorHandler::new(None, vec![(policy, Some(tap_delegate))]);
        let result = handler
            .handle_step(
                Some(PolicyId(0)),
                make_exchange(),
                CamelError::ProcessorError("original-err".into()),
            )
            .await;
        assert_propagates_original(&result);
        assert_eq!(
            delegate_hits.load(Ordering::SeqCst),
            1,
            "delegate must have received the exchange exactly once"
        );
    }

    #[test]
    fn test_handle_step_no_match_emits_silent_propagate_diagnostic() {
        // rc-xtiem sweep item [1]: parity with the handle_boundary
        // diagnostic test — proves the ORIGINAL rc-fu1of site still fires.
        let handler = DefaultRouteErrorHandler::new(None, vec![]);
        let (result, captured) = capture_debugs(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("current-thread runtime")
                .block_on(handler.handle_step(
                    None,
                    make_exchange(),
                    CamelError::Unauthorized("denied".into()),
                ))
        });
        assert!(result.is_ok(), "step handler always returns Ok");
        assert!(
            captured.iter().any(|line| {
                line.contains(
                    "no on_exceptions policy matched and no dead-letter channel configured; \
                     propagating error",
                )
            }),
            "expected silent-propagate diagnostic, captured: {captured:?}"
        );
        assert!(
            captured
                .iter()
                .any(|line| line.contains("kind=Unauthorized")),
            "diagnostic should name the error kind, captured: {captured:?}"
        );
    }

    #[test]
    fn test_handle_boundary_no_match_emits_silent_propagate_diagnostic() {
        let handler = DefaultRouteErrorHandler::new(None, vec![]);
        let (result, captured) = capture_debugs(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("current-thread runtime")
                .block_on(handler.handle_boundary(
                    BoundaryKind::Security,
                    make_exchange(),
                    CamelError::Unauthorized("denied".into()),
                ))
        });
        assert!(result.is_ok(), "boundary handler always returns Ok");
        assert!(
            captured.iter().any(|line| {
                line.contains(
                    "no on_exceptions policy matched and no dead-letter channel configured; \
                     propagating error",
                )
            }),
            "expected silent-propagate diagnostic, captured: {captured:?}"
        );
        assert!(
            captured.iter().any(
                |line| line.contains("boundary=Security") && line.contains("kind=Unauthorized")
            ),
            "diagnostic should name the boundary gate and error kind, captured: {captured:?}"
        );
    }

    // Log-capture helpers moved to the shared `crate::test_log_capture`
    // shim (bd rc-zgbqq) so the do_try tests reuse the exact same capture
    // behavior; the shim now delegates the implementation to
    // `camel_component_api::test_support::log_capture` (bd rc-421es), while
    // this binary's process-global guard stays colocated in the shim.
    // `capture_debugs` stays local as a thin wrapper.
    use crate::test_log_capture::{capture_debugs_with_span_records, ensure_global_registry};

    /// Event-only capture: discards span records (existing contract).
    fn capture_debugs<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
        let (out, events, _span_records) = capture_debugs_with_span_records(f);
        (out, events)
    }

    fn cleanup() -> TransactionError {
        TransactionError::RollbackUncertain {
            datasource: "pg".into(),
        }
    }

    #[test]
    fn error_handler_matching_sees_the_primary_of_a_carry() {
        let handler = DefaultRouteErrorHandler::new(
            None,
            vec![(
                ExceptionPolicy::new(|e| matches!(e, CamelError::ProcessorError(_))),
                None,
            )],
        );
        let wrapped = CamelError::ProcessorError("p".into())
            .with_cleanup(cleanup(), TransactionOutcome::Detached);
        assert_eq!(handler.match_policy(&wrapped), Some(PolicyId(0)));
    }

    #[test]
    fn is_business_sees_the_primary_of_a_carry() {
        let business = CamelError::Business {
            code: "ORDER_NOT_FOUND".into(),
            kind: "not-found".into(),
            message: "m".into(),
            data: None,
        }
        .with_cleanup(cleanup(), TransactionOutcome::Detached);
        assert!(is_business(&business));

        let io =
            CamelError::Io("boom".into()).with_cleanup(cleanup(), TransactionOutcome::Detached);
        assert!(!is_business(&io));
    }
}
