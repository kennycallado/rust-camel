use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use camel_api::CamelError;
use camel_component_api::SecurityContext;
use camel_component_api::{Consumer, ConsumerContext, is_retryable_camel_error};
use tokio::time::{interval, timeout};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, warn};

use crate::consumer::{DelegateState, MasterConsumer};
use crate::leadership::{
    ReconcileContext, emit_leadership_transition, emit_lifecycle, reconcile_event, stop_delegate,
};

const DELEGATE_RETRY_INTERVAL: Duration = Duration::from_millis(200);

/// Log a failed `reconcile_event` dispatch and classify it: returns
/// `true` when the error is permanent and the caller must fail fast
/// (`return Err`), `false` when it is transient and the caller should
/// continue — the next retry tick re-attempts. Shared by the two
/// synthetic `StartedLeading` dispatch sites in the retry-tick arm.
fn log_reconcile_failure(lock_name: &str, err: &CamelError) -> bool {
    if is_retryable_camel_error(err) {
        // log-policy: system-broken
        error!(
            lock = %lock_name,
            error = %err,
            "master delegate reconcile transient error, will retry"
        );
        // Don't return — let the next tick attempt retry.
        false
    } else {
        // log-policy: system-broken
        error!(
            lock = %lock_name,
            error = %err,
            "master delegate permanent error, terminating"
        );
        true
    }
}

#[async_trait]
impl Consumer for MasterConsumer {
    async fn start(&mut self, context: ConsumerContext) -> Result<(), CamelError> {
        if self.leadership_task.is_some() {
            return Ok(());
        }

        let handle = self
            .platform_service
            .leadership()
            .start(&self.lock_name)
            .await
            .map_err(|e| {
                CamelError::EndpointCreationFailed(format!("failed to start leader election: {e}"))
            })?;

        let lock_name = self.lock_name.clone();
        let delegate_uri = self.delegate_uri.clone();
        let delegate_component = Arc::clone(&self.delegate_component);
        let metrics = Arc::clone(&self.metrics);
        let platform_service = Arc::clone(&self.platform_service);
        let sender = context.sender();
        // rc-nftni (drainclaim): the route's context-global counter —
        // installed on the delegate's synthetic context and used by the
        // epoch bridge as a mint-if-none net (see ReconcileContext).
        let in_flight = context.in_flight_counter();
        let parent_cancel = context.cancel_token();
        let route_id = context.route_id().to_string();
        let drain_timeout = self.drain_timeout;
        let reconnect = self.reconnect.clone();
        let runtime = Arc::clone(&self.runtime);
        let security_context = self.security_context.clone();
        let mut events = handle.events.clone();

        let stop_token = CancellationToken::new();
        let stop_token_loop = stop_token.clone();
        let leadership_handle = handle;
        let leader_epoch = leadership_handle.leader_epoch_arc();
        #[cfg(test)]
        let observability = Arc::clone(&self.observability);

        // The route controller aborts the handle returned by
        // `background_task_handle()` as soon as the route context is
        // cancelled, before the loop's graceful tail (delegate stop + lease
        // step-down) can run (rc-uszgx). The controller therefore gets a
        // proxy fed by this channel, and `stop()` owns the real task.
        let (result_tx, result_rx) = tokio::sync::oneshot::channel::<Result<(), String>>();

        let task = tokio::spawn(async move {
            let result = async move {
            let mut state = DelegateState::Inactive;
            let mut is_leading = false;
            let mut retry_tick = interval(DELEGATE_RETRY_INTERVAL);
            // Error that ends the task after the graceful tail: a permanent
            // delegate task failure, the transient one the acquisition
            // budget refused to retry (rc-77wln), or any reconciliation
            // error routed through the tail (initial snapshot, watch event,
            // permanent stale-stamp/acquisition re-dispatch).
            let mut fatal: Option<CamelError> = None;

            let rctx = ReconcileContext {
                lock_name: &lock_name,
                delegate_component: &delegate_component,
                delegate_uri: &delegate_uri,
                route_id,
                sender: &sender,
                parent_cancel: &parent_cancel,
                stop_token: &stop_token_loop,
                drain_timeout,
                metrics: &metrics,
                platform_service: &platform_service,
                runtime: Arc::clone(&runtime),
                leader_epoch: Arc::clone(&leader_epoch),
                attempts: AtomicU32::new(0),
                reconnect,
                in_flight,
                security_context,
                #[cfg(test)]
                observability,
            };

            let initial_event = { events.borrow().clone() };
            if let Some(initial_event) = initial_event {
                is_leading = matches!(&initial_event, camel_api::LeadershipEvent::StartedLeading);
                if is_leading {
                    rctx.attempts.swap(0, Ordering::Relaxed);
                    emit_leadership_transition(
                        rctx.metrics,
                        rctx.lock_name,
                        rctx.route_id.as_str(),
                        "acquired",
                    );
                }
                if let Err(err) = reconcile_event(initial_event, &mut state, &rctx).await {
                    // log-policy: system-broken
                    error!(lock = %lock_name, "master delegate error: {err}");
                    // The initial-snapshot error ends the task through the
                    // graceful tail (bounded step down): skip the loop and
                    // still reach the tail below.
                    fatal = Some(err);
                }
            }

            if fatal.is_none() {
                loop {
                    tokio::select! {
                    _ = stop_token_loop.cancelled() => {
                        break;
                    }
                    _ = context.cancelled() => {
                        break;
                    }
                    changed = events.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let event = { events.borrow().clone() };
                        if let Some(event) = event {
                            let was_leading = is_leading;
                            is_leading = matches!(&event, camel_api::LeadershipEvent::StartedLeading);
                            if !was_leading && is_leading {
                                rctx.attempts.swap(0, Ordering::Relaxed);
                                emit_leadership_transition(
                                    rctx.metrics,
                                    rctx.lock_name,
                                    rctx.route_id.as_str(),
                                    "acquired",
                                );
                            } else if was_leading && !is_leading {
                                emit_leadership_transition(
                                    rctx.metrics,
                                    rctx.lock_name,
                                    rctx.route_id.as_str(),
                                    "lost",
                                );
                            }
                            if let Err(err) = reconcile_event(event, &mut state, &rctx).await {
                                // log-policy: system-broken
                                error!(lock = %lock_name, "master delegate error: {err}");
                                // Watch reconciliation errors are fail-fast
                                // through the tail; transient watch teardown
                                // failures are classified but never retried.
                                fatal = Some(err);
                                break;
                            }
                        }
                    }
                    _ = retry_tick.tick() => {
                        #[cfg(test)]
                        rctx.observability
                            .tick_arm_seq
                            .fetch_add(1, Ordering::Relaxed);
                        // Transient delegate task error seen in THIS tick.
                        // Per-tick so it cannot go stale across ticks or
                        // leadership epochs: the acquisition branch below
                        // consumes it if the budget refuses the retry.
                        let mut tick_err: Option<CamelError> = None;
                        // Set when the stale-stamp branch dispatches below:
                        // that dispatch already drained and attempted a
                        // create this tick, so the acquisition branch must
                        // not dispatch a second, delay-free create in the
                        // same tick — the next tick retries with backoff.
                        let mut dispatched = false;
                        // Tick-driven stale-stamp detection (design §1):
                        // the renewal path clamp-adopts higher out-of-band
                        // lease terms into the published epoch WITHOUT
                        // emitting a watch event, so an Active delegate's
                        // stamp can go stale with no delivery to correct
                        // it. Dispatch a synthetic StartedLeading when the
                        // stamp differs from the published epoch; the
                        // guard's term-bump path resets the budget, drains,
                        // recreates, and restamps — subsuming the
                        // finished-handle teardown below for this tick.
                        // Ordering matters: a dead Active delegate at an
                        // exhausted budget must hit THIS dispatch first,
                        // otherwise the teardown erases the stale stamp and
                        // the Inactive acquisition consult stops the
                        // consumer on the stale budget instead of resetting
                        // it. The dispatch condition is stamp ≠ published
                        // only — never "epoch changed recently".
                        // One Acquire load per tick: the same snapshot is
                        // tested and logged, so the log cannot disagree
                        // with the condition on an advance between loads.
                        let published = rctx.leader_epoch.load(Ordering::Acquire);
                        if is_leading
                            && let DelegateState::Active { epoch, .. } = &state
                            && *epoch != published
                        {
                            dispatched = true;
                            debug!(
                                lock = %lock_name,
                                stamp = *epoch,
                                published,
                                "retry tick detected stale delegate stamp, redispatching StartedLeading"
                            );
                            if let Err(err) = reconcile_event(
                                camel_api::LeadershipEvent::StartedLeading,
                                &mut state,
                                &rctx,
                            )
                            .await
                            {
                                // Permanent stale-stamp errors fail fast
                                // through the tail.
                                if log_reconcile_failure(&lock_name, &err) {
                                    fatal = Some(err);
                                    break;
                                }
                                // Transient failed dispatch — normative
                                // order: the drain already ran inside the
                                // failed dispatch; then this cancellation
                                // check (a cancellation observed here breaks
                                // with no consult and no create; a
                                // `start_error` recorded at the post-teardown
                                // decision stands, and the task ends without
                                // the reconciliation error); then
                                // `dispatched = false` (the failed dispatch
                                // drained but attempted no create); then
                                // `tick_err = Some(err)` (the same-tick
                                // acquisition consult below admits on the
                                // fresh budget or its refusal surfaces the
                                // classified error via `fatal =
                                // tick_err.take()`).
                                if stop_token_loop.is_cancelled()
                                    || parent_cancel.is_cancelled()
                                {
                                    break;
                                }
                                dispatched = false;
                                tick_err = Some(err);
                            }
                        }

                        if matches!(&state, DelegateState::Active { handle, .. } if handle.is_finished()) {
                            // A failure caused by shutdown is never
                            // classified or retried; the graceful tail
                            // tears the delegate down.
                            if stop_token_loop.is_cancelled() || parent_cancel.is_cancelled() {
                                break;
                            }
                            if let Err(err) = stop_delegate(
                                &mut state,
                                drain_timeout,
                                rctx.lock_name,
                                rctx.route_id.as_str(),
                                rctx.metrics,
                            )
                            .await
                            {
                                if is_retryable_camel_error(&err) {
                                    emit_lifecycle(
                                        rctx.metrics,
                                        rctx.lock_name,
                                        rctx.route_id.as_str(),
                                        "start_error",
                                        "transient",
                                    );
                                    warn!(
                                        lock = %lock_name,
                                        error = %err,
                                        "master delegate task failed transiently, will retry"
                                    );
                                    // The state is Inactive: the acquisition
                                    // branch below retries under the budget.
                                    tick_err = Some(err);
                                } else {
                                    emit_lifecycle(
                                        rctx.metrics,
                                        rctx.lock_name,
                                        rctx.route_id.as_str(),
                                        "start_error",
                                        "permanent",
                                    );
                                    // log-policy: system-broken
                                    error!(lock = %lock_name, "master delegate task failed: {err}");
                                    fatal = Some(err);
                                    break;
                                }
                            }
                        }

                        // `dispatched` is set when the stale-stamp branch
                        // already dispatched this tick: re-dispatching the
                        // acquisition here would perform a second create in
                        // the same tick, delay-free (the acquisition branch
                        // applies its backoff only on subsequent ticks).
                        if !dispatched && is_leading && matches!(state, DelegateState::Inactive) {
                            // Manual retry loop (not retry_async) because:
                            // - The retry logic is embedded inside a periodic
                            //   retry_tick.tick() handler; the outer select! runs
                            //   every DELEGATE_RETRY_INTERVAL regardless, so the
                            //   delay is applied as an additive sleep on top of
                            //   the tick interval, not as a replacement for it.
                            // - reconcile_event() requires &mut state, and the
                            //   inter-attempt logic checks handle.is_finished()
                            //   before retrying — both require state access
                            //   between iterations that retry_async cannot provide.
                            // - Classifies errors (rc-i1z): permanent → fail-fast,
                            //   transient → retry with backoff.
                            // Use NetworkRetryPolicy for bounded retries.
                            // rctx.attempts counts create deliveries within
                            // the acquisition epoch; reconcile_event itself
                            // consults and increments it (design §2).
                            #[cfg(test)]
                            {
                                rctx.observability
                                    .consult_entries
                                    .fetch_add(1, Ordering::Relaxed);
                                rctx.observability.consult_last_tick.store(
                                    rctx.observability.tick_arm_seq.load(Ordering::Relaxed),
                                    Ordering::Relaxed,
                                );
                            }
                            let attempts = rctx.attempts.load(Ordering::Relaxed);
                            if !rctx.reconnect.should_retry(attempts) {
                                warn!(
                                    lock = %lock_name,
                                    attempts,
                                    "delegate start exceeded max attempts or reconnect disabled, stopping consumer"
                                );
                                // A refused retry after a delegate task
                                // failure surfaces that error; a refusal
                                // after construction errors keeps its Ok.
                                fatal = tick_err.take();
                                break;
                            }
                            // Apply backoff delay for retries (skip first
                            // attempt). The gate reads the same post-snapshot
                            // count the old local counter carried, so the
                            // schedule is unchanged: first retry delay-free.
                            if attempts > 1 {
                                let delay = rctx.reconnect.delay_for(attempts - 2);
                                if delay > DELEGATE_RETRY_INTERVAL {
                                    tokio::select! {
                                        _ = stop_token_loop.cancelled() => break,
                                        _ = tokio::time::sleep(delay.saturating_sub(DELEGATE_RETRY_INTERVAL)) => {}
                                    }
                                }
                            }
                            if let Err(err) = reconcile_event(
                                camel_api::LeadershipEvent::StartedLeading,
                                &mut state,
                                &rctx,
                            )
                            .await
                                && log_reconcile_failure(&lock_name, &err)
                            {
                                // Permanent acquisition re-dispatch errors
                                // fail fast through the tail; the transient
                                // side stays on the retry path.
                                fatal = Some(err);
                                break;
                            }
                        }
                    }
                }
                }
            }

            // Capture the teardown result (no `?`) so the lease step-down
            // always runs and is awaited, then surface the first error.
            let tail = stop_delegate(
                &mut state,
                drain_timeout,
                rctx.lock_name,
                rctx.route_id.as_str(),
                rctx.metrics,
            )
            .await;
            let _ = timeout(drain_timeout, leadership_handle.step_down()).await;
            match (fatal, tail) {
                (Some(err), _) | (None, Err(err)) => Err(err),
                (None, Ok(())) => Ok::<(), CamelError>(()),
            }
            }
            .await;
            let _ = result_tx.send(result.as_ref().map(|_| ()).map_err(ToString::to_string));
            result
        });

        self.stop_token = Some(stop_token);
        self.leadership_task = Some(task);
        self.result_rx = Some(result_rx);

        Ok(())
    }

    async fn stop(&mut self) -> Result<(), CamelError> {
        if let Some(token) = self.stop_token.take() {
            token.cancel();
        }

        let Some(mut handle) = self.leadership_task.take() else {
            return Ok(());
        };

        // A task that already ended on its own (e.g. permanent delegate
        // error) propagates its error. Errors raised only while the graceful
        // tail runs (the delegate losing its sender to the same cancellation)
        // are shutdown noise: logged, not returned.
        let ended_before_stop = handle.is_finished();

        // Let the loop run its graceful tail (delegate stop, bridge drain,
        // lease step-down). Each phase is bounded by `drain_timeout`; the
        // outer bound covers all three, then the task is aborted so a stuck
        // delegate can never hang shutdown (MST-002).
        match timeout(self.drain_timeout.saturating_mul(3), &mut handle).await {
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(err))) if ended_before_stop => return Err(err),
            Ok(Ok(Err(err))) => {
                debug!(lock = %self.lock_name, error = %err, "delegate error during graceful shutdown");
            }
            Ok(Err(e)) if e.is_panic() => {
                // log-policy: system-broken
                error!(lock = %self.lock_name, error = %e, "leadership task panicked");
            }
            Ok(Err(e)) => {
                warn!(lock = %self.lock_name, error = %e, "leadership task cancelled");
            }
            Err(_) => {
                warn!(lock = %self.lock_name, "master leadership loop shutdown timed out, aborting");
                handle.abort();
                let _ = handle.await;
            }
        }

        Ok(())
    }

    fn set_security_context(&mut self, ctx: SecurityContext) {
        self.security_context = Some(ctx);
    }

    fn background_task_handle(
        &mut self,
    ) -> Option<tokio::task::JoinHandle<Result<(), CamelError>>> {
        // Proxy: resolves with the real task's outcome but owns nothing, so
        // the controller aborting it cannot cut the graceful shutdown.
        let rx = self.result_rx.take()?;
        Some(tokio::spawn(async move {
            match rx.await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(msg)) => Err(CamelError::ProcessorError(msg)),
                Err(_) => Err(CamelError::ProcessorError(
                    "master leadership task terminated without a result".to_string(),
                )),
            }
        }))
    }
}
