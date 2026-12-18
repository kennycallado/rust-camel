//! ## Stop semantics (ADR-0025)
//!
//! This segment implements `OutcomePipeline` and propagates `PipelineOutcome::Stopped(ex)` with the exchange state intact (including mutations made inside the segment body before Stop fired). See ADR-0025 §3 (stopped-exchange-state-preservation invariant).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::branch_set::BranchSet;
use camel_api::{
    AggregationStrategy, Body, CamelError, Exchange, OutcomeSegment, PipelineOutcome, SplitSource,
    Value,
};

use crate::splitter::{CAMEL_SPLIT_COMPLETE, CAMEL_SPLIT_INDEX, CAMEL_SPLIT_SIZE};

// ── aggregate_completed (SplitSegment helper) ─────────────────────────

/// Aggregate completed fragment outputs into a single Exchange.
///
/// Unlike `aggregate` (which works on `Vec<Result<Exchange, CamelError>>`),
/// this operates on `Vec<Exchange>` where all entries are `Completed` outcomes.
pub(crate) fn aggregate_completed(
    completed: Vec<Exchange>,
    original: Exchange,
    strategy: AggregationStrategy,
) -> Exchange {
    match strategy {
        AggregationStrategy::LastWins => completed.into_iter().last().unwrap_or(original),
        AggregationStrategy::CollectAll => {
            let mut bodies = Vec::new();
            for ex in &completed {
                let value = match &ex.input.body {
                    Body::Text(s) => Value::String(s.clone()),
                    Body::Json(v) => v.clone(),
                    Body::Xml(s) => Value::String(s.clone()),
                    Body::Bytes(b) => Value::String(String::from_utf8_lossy(b).into_owned()),
                    Body::Stream(s) => serde_json::json!({
                        "_stream": {
                            "origin": s.metadata.origin,
                            "placeholder": true,
                            "hint": "Materialize exchange body with .into_bytes() before aggregation if content needed"
                        }
                    }),
                    // Empty and future variants contribute no extractable value.
                    _ => Value::Null,
                };
                bodies.push(value);
            }
            let mut out = original;
            out.input.body = Body::Json(Value::Array(bodies));
            out
        }
        AggregationStrategy::Custom(fold_fn) => {
            let mut iter = completed.into_iter();
            let first = iter.next().unwrap_or(original);
            iter.fold(first, |acc, next| fold_fn(acc, next))
        }
        // Original and any future variant return the original exchange.
        _ => original,
    }
}

// ── SplitSegment (ADR-0025 OutcomePipeline) ────────────────────────────

/// Outcome-aware structural EIP segment for the Split pattern.
///
/// Splits an incoming exchange into fragments, processes each fragment through
/// `body`, and aggregates the results. Supports sequential and parallel modes.
///
/// In sequential mode, fragments are processed in order. A `Stopped` or `Failed`
/// outcome from any fragment halts processing immediately and propagates.
///
/// In parallel mode, all fragments are spawned as tokio tasks. The first
/// `Stopped` outcome (lowest fragment index wins via CAS) propagates as the
/// outer `Stopped`. In-flight tasks run to completion (spec §5.6: no abrupt
/// abort — child sub-pipelines may have HTTP/SQL side effects). Tasks that
/// have not started yet are short-circuited via a pre-start gate.
///
/// Unlike the removed Tower split wrapper (which could not preserve
/// `Stopped(ex)` with mutations), `SplitSegment` operates at the
/// `PipelineOutcome` layer and preserves the exchange including all mutations
/// at the Stop point.
pub struct SplitSegment {
    /// Splits an exchange into fragment exchanges.
    pub splitter: SplitSource,
    /// The sub-pipeline executed for each fragment.
    pub body: OutcomeSegment,
    /// Whether to process fragments in parallel.
    pub parallel: bool,
    /// Maximum number of concurrent fragments in parallel mode (None = unlimited).
    pub parallel_limit: Option<usize>,
    /// Whether to stop processing on the first exception.
    ///
    /// When `true`, a `Failed` outcome from any fragment halts processing
    /// immediately. When `false`, the error is collected and processing
    /// continues; the last-seen error is propagated (last-wins, matching legacy multicast.rs::process_parallel)
    /// is propagated after all fragments complete.
    ///
    /// `Stopped` outcomes always propagate immediately regardless of this
    /// flag (per ADR-0025 §7 — Stop is successful control flow).
    pub stop_on_exception: bool,
    /// Maximum number of fragments the eager split may materialize.
    ///
    /// Defaults to `camel_api::splitter::DEFAULT_MAX_FRAGMENTS`. A split whose
    /// materialized `len` exceeds this cap is rejected before metadata stamping
    /// and before any fragment is processed; `0` fails closed for any
    /// non-empty split.
    pub max_fragments: usize,
    /// Strategy for aggregating fragment results.
    pub aggregation: AggregationStrategy,
}

impl Clone for SplitSegment {
    fn clone(&self) -> Self {
        Self {
            splitter: self.splitter.clone(),
            body: self.body.clone(),
            parallel: self.parallel,
            parallel_limit: self.parallel_limit,
            stop_on_exception: self.stop_on_exception,
            max_fragments: self.max_fragments,
            aggregation: self.aggregation.clone(),
        }
    }
}

impl camel_api::OutcomePipeline for SplitSegment {
    fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
        Box::new(self.clone())
    }

    fn run<'a>(
        &'a mut self,
        exchange: camel_api::Exchange,
    ) -> Pin<Box<dyn Future<Output = camel_api::PipelineOutcome> + Send + 'a>> {
        let splitter = self.splitter.clone();
        let aggregation = self.aggregation.clone();
        let parallel = self.parallel;
        let parallel_limit = self.parallel_limit;
        let stop_on_exception = self.stop_on_exception;
        let max_fragments = self.max_fragments;
        let body = &mut self.body;

        Box::pin(async move {
            let original = exchange;
            // A typed error from the split expression fails loud as
            // `Failed`, carrying the original error untouched.
            let mut fragments = match splitter.split(&original).await {
                Ok(fragments) => fragments,
                Err(err) => return PipelineOutcome::Failed(err),
            };

            if fragments.is_empty() {
                return PipelineOutcome::Completed(original);
            }

            if fragments.len() > max_fragments {
                return PipelineOutcome::Failed(CamelError::ProcessorError(format!(
                    "Splitter produced {} fragments, exceeding max_fragments {}",
                    fragments.len(),
                    max_fragments
                )));
            }

            // Stamp split metadata on each fragment — exact parity with the
            // previous eager split path (removed with `SplitterService`), so
            // downstream consumers observe the same `CamelSplit*` properties
            // on either split path.
            let total = fragments.len();
            for (i, frag) in fragments.iter_mut().enumerate() {
                frag.set_property(CAMEL_SPLIT_INDEX, Value::from(i as u64));
                frag.set_property(CAMEL_SPLIT_SIZE, Value::from(total as u64));
                frag.set_property(CAMEL_SPLIT_COMPLETE, Value::Bool(i == total - 1));
            }

            if parallel {
                parallel_split(
                    fragments,
                    original,
                    body,
                    &aggregation,
                    parallel_limit,
                    stop_on_exception,
                )
                .await
            } else {
                sequential_split(fragments, original, body, &aggregation, stop_on_exception).await
            }
        })
    }
}

// ── Sequential split ────────────────────────────────────────────────────

async fn sequential_split(
    fragments: Vec<Exchange>,
    original: Exchange,
    body: &mut OutcomeSegment,
    aggregation: &AggregationStrategy,
    stop_on_exception: bool,
) -> PipelineOutcome {
    let mut outputs = Vec::new();
    let mut last_error: Option<CamelError> = None;
    for frag in fragments {
        match body.run(frag).await {
            PipelineOutcome::Completed(ex) => outputs.push(ex),
            PipelineOutcome::Stopped(ex) => return PipelineOutcome::Stopped(ex),
            PipelineOutcome::Failed(err) => {
                if stop_on_exception {
                    return PipelineOutcome::Failed(err);
                }
                // stop_on_exception=false: collect the error and continue.
                last_error = Some(err);
            }
        }
    }
    if let Some(err) = last_error {
        return PipelineOutcome::Failed(err);
    }
    PipelineOutcome::Completed(aggregate_completed(outputs, original, aggregation.clone()))
}

// ── Parallel split ──────────────────────────────────────────────────────

/// Parallel split with lowest-index-wins CAS semantics.
///
/// See spec §5.2.2 line 497 for the CAS guarantee and §5.6 line 544 for the
/// "no abrupt abort" in-flight task policy (pre-start gate + run-to-completion).
async fn parallel_split(
    fragments: Vec<Exchange>,
    original: Exchange,
    body: &mut OutcomeSegment,
    aggregation: &AggregationStrategy,
    parallel_limit: Option<usize>,
    stop_on_exception: bool,
) -> PipelineOutcome {
    use futures::FutureExt;
    use std::panic::AssertUnwindSafe;
    use tokio::sync::Semaphore;

    let stopped_seen = Arc::new(AtomicBool::new(false));
    let stopped_idx = Arc::new(AtomicUsize::new(usize::MAX));
    let aggregation = aggregation.clone();
    let semaphore = parallel_limit
        .filter(|&limit| limit > 0)
        .map(|limit| Arc::new(Semaphore::new(limit)));

    let mut set = match BranchSet::new() {
        Ok(set) => set,
        Err(err) => return PipelineOutcome::Failed(err),
    };

    for (idx, frag) in fragments.into_iter().enumerate() {
        let mut body = body.clone();
        let stopped_seen = Arc::clone(&stopped_seen);
        let stopped_idx = Arc::clone(&stopped_idx);
        let sem = semaphore.clone();
        set.spawn(
            async move {
                // Pre-start gate: a lower-index branch already stopped.
                // This is the ONLY cancellation check — once a body starts
                // running, it runs to completion (spec §5.6: "in-flight futures
                // MUST NOT be abruptly aborted").
                if stopped_seen.load(Ordering::SeqCst) {
                    return (idx, None);
                }
                // Acquire semaphore permit if parallel_limit is set.
                let _permit: Option<tokio::sync::OwnedSemaphorePermit> = match &sem {
                    Some(s) => match std::sync::Arc::clone(s).acquire_owned().await {
                        Ok(p) => Some(p),
                        Err(_) => {
                            return (
                                idx,
                                Some(PipelineOutcome::Failed(CamelError::ProcessorError(
                                    "semaphore closed".into(),
                                ))),
                            );
                        }
                    },
                    None => None,
                };
                // Re-check pre-start gate after permit acquisition
                // (another branch may have stopped while we were waiting).
                if stopped_seen.load(Ordering::SeqCst) {
                    return (idx, None);
                }
                // Run body; the Stop CAS stays inside the caught future so a
                // Stopped branch is observed before any unwind mapping.
                //
                // bd rc-f88o / rc-u1cak.1: a panicking parallel branch is
                // zero-success attempted work under ADR-0058 and maps to a
                // representative Failed(ProcessorError) instead of being dropped
                // from outcome/accounting/last_error (an uncaught panic surfaces
                // as a JoinError, which the drain loop below discards, losing the
                // branch index). mem::forget avoids a second panic from the
                // payload's Drop outside catch_unwind — that would recreate the
                // dropped-JoinError defect; multicast_segment.rs carries the same
                // discipline.
                let outcome = async {
                    let outcome = body.run(frag).await;
                    if let PipelineOutcome::Stopped(_) = &outcome {
                        // Lower-the-value CAS: ensures lowest-branch-index wins
                        // even under simultaneous Stop (spec §5.2.2 line 497).
                        // Loop until our idx is recorded or a lower idx has already
                        // claimed it.
                        loop {
                            let cur = stopped_idx.load(Ordering::SeqCst);
                            if idx >= cur {
                                break; // a lower index already won
                            }
                            match stopped_idx.compare_exchange_weak(
                                cur,
                                idx,
                                Ordering::SeqCst,
                                Ordering::SeqCst,
                            ) {
                                Ok(_) => break,
                                Err(actual) => {
                                    // CAS failed — `actual` is the new cur; loop and
                                    // retry with updated value.
                                    if actual <= idx {
                                        break;
                                    }
                                }
                            }
                        }
                        stopped_seen.store(true, Ordering::SeqCst);
                    }
                    outcome
                };
                let outcome = match AssertUnwindSafe(outcome).catch_unwind().await {
                    Ok(outcome) => outcome,
                    Err(panic_payload) => {
                        let failure = PipelineOutcome::Failed(CamelError::ProcessorError(format!(
                            "split branch {idx} panicked"
                        )));
                        std::mem::forget(panic_payload);
                        failure
                    }
                };
                (idx, Some(outcome))
            },
            move |_raw| {
                (
                    idx,
                    Some(PipelineOutcome::Failed(CamelError::ProcessorError(
                        format!("split branch {idx} panicked"),
                    ))),
                )
            },
        );
    }

    // Wait for ALL in-flight branches to finish (spec §5.6: no abrupt
    // abort). Post-stop outputs are discarded at aggregation, but the
    // branches DO complete.
    let mut results: Vec<(usize, PipelineOutcome)> = Vec::new();
    while let Some(res) = set.join_next().await {
        if let Ok((idx, Some(o))) = res {
            results.push((idx, o));
        }
    }

    // Deterministic lowest-branch-index wins (spec §5.2.2 line 497).
    if stopped_seen.load(Ordering::SeqCst) {
        let winning_idx = stopped_idx.load(Ordering::SeqCst);
        if winning_idx == usize::MAX {
            tracing::warn!(
                target: "camel.phase4.split",
                "stopped_seen=true but stopped_idx=usize::MAX — race condition; falling back to pre-split exchange"
            );
            return PipelineOutcome::Stopped(original);
        }
        let stopped_ex = results
            .iter()
            .find(|(idx, _)| *idx == winning_idx)
            .and_then(|(_, o)| match o {
                PipelineOutcome::Stopped(ex) => Some(ex.branch_clone()),
                _ => None,
            });
        if let Some(ex) = stopped_ex {
            return PipelineOutcome::Stopped(ex);
        }
        tracing::warn!(
            target: "camel.phase4.split",
            winning_idx = winning_idx,
            "winning_idx not found in results — falling back to pre-split exchange"
        );
        return PipelineOutcome::Stopped(original);
    }

    // No Stop — check for Failed.
    // stop_on_exception=true: propagate first Failed (lowest branch index).
    // stop_on_exception=false: collect last error (last-wins) and propagate at end.
    results.sort_by_key(|(idx, _)| *idx);
    if stop_on_exception {
        let mut first_failed: Option<(usize, CamelError)> = None;
        for (idx, o) in &results {
            if let PipelineOutcome::Failed(err) = o
                && first_failed
                    .as_ref()
                    .map(|(i, _)| *i > *idx)
                    .unwrap_or(true)
            {
                first_failed = Some((*idx, err.clone()));
            }
        }
        if let Some((_, err)) = first_failed {
            return PipelineOutcome::Failed(err);
        }
    } else {
        // Collect last error (last-wins, matching MulticastSegment semantics).
        let mut last_error: Option<CamelError> = None;
        for (_, o) in &results {
            if let PipelineOutcome::Failed(err) = o {
                last_error = Some(err.clone());
            }
        }
        if let Some(err) = last_error {
            return PipelineOutcome::Failed(err);
        }
    }

    // All Completed — aggregate.
    let completed: Vec<Exchange> = results
        .into_iter()
        .filter_map(|(_, o)| match o {
            PipelineOutcome::Completed(ex) => Some(ex),
            _ => None,
        })
        .collect();
    PipelineOutcome::Completed(aggregate_completed(completed, original, aggregation))
}

// ── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use camel_api::Message;

    // ── Test helpers ───────────────────────────────────────────────────

    /// Helper: OutcomePipeline body that always returns `Completed(exchange)`.
    #[derive(Clone)]
    #[allow(dead_code)]
    struct CompletedBody;
    impl camel_api::OutcomePipeline for CompletedBody {
        fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
            Box::new(CompletedBody)
        }
        fn run<'a>(
            &'a mut self,
            exchange: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            Box::pin(async move { PipelineOutcome::Completed(exchange) })
        }
    }

    /// Helper: OutcomePipeline body that always returns `Stopped(exchange)`.
    #[derive(Clone)]
    #[allow(dead_code)]
    struct StopBody;
    impl camel_api::OutcomePipeline for StopBody {
        fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
            Box::new(StopBody)
        }
        fn run<'a>(
            &'a mut self,
            exchange: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            Box::pin(async move { PipelineOutcome::Stopped(exchange) })
        }
    }

    /// Helper: OutcomePipeline body that stops on the nth invocation (0-indexed).
    #[derive(Clone)]
    struct StopOnNthBody {
        counter: Arc<AtomicUsize>,
        stop_at: usize,
    }
    impl camel_api::OutcomePipeline for StopOnNthBody {
        fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
            Box::new(self.clone())
        }
        fn run<'a>(
            &'a mut self,
            exchange: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            let count = self.counter.fetch_add(1, Ordering::SeqCst);
            let stop_at = self.stop_at;
            Box::pin(async move {
                if count >= stop_at {
                    PipelineOutcome::Stopped(exchange)
                } else {
                    PipelineOutcome::Completed(exchange)
                }
            })
        }
    }

    /// Helper: OutcomePipeline body that mutates the exchange body then stops.
    #[derive(Clone)]
    struct MutateAndStopBody;
    impl camel_api::OutcomePipeline for MutateAndStopBody {
        fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
            Box::new(MutateAndStopBody)
        }
        fn run<'a>(
            &'a mut self,
            mut exchange: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            Box::pin(async move {
                exchange.input.body = Body::Text("mutated-by-body".to_string());
                PipelineOutcome::Stopped(exchange)
            })
        }
    }

    /// Helper: OutcomePipeline body that panics for configured fragments.
    ///
    /// Dispatch is by fragment body text (`"frag-0"`, `"frag-1"`, ...):
    /// - `panic_on` fragments await `barrier` (if any), set `ran`, and panic
    ///   immediately — there is no await between the flag store and the panic.
    /// - `stop_on` fragments await `barrier`, then return `Stopped` carrying
    ///   the configured stop body.
    /// - `fail_on` fragments await `barrier`, then return a normal
    ///   `Failed(ProcessorError(message))`.
    /// - anything else returns `Completed(exchange)`.
    #[derive(Clone, Default)]
    struct PanickingBody {
        panic_on: Vec<String>,
        stop_on: Option<(String, String)>,
        fail_on: Vec<(String, String)>,
        barrier: Option<Arc<tokio::sync::Barrier>>,
        ran: Arc<AtomicBool>,
    }
    impl camel_api::OutcomePipeline for PanickingBody {
        fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
            Box::new(self.clone())
        }
        fn run<'a>(
            &'a mut self,
            exchange: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            let body_text = exchange.input.body.as_text().unwrap_or("").to_string();
            let should_panic = self
                .panic_on
                .iter()
                .any(|t| t.as_str() == body_text.as_str());
            let stop_body = self
                .stop_on
                .as_ref()
                .filter(|(t, _)| t.as_str() == body_text.as_str())
                .map(|(_, stop_body)| stop_body.clone());
            let fail_message = self
                .fail_on
                .iter()
                .find(|(t, _)| t.as_str() == body_text.as_str())
                .map(|(_, message)| message.clone());
            let barrier = self.barrier.clone();
            let ran = Arc::clone(&self.ran);
            Box::pin(async move {
                if let Some(barrier) = &barrier {
                    barrier.wait().await;
                }
                if should_panic {
                    ran.store(true, Ordering::SeqCst);
                    panic!("boom");
                }
                if let Some(stop_body) = stop_body {
                    let mut exchange = exchange;
                    exchange.input.body = Body::Text(stop_body);
                    return PipelineOutcome::Stopped(exchange);
                }
                if let Some(message) = fail_message {
                    return PipelineOutcome::Failed(CamelError::ProcessorError(message));
                }
                PipelineOutcome::Completed(exchange)
            })
        }
    }

    // ── Test 1: Sequential split — Stop halts remaining fragments ──

    #[tokio::test]
    async fn stop_inside_split_sequential_halts_remaining_fragments() {
        let invocations = Arc::new(AtomicUsize::new(0));
        let body = StopOnNthBody {
            counter: Arc::clone(&invocations),
            stop_at: 1, // stop on the 2nd fragment (index 1)
        };

        let mut seg = SplitSegment {
            splitter: camel_api::SplitSource::Sync(camel_api::split_body_lines()),
            body: OutcomeSegment::new(Box::new(body)),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("a\nb\nc"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;

        assert!(matches!(result, PipelineOutcome::Stopped(_)));
        // Fragments 0 (pass) + 1 (stop) = 2 invocations; fragment 2 never runs.
        assert_eq!(invocations.load(Ordering::SeqCst), 2);
    }

    // ── Test 2: Sequential split — Stop preserves exchange mutations ──

    #[tokio::test]
    async fn stop_inside_split_sequential_preserves_exchange_mutations() {
        let mut seg = SplitSegment {
            splitter: camel_api::SplitSource::Sync(camel_api::split_body_lines()),
            body: OutcomeSegment::new(Box::new(MutateAndStopBody)),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("hello"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;

        match result {
            PipelineOutcome::Stopped(ex) => {
                assert_eq!(
                    ex.input.body.as_text(),
                    Some("mutated-by-body"),
                    "Stopped exchange should carry body mutation"
                );
            }
            other => panic!("Expected Stopped, got {other:?}"),
        }
    }

    // ── Test 3: Parallel split — Stop cancels pending, waits in-flight ──
    //
    // NOTE: With JoinSet::spawn, all tasks are eagerly created. The
    // pre-start gate only stops fragments whose spawned closure hasn't
    // been polled yet. This test uses a tokio::sync::Barrier inside the
    // body to ensure ALL fragments pass the pre-start gate, then verifies
    // that in-flight (frag-1) completes even though Stop fires. The
    // "cancels pending" invariant (frag-2 not started) is best-effort;
    // the true invariant is: fragments that DO start MUST run to completion.

    #[tokio::test(flavor = "multi_thread")]
    async fn stop_inside_split_parallel_cancels_pending_and_waits_inflight() {
        use tokio::sync::Barrier;

        let barrier = Arc::new(Barrier::new(3));
        let fragment1_completed = Arc::new(AtomicBool::new(false));
        let fragment2_completed = Arc::new(AtomicBool::new(false));
        let frag1_ok = Arc::clone(&fragment1_completed);
        let frag2_ok = Arc::clone(&fragment2_completed);
        let bar = Arc::clone(&barrier);

        // Custom splitter producing 3 fragments.
        let splitter = SplitSource::Sync(Arc::new(|ex: &Exchange| {
            Ok((0..3)
                .map(|i| {
                    let mut frag = ex.clone();
                    frag.input.body = Body::Text(format!("frag-{i}"));
                    frag
                })
                .collect())
        }));

        /// Body that uses a barrier to synchronize all fragments past the
        /// pre-start gate, then dispatches:
        ///   - frag-0: Stop
        ///   - frag-1: slow (100ms) Completed
        ///   - frag-2: fast Completed (asserts it started, proving no abort)
        struct BarrierDispatchBody {
            barrier: Arc<Barrier>,
            f1_completed: Arc<AtomicBool>,
            f2_completed: Arc<AtomicBool>,
        }
        impl Clone for BarrierDispatchBody {
            fn clone(&self) -> Self {
                Self {
                    barrier: Arc::clone(&self.barrier),
                    f1_completed: Arc::clone(&self.f1_completed),
                    f2_completed: Arc::clone(&self.f2_completed),
                }
            }
        }
        impl camel_api::OutcomePipeline for BarrierDispatchBody {
            fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
                Box::new(self.clone())
            }
            fn run<'a>(
                &'a mut self,
                exchange: Exchange,
            ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
                let bar = Arc::clone(&self.barrier);
                let f1c = Arc::clone(&self.f1_completed);
                let f2c = Arc::clone(&self.f2_completed);
                Box::pin(async move {
                    let body_text = exchange.input.body.as_text().unwrap_or("").to_string();

                    // All fragments synchronize AFTER passing the pre-start gate
                    // (the gate is checked before body.run()). This ensures all
                    // three fragments are in-flight when Stop fires.
                    bar.wait().await;

                    match body_text.as_str() {
                        "frag-0" => PipelineOutcome::Stopped(exchange),
                        "frag-1" => {
                            // Slow in-flight — fragment 0's Stop is recorded and
                            // propagates, but we still complete (spec §5.6).
                            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                            f1c.store(true, Ordering::SeqCst);
                            PipelineOutcome::Completed(exchange)
                        }
                        "frag-2" => {
                            f2c.store(true, Ordering::SeqCst);
                            PipelineOutcome::Completed(exchange)
                        }
                        _ => PipelineOutcome::Completed(exchange),
                    }
                })
            }
        }

        let body = BarrierDispatchBody {
            barrier: bar,
            f1_completed: frag1_ok,
            f2_completed: frag2_ok,
        };

        let mut seg = SplitSegment {
            splitter,
            body: OutcomeSegment::new(Box::new(body)),
            parallel: true,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("test"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;

        assert!(
            matches!(result, PipelineOutcome::Stopped(_)),
            "Expected Stopped, got {result:?}"
        );
        // Fragment 1 was in-flight and completed (no abrupt abort per §5.6).
        assert!(
            fragment1_completed.load(Ordering::SeqCst),
            "fragment 1 should have completed despite Stop"
        );
        // Fragment 2 was also in-flight (barrier ensures all start) and completed.
        assert!(
            fragment2_completed.load(Ordering::SeqCst),
            "fragment 2 should have completed despite Stop"
        );
    }

    // ── Test 4: Parallel split — lowest stopped index wins ──

    #[tokio::test(flavor = "multi_thread")]
    async fn stop_inside_split_parallel_lowest_stopped_index_wins() {
        // Custom splitter producing 3 fragments with index-identifiable body.
        let splitter = SplitSource::Sync(Arc::new(|ex: &Exchange| {
            Ok((0..3)
                .map(|i| {
                    let mut frag = ex.clone();
                    frag.input.body = Body::Text(format!("from-fragment-{i}"));
                    frag
                })
                .collect())
        }));

        // Body that stops for fragments 0 and 2; fragment 1 completes.
        struct DualStopBody;
        impl Clone for DualStopBody {
            fn clone(&self) -> Self {
                DualStopBody
            }
        }
        impl camel_api::OutcomePipeline for DualStopBody {
            fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
                Box::new(DualStopBody)
            }
            fn run<'a>(
                &'a mut self,
                exchange: Exchange,
            ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
                let is_frag0 = exchange
                    .input
                    .body
                    .as_text()
                    .map(|s| s == "from-fragment-0")
                    .unwrap_or(false);
                let is_frag2 = exchange
                    .input
                    .body
                    .as_text()
                    .map(|s| s == "from-fragment-2")
                    .unwrap_or(false);
                Box::pin(async move {
                    if is_frag0 {
                        return PipelineOutcome::Stopped(exchange);
                    }
                    if is_frag2 {
                        // Delay slightly to ensure fragment 0's Stop is recorded first
                        // in the CAS, then verify that lowest index wins.
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                        return PipelineOutcome::Stopped(exchange);
                    }
                    // frag-1: completed
                    PipelineOutcome::Completed(exchange)
                })
            }
        }

        let mut seg = SplitSegment {
            splitter,
            body: OutcomeSegment::new(Box::new(DualStopBody)),
            parallel: true,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("test"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;

        match result {
            PipelineOutcome::Stopped(ex) => {
                assert_eq!(
                    ex.input.body.as_text(),
                    Some("from-fragment-0"),
                    "Lowest stopped index (0) should win, got body {:?}",
                    ex.input.body.as_text()
                );
            }
            other => panic!("Expected Stopped with fragment-0 body, got {other:?}"),
        }
    }

    // ── Tests: parallel split — panicking branches are contained ─────────
    //
    // bd rc-u1cak.1: a panicking parallel branch surfaces as a
    // `JoinError`, which the drain loop drops. Before the fix the split
    // silently returned `Completed` built only from the surviving
    // fragments. A panicking branch is zero-success attempted work under
    // ADR-0058 and must map to a representative `Failed(ProcessorError)`.

    #[tokio::test(flavor = "multi_thread")]
    async fn parallel_split_panicked_branch_is_failed_not_silent_drop() {
        let ran = Arc::new(AtomicBool::new(false));
        let body = PanickingBody {
            panic_on: vec!["frag-1".to_string()],
            ran: Arc::clone(&ran),
            ..Default::default()
        };

        let mut seg = SplitSegment {
            splitter: n_fragment_splitter(3),
            body: OutcomeSegment::new(Box::new(body)),
            parallel: true,
            parallel_limit: None,
            stop_on_exception: false,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("test"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;

        assert!(
            ran.load(Ordering::SeqCst),
            "the panicking fragment must have run (non-vacuous reproduction)"
        );
        match result {
            PipelineOutcome::Failed(err) => assert!(
                err.to_string().contains("split branch 1 panicked"),
                "expected branch-1 panic to map to Failed, got error: {err}"
            ),
            other => {
                panic!("panicking branch was silently dropped: expected Failed, got {other:?}")
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn parallel_split_all_fragments_panicked_returns_representative_failed() {
        let ran = Arc::new(AtomicBool::new(false));
        let body = PanickingBody {
            panic_on: vec!["frag-0".to_string(), "frag-1".to_string()],
            ran: Arc::clone(&ran),
            ..Default::default()
        };

        let mut seg = SplitSegment {
            splitter: n_fragment_splitter(2),
            body: OutcomeSegment::new(Box::new(body)),
            parallel: true,
            parallel_limit: None,
            stop_on_exception: false,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("test"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;

        assert!(
            ran.load(Ordering::SeqCst),
            "at least one panicking fragment must have run"
        );
        match result {
            PipelineOutcome::Failed(err) => assert!(
                err.to_string().contains("split branch 1 panicked"),
                "stop_on_exception=false is last-wins after the index sort; \
                 expected the branch-1 panic, got: {err}"
            ),
            PipelineOutcome::Stopped(_) => {
                panic!("no fragment stops in this test; got Stopped")
            }
            other => panic!("expected a representative Failed, got {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn parallel_split_stopped_wins_over_panicked_branch() {
        use tokio::sync::Barrier;

        let barrier = Arc::new(Barrier::new(2));
        let frag1_ran = Arc::new(AtomicBool::new(false));
        let body = PanickingBody {
            panic_on: vec!["frag-1".to_string()],
            stop_on: Some(("frag-0".to_string(), "stopped-by-frag-0".to_string())),
            barrier: Some(Arc::clone(&barrier)),
            ran: Arc::clone(&frag1_ran),
            ..Default::default()
        };

        let mut seg = SplitSegment {
            splitter: n_fragment_splitter(2),
            body: OutcomeSegment::new(Box::new(body)),
            parallel: true,
            parallel_limit: None,
            stop_on_exception: false,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("test"));
        // Rendezvous guarantees both fragments are in-flight before either
        // produces an outcome; a barrier failure must fail loudly, not hang.
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            camel_api::OutcomePipeline::run(&mut seg, ex),
        )
        .await
        .expect("rendezvous timed out: both fragments must reach the barrier");

        assert!(
            frag1_ran.load(Ordering::SeqCst),
            "the panicking fragment must have run (non-vacuous guard)"
        );
        // Either task may resume first after the barrier: the panic may
        // precede or follow fragment 0's Stop-CAS record. The intentional
        // halt always wins (ADR-0025 §3), order-agnostic.
        match result {
            PipelineOutcome::Stopped(ex) => assert_eq!(
                ex.input.body.as_text(),
                Some("stopped-by-frag-0"),
                "lowest-index intentional halt must win over the panic"
            ),
            PipelineOutcome::Failed(err) => {
                panic!("panic must not win over an intentional Stop; got Failed: {err}")
            }
            other => panic!("expected Stopped, got {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn parallel_split_fail_fast_propagates_lowest_index_panic() {
        let ran = Arc::new(AtomicBool::new(false));
        let body = PanickingBody {
            panic_on: vec!["frag-0".to_string()],
            fail_on: vec![("frag-1".to_string(), "normal failure-1".to_string())],
            ran: Arc::clone(&ran),
            ..Default::default()
        };

        let mut seg = SplitSegment {
            splitter: n_fragment_splitter(2),
            body: OutcomeSegment::new(Box::new(body)),
            parallel: true,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("test"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;

        assert!(
            ran.load(Ordering::SeqCst),
            "the panicking fragment must have run (non-vacuous guard)"
        );
        match result {
            PipelineOutcome::Failed(err) => {
                let message = err.to_string();
                assert!(
                    message.contains("split branch 0 panicked"),
                    "fail-fast must propagate the lowest-index panic, got: {message}"
                );
                assert!(
                    !message.contains("normal failure-1"),
                    "the normal branch-1 failure must lose to the branch-0 panic, got: {message}"
                );
            }
            other => panic!("expected Failed from the panicking branch, got {other:?}"),
        }
    }

    // ── Tests: host-selected branch concurrency mode ────────────────────

    #[test]
    fn split_parallel_cooperative_without_runtime_works() {
        use camel_api::branch_concurrency::{BranchConcurrency, scope};
        use futures::executor::block_on;

        fn parallel_lines_segment(invocations: &Arc<AtomicUsize>) -> SplitSegment {
            SplitSegment {
                splitter: SplitSource::Sync(camel_api::split_body_lines()),
                body: counting_body(invocations),
                parallel: true,
                parallel_limit: None,
                stop_on_exception: true,
                max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
                aggregation: AggregationStrategy::CollectAll,
            }
        }

        let cooperative_invocations = Arc::new(AtomicUsize::new(0));
        let mut cooperative_seg = parallel_lines_segment(&cooperative_invocations);
        let cooperative = block_on(scope(
            BranchConcurrency::Cooperative,
            camel_api::OutcomePipeline::run(
                &mut cooperative_seg,
                Exchange::new(Message::new("a\nb\nc")),
            ),
        ));

        let tasks_invocations = Arc::new(AtomicUsize::new(0));
        let mut tasks_seg = parallel_lines_segment(&tasks_invocations);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build current-thread runtime for the Tasks comparison");
        let tasks = runtime.block_on(scope(
            BranchConcurrency::Tasks,
            camel_api::OutcomePipeline::run(&mut tasks_seg, Exchange::new(Message::new("a\nb\nc"))),
        ));

        assert_eq!(
            cooperative_invocations.load(Ordering::SeqCst),
            3,
            "cooperative mode must run every fragment"
        );
        assert_eq!(
            tasks_invocations.load(Ordering::SeqCst),
            3,
            "Tasks mode must run every fragment"
        );
        match (cooperative, tasks) {
            (PipelineOutcome::Completed(coop_out), PipelineOutcome::Completed(tasks_out)) => {
                assert_eq!(
                    coop_out.input.body,
                    Body::Json(serde_json::json!(["a", "b", "c"])),
                    "cooperative aggregate must collect every line fragment"
                );
                assert_eq!(
                    coop_out.input.body, tasks_out.input.body,
                    "cooperative aggregate must match the Tasks path"
                );
            }
            (coop, tasks) => {
                panic!("expected both modes to complete; cooperative={coop:?}, tasks={tasks:?}")
            }
        }
    }

    #[test]
    fn split_parallel_tasks_without_runtime_fails_typed() {
        use camel_api::branch_concurrency::{BranchConcurrency, scope};
        use futures::executor::block_on;

        let invocations = Arc::new(AtomicUsize::new(0));
        let mut seg = SplitSegment {
            splitter: SplitSource::Sync(camel_api::split_body_lines()),
            body: counting_body(&invocations),
            parallel: true,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::CollectAll,
        };

        let ex = Exchange::new(Message::new("a\nb\nc"));
        let result = block_on(scope(
            BranchConcurrency::Tasks,
            camel_api::OutcomePipeline::run(&mut seg, ex),
        ));

        match result {
            PipelineOutcome::Failed(err) => assert!(
                err.to_string().contains("BranchConcurrency::Tasks"),
                "Tasks without a runtime must name BranchConcurrency::Tasks, got: {err}"
            ),
            other => {
                panic!("Tasks without a runtime must fail with the typed error, got {other:?}")
            }
        }
        assert_eq!(
            invocations.load(Ordering::SeqCst),
            0,
            "no fragment may run when Tasks lacks a runtime"
        );
    }

    #[test]
    fn split_parallel_cooperative_panicking_branch_failed_not_dropped() {
        use camel_api::branch_concurrency::{BranchConcurrency, scope};
        use futures::executor::block_on;

        let ran = Arc::new(AtomicBool::new(false));
        let body = PanickingBody {
            panic_on: vec!["frag-1".to_string()],
            ran: Arc::clone(&ran),
            ..Default::default()
        };
        let mut seg = SplitSegment {
            splitter: n_fragment_splitter(3),
            body: OutcomeSegment::new(Box::new(body)),
            parallel: true,
            parallel_limit: None,
            stop_on_exception: false,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("test"));
        let result = block_on(scope(
            BranchConcurrency::Cooperative,
            camel_api::OutcomePipeline::run(&mut seg, ex),
        ));

        assert!(
            ran.load(Ordering::SeqCst),
            "the panicking fragment must have run (non-vacuous reproduction)"
        );
        match result {
            PipelineOutcome::Failed(err) => assert!(
                err.to_string().contains("split branch 1 panicked"),
                "expected the cooperative branch-1 panic to map to Failed, got error: {err}"
            ),
            PipelineOutcome::Completed(out) => panic!(
                "cooperative panicking branch was silently dropped into Completed with body {:?}",
                out.input.body
            ),
            other => panic!("expected Failed from the panicking branch, got {other:?}"),
        }
    }

    // ── Test 5: parallel_limit enforcement ─────────────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn split_parallel_limit_enforces_concurrency_cap() {
        let concurrent = Arc::new(AtomicUsize::new(0));
        let max_concurrent = Arc::new(AtomicUsize::new(0));

        // Split into 6 fragments. parallel_limit=2.
        let splitter = SplitSource::Sync(Arc::new(|ex: &Exchange| {
            Ok((0..6)
                .map(|i| {
                    let mut frag = ex.clone();
                    frag.input.body = Body::Text(format!("frag-{i}"));
                    frag
                })
                .collect())
        }));

        let c = Arc::clone(&concurrent);
        let mc = Arc::clone(&max_concurrent);
        struct LimitedBody {
            concurrent: Arc<AtomicUsize>,
            max_concurrent: Arc<AtomicUsize>,
        }
        impl Clone for LimitedBody {
            fn clone(&self) -> Self {
                Self {
                    concurrent: Arc::clone(&self.concurrent),
                    max_concurrent: Arc::clone(&self.max_concurrent),
                }
            }
        }
        impl camel_api::OutcomePipeline for LimitedBody {
            fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
                Box::new(self.clone())
            }
            fn run<'a>(
                &'a mut self,
                exchange: Exchange,
            ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
                let c = Arc::clone(&self.concurrent);
                let mc = Arc::clone(&self.max_concurrent);
                Box::pin(async move {
                    let current = c.fetch_add(1, Ordering::SeqCst) + 1;
                    mc.fetch_max(current, Ordering::SeqCst);
                    tokio::task::yield_now().await;
                    c.fetch_sub(1, Ordering::SeqCst);
                    PipelineOutcome::Completed(exchange)
                })
            }
        }

        let mut seg = SplitSegment {
            splitter,
            body: OutcomeSegment::new(Box::new(LimitedBody {
                concurrent: c,
                max_concurrent: mc,
            })),
            parallel: true,
            parallel_limit: Some(2),
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("test"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;
        assert!(
            matches!(result, PipelineOutcome::Completed(_)),
            "Expected Completed, got {result:?}"
        );

        let observed_max = max_concurrent.load(Ordering::SeqCst);
        assert!(
            observed_max <= 2,
            "parallel_limit=2 but max concurrency was {observed_max}"
        );
    }

    // ── Test 6: stop_on_exception=true (sequential) ────────────────────

    #[tokio::test]
    async fn split_sequential_stop_on_exception_true() {
        // 5 fragments, fail on 2nd (index 1). stop_on_exception=true → stops.
        fn make_fail_body(
            fail_at: usize,
            counter: Arc<AtomicUsize>,
        ) -> impl camel_api::OutcomePipeline + Clone {
            #[derive(Clone)]
            struct FailAtBody {
                fail_at: usize,
                counter: Arc<AtomicUsize>,
            }
            impl camel_api::OutcomePipeline for FailAtBody {
                fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
                    Box::new(self.clone())
                }
                fn run<'a>(
                    &'a mut self,
                    exchange: Exchange,
                ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
                    let count = self.counter.fetch_add(1, Ordering::SeqCst);
                    let fail_at = self.fail_at;
                    Box::pin(async move {
                        if count == fail_at {
                            PipelineOutcome::Failed(CamelError::ProcessorError(format!(
                                "fail at {count}"
                            )))
                        } else {
                            PipelineOutcome::Completed(exchange)
                        }
                    })
                }
            }
            FailAtBody { fail_at, counter }
        }

        let invocations = Arc::new(AtomicUsize::new(0));
        let body = make_fail_body(1, Arc::clone(&invocations));
        let mut seg = SplitSegment {
            splitter: camel_api::SplitSource::Sync(camel_api::split_body_lines()),
            body: OutcomeSegment::new(Box::new(body)),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("a\nb\nc\nd\ne"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;

        assert!(
            matches!(result, PipelineOutcome::Failed(_)),
            "stop_on_exception=true should propagate first failure"
        );
        // Only 2 fragments processed (index 0 passed, index 1 failed);
        // fragments 2-4 never run.
        assert_eq!(
            invocations.load(Ordering::SeqCst),
            2,
            "should stop after 2 fragments (0 pass, 1 fail)"
        );
    }

    // ── Test 7: stop_on_exception=false (sequential) ───────────────────

    #[tokio::test]
    async fn split_sequential_stop_on_exception_false() {
        // 5 fragments, fail on 2nd (index 1). stop_on_exception=false → continues.
        fn make_fail_body(
            fail_at: usize,
            counter: Arc<AtomicUsize>,
        ) -> impl camel_api::OutcomePipeline + Clone {
            #[derive(Clone)]
            struct FailAtBody {
                fail_at: usize,
                counter: Arc<AtomicUsize>,
            }
            impl camel_api::OutcomePipeline for FailAtBody {
                fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
                    Box::new(self.clone())
                }
                fn run<'a>(
                    &'a mut self,
                    exchange: Exchange,
                ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
                    let count = self.counter.fetch_add(1, Ordering::SeqCst);
                    let fail_at = self.fail_at;
                    Box::pin(async move {
                        if count == fail_at {
                            PipelineOutcome::Failed(CamelError::ProcessorError(format!(
                                "fail at {count}"
                            )))
                        } else {
                            PipelineOutcome::Completed(exchange)
                        }
                    })
                }
            }
            FailAtBody { fail_at, counter }
        }

        let invocations = Arc::new(AtomicUsize::new(0));
        let body = make_fail_body(1, Arc::clone(&invocations));
        let mut seg = SplitSegment {
            splitter: camel_api::SplitSource::Sync(camel_api::split_body_lines()),
            body: OutcomeSegment::new(Box::new(body)),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: false,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("a\nb\nc\nd\ne"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;

        // With stop_on_exception=false, processing continues after failure;
        // last error is propagated.
        assert!(
            matches!(result, PipelineOutcome::Failed(_)),
            "stop_on_exception=false should still propagate error at end"
        );
        // All 5 fragments processed.
        assert_eq!(
            invocations.load(Ordering::SeqCst),
            5,
            "all fragments should be processed when stop_on_exception=false"
        );
    }

    // ── Test 8: stop_on_exception=true (parallel) ──────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn split_parallel_stop_on_exception_true() {
        let splitter = SplitSource::Sync(Arc::new(|ex: &Exchange| {
            Ok((0..5)
                .map(|i| {
                    let mut frag = ex.clone();
                    frag.input.body = Body::Text(format!("frag-{i}"));
                    frag
                })
                .collect())
        }));

        // All fragments fail. stop_on_exception=true → first Failed propagated.
        let invocations = Arc::new(AtomicUsize::new(0));
        struct FailBody {
            counter: Arc<AtomicUsize>,
        }
        impl Clone for FailBody {
            fn clone(&self) -> Self {
                Self {
                    counter: Arc::clone(&self.counter),
                }
            }
        }
        impl camel_api::OutcomePipeline for FailBody {
            fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
                Box::new(self.clone())
            }
            fn run<'a>(
                &'a mut self,
                _exchange: Exchange,
            ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
                let count = self.counter.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    PipelineOutcome::Failed(CamelError::ProcessorError(format!("fail {count}")))
                })
            }
        }

        let mut seg = SplitSegment {
            splitter,
            body: OutcomeSegment::new(Box::new(FailBody {
                counter: Arc::clone(&invocations),
            })),
            parallel: true,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("test"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;

        assert!(
            matches!(result, PipelineOutcome::Failed(_)),
            "stop_on_exception=true should propagate first failure"
        );
        // All 5 spawned (JoinSet), all completed.
        assert_eq!(
            invocations.load(Ordering::SeqCst),
            5,
            "all fragments should be spawned"
        );
    }

    // ── Test 9: stop_on_exception=false (parallel) ─────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn split_parallel_stop_on_exception_false() {
        let splitter = SplitSource::Sync(Arc::new(|ex: &Exchange| {
            Ok((0..5)
                .map(|i| {
                    let mut frag = ex.clone();
                    frag.input.body = Body::Text(format!("frag-{i}"));
                    frag
                })
                .collect())
        }));

        // Fragment 0 passes, 1 fails, 2-4 pass.
        let invocations = Arc::new(AtomicUsize::new(0));
        struct MixedBody {
            counter: Arc<AtomicUsize>,
        }
        impl Clone for MixedBody {
            fn clone(&self) -> Self {
                Self {
                    counter: Arc::clone(&self.counter),
                }
            }
        }
        impl camel_api::OutcomePipeline for MixedBody {
            fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
                Box::new(self.clone())
            }
            fn run<'a>(
                &'a mut self,
                exchange: Exchange,
            ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
                let count = self.counter.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    if count == 1 {
                        PipelineOutcome::Failed(CamelError::ProcessorError("fail 1".into()))
                    } else {
                        PipelineOutcome::Completed(exchange)
                    }
                })
            }
        }

        let mut seg = SplitSegment {
            splitter,
            body: OutcomeSegment::new(Box::new(MixedBody {
                counter: Arc::clone(&invocations),
            })),
            parallel: true,
            parallel_limit: None,
            stop_on_exception: false,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("test"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;

        // stop_on_exception=false → last error propagated at end.
        assert!(
            matches!(result, PipelineOutcome::Failed(_)),
            "stop_on_exception=false should propagate failure at end; got {result:?}"
        );
        assert_eq!(
            invocations.load(Ordering::SeqCst),
            5,
            "all fragments should be spawned"
        );
    }

    // ── Test 10: Split expression error → Failed, body never runs ──────

    #[tokio::test]
    async fn test_split_segment_expression_error_is_failed() {
        /// Recording body: counts invocations, always completes.
        #[derive(Clone)]
        struct RecordingBody {
            counter: Arc<AtomicUsize>,
        }
        impl camel_api::OutcomePipeline for RecordingBody {
            fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
                Box::new(self.clone())
            }
            fn run<'a>(
                &'a mut self,
                exchange: Exchange,
            ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
                self.counter.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move { PipelineOutcome::Completed(exchange) })
            }
        }

        let invocations = Arc::new(AtomicUsize::new(0));
        let splitter = SplitSource::Sync(Arc::new(|_| {
            Err(CamelError::TypeConversionFailed(
                "declarative split requires a text or array value, got number; add an unmarshal step before split"
                    .to_string(),
            ))
        }));

        let mut seg = SplitSegment {
            splitter,
            body: OutcomeSegment::new(Box::new(RecordingBody {
                counter: Arc::clone(&invocations),
            })),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("anything"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;

        match result {
            PipelineOutcome::Failed(err) => {
                let msg = err.to_string();
                assert!(
                    msg.contains("declarative split"),
                    "carried error should mention 'declarative split': {msg}"
                );
            }
            other => panic!("Expected Failed, got {other:?}"),
        }
        assert_eq!(
            invocations.load(Ordering::SeqCst),
            0,
            "body segment must record zero invocations when the split expression errors"
        );
    }

    #[tokio::test]
    async fn split_segment_wrong_type_body_fails_loud() {
        // Splitting a Text body with body_json_array must fail with the typed
        // message, not silently pass the original body through.
        let invocations = Arc::new(AtomicUsize::new(0));

        #[derive(Clone)]
        struct RecordingBody {
            counter: Arc<AtomicUsize>,
        }
        impl camel_api::OutcomePipeline for RecordingBody {
            fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
                Box::new(self.clone())
            }
            fn run<'a>(
                &'a mut self,
                exchange: Exchange,
            ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
                self.counter.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move { PipelineOutcome::Completed(exchange) })
            }
        }

        let mut seg = SplitSegment {
            splitter: SplitSource::Sync(camel_api::split_body_json_array()),
            body: OutcomeSegment::new(Box::new(RecordingBody {
                counter: Arc::clone(&invocations),
            })),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new(Body::Text("a,b".to_string())));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;

        match result {
            PipelineOutcome::Failed(err) => {
                let msg = err.to_string();
                for needle in [
                    "body_json_array",
                    "text",
                    "json (array)",
                    "add an unmarshal step before split",
                ] {
                    assert!(msg.contains(needle), "message '{msg}' missing '{needle}'");
                }
            }
            other => panic!("wrong body type must fail loud, got {other:?}"),
        }
        assert_eq!(
            invocations.load(Ordering::SeqCst),
            0,
            "body segment must record zero invocations when the split expression errors"
        );
    }

    #[tokio::test]
    async fn split_segment_async_error_propagates_before_fragments() {
        use camel_api::BoxValueFuture;

        let invocations = Arc::new(AtomicUsize::new(0));

        #[derive(Clone)]
        struct RecordingBody {
            counter: Arc<AtomicUsize>,
        }
        impl camel_api::OutcomePipeline for RecordingBody {
            fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
                Box::new(self.clone())
            }
            fn run<'a>(
                &'a mut self,
                exchange: Exchange,
            ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
                self.counter.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move { PipelineOutcome::Completed(exchange) })
            }
        }

        let splitter = SplitSource::Async(Arc::new(|_: &Exchange| {
            Box::pin(async { Err(CamelError::ProcessorError("split boom".into())) })
                as BoxValueFuture
        }));

        let mut seg = SplitSegment {
            splitter,
            body: OutcomeSegment::new(Box::new(RecordingBody {
                counter: Arc::clone(&invocations),
            })),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("a\nb\nc"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;

        assert!(
            matches!(result, PipelineOutcome::Failed(CamelError::ProcessorError(ref e)) if e.contains("split boom")),
            "an async split-expression failure must propagate; got {result:?}"
        );
        assert_eq!(
            invocations.load(Ordering::SeqCst),
            0,
            "no fragment may reach the sub-pipeline when the split expression fails"
        );
    }
    // ── Tests 11-13: fragment metadata stamping ────────────────────────

    /// Helper: OutcomePipeline body that captures the split metadata
    /// properties (index, size, complete) from each fragment exchange
    /// into a shared buffer.
    #[derive(Clone)]
    struct MetadataCaptureBody {
        triples: Arc<std::sync::Mutex<Vec<(u64, u64, bool)>>>,
    }
    impl camel_api::OutcomePipeline for MetadataCaptureBody {
        fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
            Box::new(self.clone())
        }
        fn run<'a>(
            &'a mut self,
            exchange: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            let triples = Arc::clone(&self.triples);
            Box::pin(async move {
                let index = exchange
                    .property(crate::splitter::CAMEL_SPLIT_INDEX)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(u64::MAX);
                let size = exchange
                    .property(crate::splitter::CAMEL_SPLIT_SIZE)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(u64::MAX);
                let complete = exchange
                    .property(crate::splitter::CAMEL_SPLIT_COMPLETE)
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                triples.lock().unwrap().push((index, size, complete));
                PipelineOutcome::Completed(exchange)
            })
        }
    }

    /// Custom splitter producing `n` fragments with distinguishable bodies.
    fn n_fragment_splitter(n: u64) -> SplitSource {
        SplitSource::Sync(Arc::new(move |ex: &Exchange| {
            Ok((0..n)
                .map(|i| {
                    let mut frag = ex.clone();
                    frag.input.body = Body::Text(format!("frag-{i}"));
                    frag
                })
                .collect())
        }))
    }

    #[tokio::test]
    async fn sequential_split_stamps_fragment_metadata() {
        let triples = Arc::new(std::sync::Mutex::new(Vec::new()));

        let mut seg = SplitSegment {
            splitter: n_fragment_splitter(3),
            body: OutcomeSegment::new(Box::new(MetadataCaptureBody {
                triples: Arc::clone(&triples),
            })),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("test"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;
        assert!(
            matches!(result, PipelineOutcome::Completed(_)),
            "Expected Completed, got {result:?}"
        );

        assert_eq!(
            *triples.lock().unwrap(),
            vec![(0, 3, false), (1, 3, false), (2, 3, true)]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn parallel_split_stamps_fragment_metadata() {
        let triples = Arc::new(std::sync::Mutex::new(Vec::new()));

        let mut seg = SplitSegment {
            splitter: n_fragment_splitter(3),
            body: OutcomeSegment::new(Box::new(MetadataCaptureBody {
                triples: Arc::clone(&triples),
            })),
            parallel: true,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("test"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;
        assert!(
            matches!(result, PipelineOutcome::Completed(_)),
            "Expected Completed, got {result:?}"
        );

        let mut got = triples.lock().unwrap().clone();
        got.sort_by_key(|(idx, _, _)| *idx);
        assert_eq!(got, vec![(0, 3, false), (1, 3, false), (2, 3, true)]);
    }

    #[tokio::test]
    async fn single_fragment_is_complete() {
        let triples = Arc::new(std::sync::Mutex::new(Vec::new()));

        let mut seg = SplitSegment {
            splitter: n_fragment_splitter(1),
            body: OutcomeSegment::new(Box::new(MetadataCaptureBody {
                triples: Arc::clone(&triples),
            })),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let ex = Exchange::new(Message::new("test"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;
        assert!(
            matches!(result, PipelineOutcome::Completed(_)),
            "Expected Completed, got {result:?}"
        );

        assert_eq!(*triples.lock().unwrap(), vec![(0, 1, true)]);
    }

    // ── Ported from the removed Tower split tests ──────────────────────

    #[tokio::test]
    async fn split_segment_empty_fragments_returns_original_unchanged() {
        // Body::Empty → zero fragments → return original unchanged, properties intact.
        let mut seg = SplitSegment {
            splitter: SplitSource::Sync(camel_api::split_body_lines()),
            body: OutcomeSegment::new(Box::new(CompletedBody)),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let mut ex = Exchange::new(Message::default()); // Body::Empty
        ex.set_property("marker", Value::Bool(true));

        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;
        match result {
            PipelineOutcome::Completed(out) => {
                assert!(out.input.body.is_empty());
                assert_eq!(out.property("marker"), Some(&Value::Bool(true)));
            }
            other => panic!("Expected Completed(original), got {other:?}"),
        }
    }

    /// Body that records the split metadata into the body as JSON.
    #[derive(Clone)]
    struct MetadataJsonBody;
    impl camel_api::OutcomePipeline for MetadataJsonBody {
        fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
            Box::new(MetadataJsonBody)
        }
        fn run<'a>(
            &'a mut self,
            exchange: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            Box::pin(async move {
                let index = exchange
                    .property(crate::splitter::CAMEL_SPLIT_INDEX)
                    .cloned();
                let size = exchange
                    .property(crate::splitter::CAMEL_SPLIT_SIZE)
                    .cloned();
                let complete = exchange
                    .property(crate::splitter::CAMEL_SPLIT_COMPLETE)
                    .cloned();
                let mut out = exchange;
                out.input.body = Body::Json(serde_json::json!({
                    "index": index,
                    "size": size,
                    "complete": complete,
                }));
                PipelineOutcome::Completed(out)
            })
        }
    }

    #[tokio::test]
    async fn split_segment_metadata_properties() {
        // Uses split_body_lines + CollectAll so the metadata stamped on each
        // fragment is observable in the aggregated JSON body.
        let mut seg = SplitSegment {
            splitter: SplitSource::Sync(camel_api::split_body_lines()),
            body: OutcomeSegment::new(Box::new(MetadataJsonBody)),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::CollectAll,
        };

        let ex = Exchange::new(Message::new("x\ny\nz"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;

        let expected = serde_json::json!([
            {"index": 0, "size": 3, "complete": false},
            {"index": 1, "size": 3, "complete": false},
            {"index": 2, "size": 3, "complete": true},
        ]);
        match result {
            PipelineOutcome::Completed(out) => match &out.input.body {
                Body::Json(v) => assert_eq!(*v, expected),
                other => panic!("expected JSON body, got {other:?}"),
            },
            other => panic!("Expected Completed, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn split_segment_json_array_body() {
        // split(body_json_array) iterates array elements without tokenizing.
        let mut seg = SplitSegment {
            splitter: SplitSource::Sync(camel_api::split_body_json_array()),
            body: OutcomeSegment::new(Box::new(CompletedBody)),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::CollectAll,
        };

        let msg = Message::new(Body::Json(serde_json::json!([1, 2, 3])));
        let parent = Exchange::new(msg);

        let result = camel_api::OutcomePipeline::run(&mut seg, parent).await;
        match result {
            PipelineOutcome::Completed(out) => match &out.input.body {
                Body::Json(serde_json::Value::Array(arr)) => {
                    assert_eq!(
                        arr,
                        &vec![
                            serde_json::json!(1),
                            serde_json::json!(2),
                            serde_json::json!(3)
                        ]
                    );
                }
                other => panic!("expected JSON array body, got {other:?}"),
            },
            other => panic!("Expected Completed, got {other:?}"),
        }
    }

    /// Body that replaces the body with the fragment correlation id.
    #[derive(Clone)]
    struct CorrelationIdBody;
    impl camel_api::OutcomePipeline for CorrelationIdBody {
        fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
            Box::new(CorrelationIdBody)
        }
        fn run<'a>(
            &'a mut self,
            mut exchange: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            Box::pin(async move {
                exchange.input.body = Body::Text(exchange.correlation_id().to_string());
                PipelineOutcome::Completed(exchange)
            })
        }
    }

    #[tokio::test]
    async fn split_segment_each_fragment_has_unique_correlation_id() {
        let mut seg = SplitSegment {
            splitter: SplitSource::Sync(camel_api::split_body_lines()),
            body: OutcomeSegment::new(Box::new(CorrelationIdBody)),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::CollectAll,
        };

        let ex = Exchange::new(Message::new("a\nb\nc\nd"));
        let result = camel_api::OutcomePipeline::run(&mut seg, ex).await;

        let ids: Vec<String> = match result {
            PipelineOutcome::Completed(out) => match &out.input.body {
                Body::Json(serde_json::Value::Array(arr)) => arr
                    .iter()
                    .map(|v| v.as_str().unwrap_or("").to_string())
                    .collect(),
                other => panic!("expected JSON array of ids, got {other:?}"),
            },
            other => panic!("Expected Completed, got {other:?}"),
        };
        assert_eq!(ids.len(), 4, "should have 4 fragments");
        let unique: std::collections::HashSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), 4, "fragment correlation_ids must be unique");
    }

    // ── Fragment cap ───────────────────────────────────────────────────

    /// Helper: OutcomePipeline body that counts invocations and completes.
    #[derive(Clone)]
    struct CountingBody {
        counter: Arc<AtomicUsize>,
    }
    impl camel_api::OutcomePipeline for CountingBody {
        fn clone_box(&self) -> Box<dyn camel_api::OutcomePipeline> {
            Box::new(self.clone())
        }
        fn run<'a>(
            &'a mut self,
            exchange: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            self.counter.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move { PipelineOutcome::Completed(exchange) })
        }
    }

    fn counting_body(counter: &Arc<AtomicUsize>) -> OutcomeSegment {
        OutcomeSegment::new(Box::new(CountingBody {
            counter: Arc::clone(counter),
        }))
    }

    #[tokio::test]
    async fn split_rejects_above_custom_cap() {
        let invocations = Arc::new(AtomicUsize::new(0));
        let mut seg = SplitSegment {
            splitter: n_fragment_splitter(5),
            body: counting_body(&invocations),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: 4,
            aggregation: AggregationStrategy::LastWins,
        };

        let result =
            camel_api::OutcomePipeline::run(&mut seg, Exchange::new(Message::new("test"))).await;

        match result {
            PipelineOutcome::Failed(err) => assert!(
                err.to_string()
                    .contains("Splitter produced 5 fragments, exceeding max_fragments 4"),
                "error should name the produced count and cap, got {err}"
            ),
            other => panic!("expected Failed, got {other:?}"),
        }
        assert_eq!(
            invocations.load(Ordering::SeqCst),
            0,
            "no fragment may run when the cap is exceeded"
        );
    }

    #[tokio::test]
    async fn split_accepts_at_and_below_custom_cap() {
        let below = Arc::new(AtomicUsize::new(0));
        let mut below_seg = SplitSegment {
            splitter: n_fragment_splitter(3),
            body: counting_body(&below),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: 4,
            aggregation: AggregationStrategy::LastWins,
        };
        let below_result =
            camel_api::OutcomePipeline::run(&mut below_seg, Exchange::new(Message::new("test")))
                .await;
        assert!(
            matches!(below_result, PipelineOutcome::Completed(_)),
            "cap-1 must complete, got {below_result:?}"
        );
        assert_eq!(below.load(Ordering::SeqCst), 3, "cap-1 should run 3 bodies");

        let at = Arc::new(AtomicUsize::new(0));
        let mut at_seg = SplitSegment {
            splitter: n_fragment_splitter(4),
            body: counting_body(&at),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: 4,
            aggregation: AggregationStrategy::LastWins,
        };
        let at_result =
            camel_api::OutcomePipeline::run(&mut at_seg, Exchange::new(Message::new("test"))).await;
        assert!(
            matches!(at_result, PipelineOutcome::Completed(_)),
            "exactly-at-cap must complete, got {at_result:?}"
        );
        assert_eq!(at.load(Ordering::SeqCst), 4, "cap should run 4 bodies");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn split_rejects_before_spawning_parallel() {
        let invocations = Arc::new(AtomicUsize::new(0));
        let mut seg = SplitSegment {
            splitter: n_fragment_splitter(3),
            body: counting_body(&invocations),
            parallel: true,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: 2,
            aggregation: AggregationStrategy::LastWins,
        };

        let result =
            camel_api::OutcomePipeline::run(&mut seg, Exchange::new(Message::new("test"))).await;

        match result {
            PipelineOutcome::Failed(err) => assert!(
                err.to_string()
                    .contains("Splitter produced 3 fragments, exceeding max_fragments 2"),
                "error should name the produced count and cap, got {err}"
            ),
            other => panic!("expected Failed, got {other:?}"),
        }
        assert_eq!(
            invocations.load(Ordering::SeqCst),
            0,
            "no parallel task may spawn when the cap is exceeded"
        );
    }

    #[tokio::test]
    async fn split_rejects_before_processing_sequential() {
        let invocations = Arc::new(AtomicUsize::new(0));
        let mut seg = SplitSegment {
            splitter: n_fragment_splitter(3),
            body: counting_body(&invocations),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: 2,
            aggregation: AggregationStrategy::LastWins,
        };

        let result =
            camel_api::OutcomePipeline::run(&mut seg, Exchange::new(Message::new("test"))).await;

        match result {
            PipelineOutcome::Failed(err) => assert!(
                err.to_string()
                    .contains("Splitter produced 3 fragments, exceeding max_fragments 2"),
                "error should name the produced count and cap, got {err}"
            ),
            other => panic!("expected Failed, got {other:?}"),
        }
        assert_eq!(
            invocations.load(Ordering::SeqCst),
            0,
            "no fragment may run when the cap is exceeded"
        );
    }

    #[tokio::test]
    async fn split_empty_fragments_pass_through_with_cap() {
        let invocations = Arc::new(AtomicUsize::new(0));
        let splitter = SplitSource::Sync(
            Arc::new(|_: &Exchange| Ok(Vec::new())) as camel_api::SplitExpression
        );
        let mut seg = SplitSegment {
            splitter,
            body: counting_body(&invocations),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: 4,
            aggregation: AggregationStrategy::LastWins,
        };

        let result =
            camel_api::OutcomePipeline::run(&mut seg, Exchange::new(Message::new("original")))
                .await;

        match result {
            PipelineOutcome::Completed(out) => {
                assert_eq!(
                    out.input.body.as_text(),
                    Some("original"),
                    "empty split must pass the original exchange through"
                );
            }
            other => panic!("expected Completed, got {other:?}"),
        }
        assert_eq!(
            invocations.load(Ordering::SeqCst),
            0,
            "an empty split must not invoke the body"
        );
    }

    #[tokio::test]
    async fn split_default_cap_respected() {
        assert_eq!(camel_api::splitter::DEFAULT_MAX_FRAGMENTS, 100_000);

        let invocations = Arc::new(AtomicUsize::new(0));
        let mut seg = SplitSegment {
            splitter: n_fragment_splitter(3),
            body: counting_body(&invocations),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let result =
            camel_api::OutcomePipeline::run(&mut seg, Exchange::new(Message::new("test"))).await;

        assert!(
            matches!(result, PipelineOutcome::Completed(_)),
            "3 fragments are well below the default cap, got {result:?}"
        );
        assert_eq!(invocations.load(Ordering::SeqCst), 3, "all 3 bodies run");
    }

    #[tokio::test]
    async fn split_default_cap_plus_one_rejected() {
        let invocations = Arc::new(AtomicUsize::new(0));
        let mut seg = SplitSegment {
            splitter: n_fragment_splitter(100_001),
            body: counting_body(&invocations),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
            aggregation: AggregationStrategy::LastWins,
        };

        let result =
            camel_api::OutcomePipeline::run(&mut seg, Exchange::new(Message::new("test"))).await;

        match result {
            PipelineOutcome::Failed(err) => assert!(
                err.to_string().contains("exceeding max_fragments 100000"),
                "default cap error should name 100000, got {err}"
            ),
            other => panic!("expected Failed, got {other:?}"),
        }
        assert_eq!(
            invocations.load(Ordering::SeqCst),
            0,
            "no fragment may run when the default cap is exceeded"
        );
    }

    #[tokio::test]
    async fn split_zero_cap_fails_closed_non_empty() {
        let invocations = Arc::new(AtomicUsize::new(0));
        let mut seg = SplitSegment {
            splitter: n_fragment_splitter(2),
            body: counting_body(&invocations),
            parallel: false,
            parallel_limit: None,
            stop_on_exception: true,
            max_fragments: 0,
            aggregation: AggregationStrategy::LastWins,
        };

        let result =
            camel_api::OutcomePipeline::run(&mut seg, Exchange::new(Message::new("test"))).await;

        match result {
            PipelineOutcome::Failed(err) => assert!(
                err.to_string().contains("exceeding max_fragments 0"),
                "zero cap must fail closed for non-empty splits, got {err}"
            ),
            other => panic!("expected Failed, got {other:?}"),
        }
        assert_eq!(
            invocations.load(Ordering::SeqCst),
            0,
            "zero cap must reject before processing"
        );
    }
}
