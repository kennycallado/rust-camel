//! The transacted-block runtime segment (sqltrans-exec step 7, ruling 604d).
//!
//! [`TransactedSegment`] wraps one `transacted { datasource }` block body in
//! the block lifecycle: open a session through the provider-neutral
//! [`TransactionManager`] port, install the [`BLOCK_SESSION`] binding for the
//! body task, race the body against the block deadline and the pipeline
//! cancellation token, then finalize per the 604d pseudocode — commit only
//! through the `state() == Active` R7 gate, otherwise the session's TOTAL
//! `rollback()` (the session selects the action from its private `TxPhase`;
//! the segment never re-derives lifecycle rows).
//!
//! Hexagonal boundary: this module is generic over the `camel-api` port. It
//! never references `camel-sql`; the admission `min(block_abs, acquire_abs)`
//! race and its `PoolExhausted` vs `Timeout` primary mapping live inside the
//! manager's `open_session` (the sql component), and this segment maps the
//! open result onto the exchange outcome. The port's `open_session()` carries
//! no block instant (the production manager arms a stand-in internal one), so
//! a ready `PoolExhausted` that resolves with the real block deadline already
//! spent is re-adjudicated HERE, by absolute instants through
//! [`TransactionManager::acquire_deadline`] (rc-9awnc). Step 9 wires the
//! registry-resolved manager and this segment into the executor; nothing here
//! resolves a registry.
//!
//! Decisions this module carries (all traced to a ruling):
//!
//! - **Open seam.** The segment takes an `Arc<dyn TransactionManager>`; the
//!   port's `open_session()` IS the "async closure returning
//!   `Result<Arc<dyn TransactionSession>, TransactionError>`". The segment
//!   still bounds the open await at `block_abs`: the open arm is polled
//!   first (a resolved open is authoritative — its internal race compares
//!   the absolute instants), and the timer resolves only a still-pending
//!   open (tie included → [`TransactionError::Timeout`] with elapsed
//!   measured from block entry): an open hook that ignores the block
//!   deadline can never hang the block.
//! - **Cancellation.** The pipeline cancellation surface is the per-start
//!   `CANCEL_TOKEN` task-local the executor scopes around `run_steps`
//!   (ADR-0043); `run_steps` already maps an observed cancellation to
//!   [`CamelError::ConsumerStopping`]. The per-dispatch `DISPATCH_CANCEL`
//!   trigger (the enqueue-only dispatch marker, scoped per pipeline call)
//!   joins the same block-level cancellation arm: either token firing
//!   resolves the body race as cancelled and fails the R6 commit cutoff,
//!   and the block finalizes through the frozen 604d pseudocode — rollback
//!   before the cutoff, detach on uncertainty. The frozen
//!   `TransactionError` family has NO cancellation variant, so the
//!   segment's cancellation primary is [`CamelError::ConsumerStopping`] —
//!   the established convention — never `Timeout` (a deadline is not a
//!   cancellation).
//! - **Cleanup context.** The 604d `(Some(p), Err(u))` row reports
//!   `p.with_cleanup(u, TransactionOutcome::Detached)`: the primary stays the
//!   carry's `#[source]` and classification (`classify`, `variant_name`)
//!   delegates to it, so the body error is primary and the finalization
//!   uncertainty is carried in the outcome, not substituted for it. The
//!   `warn!` on that row is observability only — it no longer carries the
//!   context. The `Detached` claim assumes the join contract that a body
//!   does not finalize the block session through the public
//!   `BlockSession::session()` handle (`camel-api`'s `join` module says the
//!   caller "must not finalize it"); a body that breaks that contract can
//!   make the defensive `Finalizing`/`Done` rollback row reachable, where the
//!   session reports `RollbackUncertain` without detaching. The
//!   `(None, Err(u))` row reports `u` itself (there is no primary to
//!   protect).
//! - **Scope id.** The id is allocated at COMPILE time — one per compiled
//!   block by `next_join_scope()` — and baked via `with_baked_scope`, so
//!   every execution (and every clone) of that block installs the SAME id
//!   through the [`BlockSession`], which is what the joined-sql steps compare
//!   against. `scope_seq` and [`TransactedSegment::run_with_scope`] remain
//!   the unbaked fallback seams for hand-built segments (fixtures) that never
//!   go through the compiler; their id space is disjoint from the compiled
//!   one (see [`TransactedSegment::run`]).
//!
//! [`BLOCK_SESSION`]: camel_api::transaction::join::BLOCK_SESSION

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;

use camel_api::CamelError;
use camel_api::Exchange;
use camel_api::OutcomePipeline;
use camel_api::OutcomeSegment;
use camel_api::PipelineOutcome;
use camel_api::TransactionState;
use camel_api::transaction::TransactionError;
use camel_api::transaction::TransactionManager;
use camel_api::transaction::TransactionOutcome;
use camel_api::transaction::TransactionSession;
use camel_api::transaction::join::BlockSession;
use camel_api::transaction::join::JoinScope;
use tokio_util::sync::CancellationToken;

use crate::lifecycle::adapters::route_compiler::CANCEL_TOKEN;
use crate::lifecycle::adapters::route_compiler::DISPATCH_CANCEL;

/// Default block deadline measured at block entry (frozen spec "Block
/// timeout": default 30 s, per-block override).
pub const DEFAULT_BLOCK_TIMEOUT: Duration = Duration::from_secs(30);

/// First id of the per-segment fallback id space (see [`TransactedSegment::run`]).
///
/// Compiled ids come from the process-global [`next_join_scope`] counter
/// starting at 0; the fallback space starts at `1 << 63` so the two can never
/// meet in practice (that would need 2^63 allocations on either side). A
/// hand-built segment therefore never shares a scope id with a compiled
/// block — notably not id 0.
const FALLBACK_SCOPE_BASE: u64 = 1 << 63;

/// Allocate the next compile-time [`JoinScope`] from the process-global
/// counter (sqltrans-exec 1.2).
///
/// The `Transacted` compiler arm calls this ONCE per compiled block and
/// bakes the result via [`TransactedSegment::with_baked_scope`]: the id is
/// then stable across every execution of that block (and shared by its
/// clones), which is the contract the joined-sql steps compare against.
/// Blocks compiled without baking keep the per-run `scope_seq` fallback,
/// whose id space is disjoint from this counter's.
#[must_use]
pub(crate) fn next_join_scope() -> JoinScope {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    JoinScope::new(SEQ.fetch_add(1, Ordering::Relaxed))
}

/// Outcome-aware structural segment for a `transacted { datasource }` block.
///
/// Operates at the [`PipelineOutcome`] layer so a clean `Stopped` from the
/// body propagates unchanged per ADR-0025 — a Stop is successful control
/// flow and MUST NOT become a rollback report (604c R2).
#[derive(Clone)]
pub struct TransactedSegment {
    /// Datasource the block is transacted on; names every typed error.
    pub datasource: String,
    /// Block deadline measured from entry; default [`DEFAULT_BLOCK_TIMEOUT`],
    /// per-block override through [`TransactedSegment::with_block_timeout`].
    pub block_timeout: Duration,
    /// Open seam: `open_session()` checks out + hygienizes the connection
    /// (lazy — `BEGIN` is never sent here). Resolved above this segment.
    pub manager: Arc<dyn TransactionManager>,
    /// The block body pipeline.
    pub body: OutcomeSegment,
    /// Per-execution scope allocation, shared across clones so two runs of
    /// the same compiled block never observe the same scope id. Starts at
    /// [`FALLBACK_SCOPE_BASE`], which keeps the fallback space disjoint from
    /// the compiled one. Consulted only when no scope was baked (see
    /// [`Self::with_baked_scope`]).
    scope_seq: Arc<AtomicU64>,
    /// Scope id baked at COMPILE time (sqltrans-exec 1.2): the compiler
    /// allocates ONE [`JoinScope`] per compiled block, so every execution —
    /// and every clone — of that block installs the same id, which is what
    /// the joined-sql steps compare against. `None` keeps the per-run
    /// `scope_seq` fallback.
    baked_scope: Option<JoinScope>,
}

impl TransactedSegment {
    /// Build a segment on `datasource` with the default block timeout.
    #[must_use]
    pub fn new(
        datasource: impl Into<String>,
        manager: Arc<dyn TransactionManager>,
        body: OutcomeSegment,
    ) -> Self {
        Self {
            datasource: datasource.into(),
            block_timeout: DEFAULT_BLOCK_TIMEOUT,
            manager,
            body,
            scope_seq: Arc::new(AtomicU64::new(FALLBACK_SCOPE_BASE)),
            baked_scope: None,
        }
    }

    /// Override the block deadline (frozen spec "Block timeout": per-block
    /// override of the 30 s default).
    #[must_use]
    pub fn with_block_timeout(mut self, block_timeout: Duration) -> Self {
        self.block_timeout = block_timeout;
        self
    }

    /// Bake the compile-time scope id into this segment (sqltrans-exec 1.2).
    ///
    /// The compiler allocates ONE [`JoinScope`] per compiled block from the
    /// process-global counter and bakes it here: every run — and every clone
    /// — of the block then installs the SAME id, which is what the joined
    /// steps compare against. [`Self::run`] stops consulting `scope_seq`
    /// when a scope is baked.
    #[must_use]
    pub(crate) fn with_baked_scope(mut self, scope: JoinScope) -> Self {
        self.baked_scope = Some(scope);
        self
    }

    /// Run the block with the baked compile-time scope id, or a fallback id.
    ///
    /// A baked scope (`Self::with_baked_scope`) wins: it is the id the
    /// compiler allocated for this block and the one joined steps compare
    /// against. Without a bake (hand-built segments, fixtures) the shared
    /// `scope_seq` counter allocates from a disjoint high base (`1 << 63`)
    /// upward — the compiled space starts at 0 — so a hand-built segment and
    /// a compiled block can never carry the same scope id.
    pub async fn run(&mut self, exchange: Exchange) -> PipelineOutcome {
        let scope = self
            .baked_scope
            .unwrap_or_else(|| JoinScope::new(self.scope_seq.fetch_add(1, Ordering::Relaxed)));
        self.run_in(exchange, scope).await
    }

    /// Run the block with a caller-chosen scope id.
    ///
    /// Explicit override seam: the installed [`BlockSession`] carries exactly
    /// the id passed here, so a joined step comparing that id matches. The
    /// production route is the compiler bake (`Self::with_baked_scope`); this
    /// remains for callers that must force a known id.
    pub async fn run_with_scope(
        &mut self,
        exchange: Exchange,
        scope: JoinScope,
    ) -> PipelineOutcome {
        self.run_in(exchange, scope).await
    }

    /// One block execution: admission, body race, finalization.
    async fn run_in(&mut self, exchange: Exchange, scope: JoinScope) -> PipelineOutcome {
        // Block deadline at BLOCK ENTRY as an absolute instant (frozen spec
        // "Block timeout": deadlines are compared, never polled).
        let entry = tokio::time::Instant::now();
        let block_abs = entry + self.block_timeout;
        let datasource = self.datasource.clone();

        // Pipeline cancellation surface (ADR-0043): the executor scopes
        // CANCEL_TOKEN around run_steps; absent means "never cancelled",
        // exactly like run_steps' own between-steps check.
        let route_cancel = CANCEL_TOKEN.try_with(CancellationToken::clone).ok();
        // Per-dispatch trigger (enqueue-only dispatch marker, scoped per
        // pipeline call): absent means "not a marked dispatch".
        let dispatch_cancel = DISPATCH_CANCEL.try_with(|t| t.clone()).ok().flatten();
        let surface = CancelSurface {
            route: route_cancel,
            dispatch: dispatch_cancel,
        };

        // Admission: checkout + hygiene race `min(block_abs, acquire_abs)`
        // INSIDE the manager's open (604c admission; `PoolExhausted` vs
        // `Timeout` primary mapping happens in camel-sql's open). This
        // segment bounds the await at block_abs: the open arm is polled
        // FIRST, so a resolved open is authoritative — its internal race
        // already compares block_abs/acquire_abs as absolute instants
        // (`PoolExhausted` iff `acquire_abs < block_abs`, frozen spec "Block
        // timeout", never decided by polling order). The timer arm resolves
        // only a STILL-PENDING open (tie included → `Timeout`), expiry drops
        // the open future, so a checked-out connection detaches via the
        // guard (R0). Any open error maps onto the exchange failure and the
        // (partially opened) session is simply discarded.
        //
        // rc-9awnc: the port's `open_session()` carries no block instant, so
        // a manager that arms a stand-in internal block instant cannot decide
        // the both-elapsed tie itself. When a `PoolExhausted` resolves with
        // the REAL block deadline also spent (now >= block_abs), the segment
        // adjudicates by absolute instants — `acquire_abs = open_start +
        // acquire_deadline()`; `block_abs <= acquire_abs` (tie included) →
        // `Timeout` measured from entry, acquire strictly first → the
        // `PoolExhausted` passes through. Soundness: the stand-in instant
        // never elapses first, so `PoolExhausted` always implies the real
        // acquire arm elapsed. A `PoolExhausted` while `now < block_abs` is a
        // genuine acquire expiry and passes through unchanged; non-deadline
        // errors (`RollbackUncertain`, …) are never re-adjudicated.
        let open_start = tokio::time::Instant::now();
        let session: Arc<dyn TransactionSession> = tokio::select! {
            biased;
            opened = self.manager.open_session() => match opened {
                Ok(session) => session,
                Err(e @ TransactionError::PoolExhausted { .. })
                    if tokio::time::Instant::now() >= block_abs =>
                {
                    let acquire_abs = open_start + self.manager.acquire_deadline();
                    if block_abs <= acquire_abs {
                        return PipelineOutcome::Failed(CamelError::from(timeout_error(
                            &datasource,
                            entry,
                        )));
                    }
                    return PipelineOutcome::Failed(CamelError::from(e));
                }
                Err(e) => return PipelineOutcome::Failed(CamelError::from(e)),
            },
            _ = tokio::time::sleep_until(block_abs) => {
                return PipelineOutcome::Failed(CamelError::from(timeout_error(&datasource, entry)));
            }
        };

        // Install BLOCK_SESSION for the body task: datasource, this run's
        // scope id, and the block's own session allocation.
        let block_session =
            BlockSession::new(self.datasource.as_str(), scope, Arc::clone(&session));

        // Body race (604c §A): `biased select { sleep_until(block_deadline),
        // cancellation, body }` IN THAT ORDER — tie → deadline wins →
        // Timeout. Cancellation is the `CancelSurface`: the per-start
        // CANCEL_TOKEN joined by the per-dispatch DISPATCH_CANCEL trigger.
        let body_end = tokio::select! {
            biased;
            _ = tokio::time::sleep_until(block_abs) => BodyEnd::Deadline,
            _ = surface.cancelled() => BodyEnd::Cancelled,
            outcome = block_session.enter(self.body.run(exchange)) => match outcome {
                PipelineOutcome::Failed(e) => BodyEnd::Err(e),
                // Boxed: PipelineOutcome dwarfs the other variants and the
                // deadline/cancelled arms would carry the padding.
                outcome @ (PipelineOutcome::Completed(_) | PipelineOutcome::Stopped(_)) => {
                    BodyEnd::Ok(Box::new(outcome))
                }
            },
        };

        self.finalize(session, body_end, &surface, entry, block_abs)
            .await
    }

    /// 604d finalization pseudocode, line for line.
    ///
    /// The segment decides commit-vs-rollback ONLY; the session's total
    /// `rollback()` selects the lifecycle action from its private `TxPhase`.
    /// A cleanup result never replaces an existing primary error.
    async fn finalize(
        &self,
        s: Arc<dyn TransactionSession>,
        body_end: BodyEnd,
        surface: &CancelSurface,
        entry: tokio::time::Instant,
        block_abs: tokio::time::Instant,
    ) -> PipelineOutcome {
        let datasource = self.datasource.clone();

        // primary = match body_end {                    // precedence lives here, unchanged
        let (mut primary, ok_outcome): (Option<CamelError>, Option<Box<PipelineOutcome>>) =
            match body_end {
                BodyEnd::Deadline => (Some(timeout_error(&datasource, entry).into()), None),
                BodyEnd::Err(e) => (Some(e), None),
                // The frozen TransactionError family has no cancellation variant;
                // the pipeline convention (run_steps) is ConsumerStopping.
                BodyEnd::Cancelled => (Some(CamelError::ConsumerStopping), None),
                BodyEnd::Ok(_) if s.is_rollback_only() => (
                    Some(
                        TransactionError::AbortedByHandledError {
                            datasource: datasource.clone(),
                        }
                        .into(),
                    ),
                    None,
                ),
                BodyEnd::Ok(outcome) => (None, Some(outcome)),
            };

        // if primary.is_none() && s.state() == Active {  // R7 gate
        if primary.is_none() && s.state() == TransactionState::Active {
            // The gate reads the observable state (lossy Fresh is fine: any
            // non-Active state falls through to the total rollback).
            let now = tokio::time::Instant::now();
            // if CANCEL.is_cancelled() || now >= block_deadline {  // R6 cutoff
            if surface.is_cancelled() || now >= block_abs {
                // primary = Some(if now >= block_deadline { Timeout } else { Cancelled })
                primary = Some(if now >= block_abs {
                    timeout_error(&datasource, entry).into()
                } else {
                    CamelError::ConsumerStopping
                });
            } else {
                // else { return map_commit(s.commit().await, body_end) }  // R7, no re-consult
                return map_commit(s.commit().await, ok_outcome, &datasource);
            }
        }

        // let r = s.rollback().await;      // R1–R6: session selects by TxPhase
        let r = s.rollback().await;
        // match (primary, r) { ... }
        match (primary, r) {
            // (None, Ok(_))  => body_end_ok_unchanged — R2 clean; Stop
            // propagates per ADR-0025 (a Stop never becomes a rollback report).
            // Unreachable-by-construction: primary None implies the body
            // ended Ok, so the outcome is always present — an `expect` keeps
            // the invariant loud where a silent fallback would have to name a
            // typed error that is a misnomer here (nothing was committed and
            // the rollback was acknowledged).
            (None, Ok(_)) => {
                *ok_outcome.expect("primary None implies the body ended Ok") // allow-unwrap: unreachable invariant; loud panic beats a silent misnamed fallback
            }
            // (None, Err(u)) => Err(u) — e.g. step-local drop left BeginPending
            (None, Err(u)) => PipelineOutcome::Failed(CamelError::from(u)),
            // (Some(p), Ok(_)) => Err(p)
            (Some(p), Ok(_)) => PipelineOutcome::Failed(p),
            // (Some(p), Err(u)) => Err(p).with_cleanup(u) — the typed carry is
            // the outcome; the warn below is observability only.
            (Some(p), Err(u)) => {
                tracing::warn!(
                    datasource = %datasource,
                    cleanup = %u,
                    primary = %p,
                    "transacted block cleanup was not acknowledged; the primary error stands"
                );
                PipelineOutcome::Failed(p.with_cleanup(u, TransactionOutcome::Detached))
            }
        }
    }
}

impl OutcomePipeline for TransactedSegment {
    fn clone_box(&self) -> Box<dyn OutcomePipeline> {
        Box::new(self.clone())
    }

    fn run<'a>(
        &'a mut self,
        exchange: Exchange,
    ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
        // Qualified call: inherent methods shadow trait methods, but the
        // names collide here — select the inherent `run` explicitly.
        Box::pin(TransactedSegment::run(self, exchange))
    }
}

/// The body-race resolution: `BodyEnd ∈ {Ok(Continue), Ok(Stopped), Err(e),
/// Deadline, Cancelled}` (604c §A). `Ok` carries the success outcome —
/// `Completed` or a clean `Stopped`, both preserved unchanged.
enum BodyEnd {
    /// The body returned a success outcome (`Completed` or `Stopped`).
    /// Boxed: `PipelineOutcome` dwarfs the other variants.
    Ok(Box<PipelineOutcome>),
    /// The body failed with an unhandled error.
    Err(CamelError),
    /// The block deadline elapsed first (tie included).
    Deadline,
    /// The pipeline cancellation token fired first.
    Cancelled,
}

/// `Timeout { datasource, elapsed }` measured from BLOCK ENTRY (frozen spec
/// "Block timeout": the typed error names the datasource and elapsed time).
fn timeout_error(datasource: &str, entry: tokio::time::Instant) -> TransactionError {
    TransactionError::Timeout {
        datasource: datasource.to_owned(),
        elapsed_ms: u64::try_from(entry.elapsed().as_millis()).unwrap_or(u64::MAX),
    }
}

/// The block's cancellation surface: the per-start `CANCEL_TOKEN`
/// (ADR-0043) joined by the per-dispatch `DISPATCH_CANCEL` trigger. Either
/// token firing resolves the body race as [`BodyEnd::Cancelled`] and fails
/// the R6 commit cutoff; an absent token never cancels (direct calls and
/// unscooped tests observe no cancellation).
struct CancelSurface {
    /// The per-start route-stop token the executor scopes around the run.
    route: Option<CancellationToken>,
    /// The per-dispatch trigger token (enqueue-only dispatch marker).
    dispatch: Option<CancellationToken>,
}

impl CancelSurface {
    /// Both tokens polled for the flag at the R6 cutoff.
    fn is_cancelled(&self) -> bool {
        self.route
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
            || self
                .dispatch
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
    }

    /// The race branch for cancellation: resolves when either token fires,
    /// or stays pending forever when both are absent.
    async fn cancelled(&self) {
        match (self.route.as_ref(), self.dispatch.as_ref()) {
            (Some(route), None) => route.cancelled().await,
            (None, Some(dispatch)) => dispatch.cancelled().await,
            (Some(route), Some(dispatch)) => {
                tokio::select! {
                    _ = route.cancelled() => {}
                    _ = dispatch.cancelled() => {}
                }
            }
            (None, None) => std::future::pending::<()>().await,
        }
    }
}

/// map_commit: commit Ok + body Ok/Stopped → the block's success outcome
/// (Stopped propagates unchanged per ADR-0025); commit Err(e) → Err(e) — a
/// cleanup result never replaces a primary, and the session already folded
/// its cleanup into the returned error (the port has no separate cleanup
/// channel for commit).
fn map_commit(
    commit: Result<TransactionOutcome, TransactionError>,
    body_outcome: Option<Box<PipelineOutcome>>,
    datasource: &str,
) -> PipelineOutcome {
    match commit {
        Ok(TransactionOutcome::Committed) => {
            body_outcome.map(|boxed| *boxed).unwrap_or_else(|| {
                // log-policy: system-broken
                tracing::error!(
                    datasource,
                    "commit acknowledged but the body outcome was lost; reporting CommitUncertain"
                );
                PipelineOutcome::Failed(CamelError::Transaction(
                    TransactionError::CommitUncertain {
                        datasource: datasource.to_owned(),
                    },
                ))
            })
        }
        Ok(outcome) => {
            // log-policy: system-broken
            tracing::error!(
                datasource,
                ?outcome,
                "commit resolved to a non-Committed outcome; reporting CommitUncertain"
            );
            PipelineOutcome::Failed(CamelError::Transaction(TransactionError::CommitUncertain {
                datasource: datasource.to_owned(),
            }))
        }
        Err(e) => PipelineOutcome::Failed(CamelError::from(e)),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    use std::task::Poll;
    use std::time::Duration;

    use camel_api::Message;
    use camel_api::branch_concurrency::{self, BranchConcurrency};
    use camel_api::transaction::join::current_block_session;
    use camel_processor::MulticastSegment;
    use tokio::sync::watch;

    use super::*;

    const DS: &str = "pg";

    // ── Fake session ────────────────────────────────────────────────────

    /// Scripted [`TransactionSession`]: the segment's fixture. `state` is
    /// whatever the test wants the lossy projection to report; the
    /// `rollback()`/`commit()` scripts stand in for the session's private
    /// `TxPhase` machinery (implemented for real by `SqlTxSession`).
    struct FakeSession {
        commit_result: Result<TransactionOutcome, TransactionError>,
        rollback_result: Result<TransactionOutcome, TransactionError>,
        state: TransactionState,
        rollback_only: AtomicBool,
        calls: Mutex<Vec<&'static str>>,
        /// When set, `commit()` stays pending until the token fires: the
        /// cancellation-mid-commit seam for the frozen post-cutoff fixtures.
        commit_gate: Option<CancellationToken>,
    }

    impl FakeSession {
        fn new(
            state: TransactionState,
            commit: Result<TransactionOutcome, TransactionError>,
            rollback: Result<TransactionOutcome, TransactionError>,
        ) -> Arc<Self> {
            Arc::new(Self {
                commit_result: commit,
                rollback_result: rollback,
                state,
                rollback_only: AtomicBool::new(false),
                calls: Mutex::new(Vec::new()),
                commit_gate: None,
            })
        }

        /// A session whose `commit()` stays pending until `gate` fires: the
        /// cancellation-mid-commit seam for the frozen post-cutoff fixtures.
        /// The commit resolves with `commit` after the gate; the rollback
        /// script MUST never be reached (R7 never consults cancellation).
        fn gated(
            commit: Result<TransactionOutcome, TransactionError>,
            gate: CancellationToken,
        ) -> Arc<Self> {
            Arc::new(Self {
                commit_result: commit,
                rollback_result: Ok(TransactionOutcome::RolledBack),
                state: TransactionState::Active,
                rollback_only: AtomicBool::new(false),
                calls: Mutex::new(Vec::new()),
                commit_gate: Some(gate),
            })
        }

        fn with_flag(self: Arc<Self>) -> Arc<Self> {
            self.rollback_only.store(true, Ordering::Relaxed);
            self
        }

        fn record(&self, call: &'static str) {
            self.calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(call);
        }

        fn calls(&self) -> Vec<&'static str> {
            self.calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }
    }

    impl TransactionSession for FakeSession {
        fn datasource(&self) -> &str {
            DS
        }

        fn state(&self) -> TransactionState {
            self.state
        }

        fn begin(&self) -> camel_api::transaction::BeginFuture<'_> {
            Box::pin(std::future::ready(Ok(())))
        }

        fn set_rollback_only(&self) {
            self.rollback_only.store(true, Ordering::Relaxed);
        }

        fn is_rollback_only(&self) -> bool {
            self.rollback_only.load(Ordering::Relaxed)
        }

        fn commit(&self) -> camel_api::transaction::FinalizeFuture<'_> {
            self.record("commit");
            let result = self.commit_result.clone();
            match self.commit_gate.clone() {
                // Cancellation-mid-commit seam: hold the COMMIT until the
                // token fires, then resolve per the script (R7 never
                // re-consults the token).
                Some(gate) => Box::pin(async move {
                    gate.cancelled().await;
                    result
                }),
                None => Box::pin(std::future::ready(result)),
            }
        }

        fn rollback(&self) -> camel_api::transaction::FinalizeFuture<'_> {
            self.record("rollback");
            Box::pin(std::future::ready(self.rollback_result.clone()))
        }
    }

    // ── Fake manager (the open seam) ────────────────────────────────────

    /// Scripted [`TransactionManager`]: what `open_session()` resolves to.
    enum OpenScript {
        /// Hand back an already-built session Arc.
        Session(Arc<dyn TransactionSession>),
        /// The hook itself fails (PoolExhausted / Timeout / … from the
        /// camel-sql admission race). Mapped onto the exchange failure.
        Fail(TransactionError),
        /// Checkout never completes: only the segment's block-abs bound
        /// resolves it.
        Pending,
        /// The hook stays pending on its FIRST poll and fails with the
        /// scripted error from every later poll: at the block-deadline poll
        /// the open future is READY at the same instant the timer fires, so
        /// the race must decide by the open's own instant comparison, not by
        /// polling order.
        FailAfterFirstPoll(TransactionError),
    }

    struct FakeManager {
        script: OpenScript,
        /// What `acquire_deadline()` reports: the segment re-derives the
        /// absolute acquire instant from it when adjudicating a both-elapsed
        /// `PoolExhausted` (rc-9awnc). Mirrors the production manager, whose
        /// internal block instant is a stand-in (`NO_BLOCK_DEADLINE`).
        acquire_deadline: Duration,
    }

    impl FakeManager {
        /// A manager with the production-default 5 s acquire bound.
        fn script(script: OpenScript) -> Self {
            Self {
                script,
                acquire_deadline: Duration::from_secs(5),
            }
        }

        /// Override the reported acquire bound: the absolute-instant
        /// adjudication compares it against the real block deadline.
        fn with_acquire_deadline(mut self, acquire_deadline: Duration) -> Self {
            self.acquire_deadline = acquire_deadline;
            self
        }
    }

    impl TransactionManager for FakeManager {
        fn datasource(&self) -> &str {
            DS
        }

        fn acquire_deadline(&self) -> Duration {
            self.acquire_deadline
        }

        fn open_session(&self) -> camel_api::transaction::OpenSessionFuture<'_> {
            match &self.script {
                OpenScript::Session(session) => {
                    let session = Arc::clone(session);
                    Box::pin(std::future::ready(Ok(session)))
                }
                OpenScript::Fail(e) => {
                    let e = e.clone();
                    Box::pin(std::future::ready(Err(e)))
                }
                OpenScript::Pending => Box::pin(std::future::pending()),
                OpenScript::FailAfterFirstPoll(e) => {
                    let e = e.clone();
                    // Per-call flag: poll #1 pends (the hook is in flight),
                    // every later poll fails — at the block-deadline wake the
                    // open future is READY at the same poll the timer fires.
                    let mut polled = false;
                    Box::pin(std::future::poll_fn(move |_cx| {
                        if polled {
                            Poll::Ready(Err(e.clone()))
                        } else {
                            polled = true;
                            Poll::Pending
                        }
                    }))
                }
            }
        }
    }

    // ── Scripted body ───────────────────────────────────────────────────

    /// What the body pipeline does. An [`OutcomePipeline`] so it fits
    /// [`OutcomeSegment`] exactly like a compiled step chain.
    #[derive(Clone)]
    enum BodyScript {
        /// Complete with `Completed(exchange carrying `text`)`.
        Complete(&'static str),
        /// Complete with `Stopped(exchange carrying `text`)`.
        Stop(&'static str),
        /// Fail with `ProcessorError("body failed")`.
        Fail,
        /// Never resolve — only the deadline branch can win.
        Hang,
        /// Cancel the pipeline token as the body's last act, then complete:
        /// the R6 cutoff sees the flag set after the body race resolved Ok.
        CancelThenComplete(&'static str, CancellationToken),
        /// Read the installed BLOCK_SESSION, record `(datasource, scope)` in
        /// `seen`, prove the session pointer identity, then complete.
        Observe {
            expected_session: Arc<dyn TransactionSession>,
            seen: Arc<Mutex<Option<(String, u64)>>>,
        },
    }

    impl OutcomePipeline for BodyScript {
        fn clone_box(&self) -> Box<dyn OutcomePipeline> {
            Box::new(self.clone())
        }

        fn run<'a>(
            &'a mut self,
            _exchange: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            let script = self.clone();
            Box::pin(async move {
                match script {
                    BodyScript::Complete(text) => {
                        PipelineOutcome::Completed(Exchange::new(Message::new(text)))
                    }
                    BodyScript::Stop(text) => {
                        PipelineOutcome::Stopped(Exchange::new(Message::new(text)))
                    }
                    BodyScript::Fail => PipelineOutcome::Failed(CamelError::ProcessorError(
                        "body failed".to_owned(),
                    )),
                    BodyScript::Hang => std::future::pending::<PipelineOutcome>().await,
                    BodyScript::CancelThenComplete(text, token) => {
                        token.cancel();
                        PipelineOutcome::Completed(Exchange::new(Message::new(text)))
                    }
                    BodyScript::Observe {
                        expected_session,
                        seen,
                    } => {
                        let running = current_block_session()
                            .expect("the body task must see BLOCK_SESSION installed");
                        assert_eq!(
                            running.datasource(),
                            DS,
                            "the binding names the block datasource"
                        );
                        assert!(
                            Arc::ptr_eq(&running.session(), &expected_session),
                            "the body must see the block's own session allocation"
                        );
                        *seen
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) =
                            Some((running.datasource().to_owned(), running.scope().get()));
                        PipelineOutcome::Completed(Exchange::new(Message::new("observed")))
                    }
                }
            })
        }
    }

    // ── Harness ─────────────────────────────────────────────────────────

    fn segment(
        manager: FakeManager,
        body: BodyScript,
        block_timeout: Duration,
    ) -> TransactedSegment {
        TransactedSegment::new(DS, Arc::new(manager), OutcomeSegment::new(Box::new(body)))
            .with_block_timeout(block_timeout)
    }

    fn session_manager(session: Arc<FakeSession>) -> FakeManager {
        FakeManager::script(OpenScript::Session(session))
    }

    fn tx_err(e: &CamelError) -> &TransactionError {
        match e.primary() {
            CamelError::Transaction(tx) => tx,
            other => panic!("expected a Transaction error, got {other:?}"),
        }
    }

    fn rollback_uncertain() -> TransactionError {
        TransactionError::RollbackUncertain {
            datasource: DS.to_owned(),
        }
    }

    fn failed(outcome: PipelineOutcome) -> CamelError {
        let PipelineOutcome::Failed(e) = outcome else {
            panic!("expected Failed, got {outcome:?}");
        };
        e
    }

    fn expect_timeout(e: &CamelError, min_elapsed_ms: u64) {
        match tx_err(e) {
            TransactionError::Timeout {
                datasource,
                elapsed_ms,
            } => {
                assert_eq!(datasource, DS);
                assert!(
                    *elapsed_ms >= min_elapsed_ms,
                    "Timeout.elapsed_ms must measure from block entry: {elapsed_ms}"
                );
            }
            other => panic!("expected Timeout, got {other:?}"),
        }
    }

    fn expect_processor(e: &CamelError) {
        match e.primary() {
            CamelError::ProcessorError(message) => {
                assert_eq!(message, "body failed", "the body error must stay primary");
            }
            other => panic!("expected ProcessorError, got {other:?}"),
        }
    }

    fn assert_cleanup(e: &CamelError, expected: &TransactionError) {
        assert_eq!(
            e.cleanup(),
            Some((expected, TransactionOutcome::Detached)),
            "the (Some(p), Err(u)) row must carry the cleanup pair"
        );
    }

    fn assert_no_cleanup(e: &CamelError) {
        assert!(
            e.cleanup().is_none(),
            "a bare primary must not carry cleanup context: {e:?}"
        );
    }

    fn assert_failed_timeout(outcome: PipelineOutcome, min_elapsed_ms: u64) {
        let e = failed(outcome);
        expect_timeout(&e, min_elapsed_ms);
        assert_no_cleanup(&e);
    }

    fn assert_failed_tx(outcome: PipelineOutcome, expected: &TransactionError) {
        let e = failed(outcome);
        assert_eq!(tx_err(&e), expected, "typed primary mismatch");
        assert_no_cleanup(&e);
    }

    fn assert_failed_processor(outcome: PipelineOutcome) {
        let e = failed(outcome);
        expect_processor(&e);
        assert_no_cleanup(&e);
    }

    fn assert_completed_text(outcome: PipelineOutcome, text: &str) {
        let PipelineOutcome::Completed(ex) = outcome else {
            panic!("expected Completed, got {outcome:?}");
        };
        assert_eq!(ex.input.body.as_text(), Some(text));
    }

    fn assert_stopped_text(outcome: PipelineOutcome, text: &str) {
        let PipelineOutcome::Stopped(ex) = outcome else {
            panic!("expected Stopped, got {outcome:?}");
        };
        assert_eq!(ex.input.body.as_text(), Some(text));
    }

    fn committed() -> Result<TransactionOutcome, TransactionError> {
        Ok(TransactionOutcome::Committed)
    }

    fn rolled_back() -> Result<TransactionOutcome, TransactionError> {
        Ok(TransactionOutcome::RolledBack)
    }

    fn uncertain() -> Result<TransactionOutcome, TransactionError> {
        Err(rollback_uncertain())
    }

    /// Assert target for the R7 loop in `transacted_r7_commits_active_body`.
    enum Assert {
        Completed,
        Stopped,
    }

    // ── THE fixture: fresh-rollback precedence table ────────────────────

    /// The 604d `(primary, r)` outcome table over fresh/lossy sessions:
    /// Deadline, Err, and Ok bodies crossed with acknowledged and
    /// unacknowledged `rollback()`, INCLUDING the no-primary row (body Ok +
    /// a step-local drop leaving `BeginPending`, reported as the lossy
    /// `Fresh` state with the flag clear + `rollback()` →
    /// `Err(RollbackUncertain)` ⇒ the reported outcome is
    /// `Err(RollbackUncertain)`).
    #[tokio::test]
    async fn transacted_fresh_rollback_precedence() {
        // (Some(p), Ok(_)) — R5: Deadline primary, cleanup acknowledged.
        let session = FakeSession::new(TransactionState::Fresh, committed(), rolled_back());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Hang,
            Duration::from_millis(30),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_failed_timeout(outcome, 30);
        assert_eq!(
            session.calls(),
            vec!["rollback"],
            "commit is never consulted on a Deadline body"
        );

        // (Some(p), Err(u)) — R5: Deadline primary, cleanup NOT substituted.
        let session = FakeSession::new(TransactionState::Fresh, committed(), uncertain());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Hang,
            Duration::from_millis(30),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        let e = failed(outcome);
        expect_timeout(&e, 30);
        assert_cleanup(&e, &rollback_uncertain());
        assert_eq!(session.calls(), vec!["rollback"]);

        // (Some(p), Ok(_)) — body Err is primary, cleanup acknowledged.
        let session = FakeSession::new(TransactionState::Active, committed(), rolled_back());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Fail,
            Duration::from_secs(1),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_failed_processor(outcome);
        assert_eq!(
            session.calls(),
            vec!["rollback"],
            "commit is never consulted on an Err body"
        );

        // (Some(p), Err(u)) — body Err primary, cleanup carried in the outcome.
        let session = FakeSession::new(TransactionState::Active, committed(), uncertain());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Fail,
            Duration::from_secs(1),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        let e = failed(outcome);
        expect_processor(&e);
        assert_cleanup(&e, &rollback_uncertain());
        assert_eq!(session.calls(), vec!["rollback"]);

        // (None, Err(u)) — THE no-primary row: body Ok, flag clear, state()
        // Fresh (lossy BeginPending — the R7 gate correctly does not infer
        // begin-ness from state()), cleanup unacknowledged ⇒ the cleanup
        // result IS the outcome: Err(RollbackUncertain).
        let session = FakeSession::new(TransactionState::Fresh, committed(), uncertain());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Complete("ok"),
            Duration::from_secs(1),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_failed_tx(
            outcome,
            &TransactionError::RollbackUncertain {
                datasource: DS.to_owned(),
            },
        );
        assert_eq!(
            session.calls(),
            vec!["rollback"],
            "Fresh is not Active: the R7 gate must not reach commit"
        );

        // (None, Ok(_)) — R2 clean: BEGIN never sent, body Ok unchanged.
        let session = FakeSession::new(TransactionState::Fresh, committed(), rolled_back());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Complete("ok"),
            Duration::from_secs(1),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_completed_text(outcome, "ok");
        assert_eq!(session.calls(), vec!["rollback"]);

        // (None, Ok(_)) — R2 clean Stop propagates per ADR-0025: a Stop must
        // NOT become a rollback report (the outcome stays Stopped; the
        // rollback itself is still the session's R2 no-SQL answer).
        let session = FakeSession::new(TransactionState::Fresh, committed(), rolled_back());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Stop("halted"),
            Duration::from_secs(1),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_stopped_text(outcome, "halted");
        assert_eq!(session.calls(), vec!["rollback"]);
    }

    // ── Table pins ──────────────────────────────────────────────────────

    /// Loss guard for the 604d `(primary, r)` table: EVERY rollback row
    /// reports its cleanup — the typed carry on a primary, or the cleanup
    /// error itself when there is none — and never silently drops the
    /// finalization result. Covers the two `Err(u)` shapes that do not come
    /// from `BodyEnd` alone (the flag-only row and the post-body R6 cutoff)
    /// and the `Ok(_)` cleanup rows, which must stay bare.
    #[tokio::test]
    async fn every_precedence_cell_keeps_or_carries_its_cleanup() {
        // (Some(Timeout deadline), Err(u)) — the deadline primary rides with
        // the unacknowledged rollback.
        let session = FakeSession::new(TransactionState::Active, committed(), uncertain());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Hang,
            Duration::from_millis(30),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        let e = failed(outcome);
        expect_timeout(&e, 30);
        assert_cleanup(&e, &rollback_uncertain());
        assert_eq!(session.calls(), vec!["rollback"]);

        // (Some(ProcessorError), Err(u)) — the body error stays primary.
        let session = FakeSession::new(TransactionState::Active, committed(), uncertain());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Fail,
            Duration::from_secs(1),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        let e = failed(outcome);
        expect_processor(&e);
        assert_cleanup(&e, &rollback_uncertain());
        assert_eq!(session.calls(), vec!["rollback"]);

        // (Some(ConsumerStopping), Err(u)) — pre-cancelled body race: the
        // cancellation primary carries the uncertainty.
        let session = FakeSession::new(TransactionState::Active, committed(), uncertain());
        let token = CancellationToken::new();
        token.cancel(); // pre-cancelled: the race branch is ready on first poll
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Hang,
            Duration::from_secs(1),
        );
        let outcome = CANCEL_TOKEN
            .scope(token, async move {
                seg.run(Exchange::new(Message::new("m"))).await
            })
            .await;
        let e = failed(outcome);
        assert!(
            matches!(e.primary(), CamelError::ConsumerStopping),
            "the pre-cancelled body race must report ConsumerStopping, got {e:?}"
        );
        assert_cleanup(&e, &rollback_uncertain());
        assert_eq!(session.calls(), vec!["rollback"]);

        // (Some(AbortedByHandledError), Err(u)) — the flag-only row: body Ok
        // with rollback_only set.
        let session =
            FakeSession::new(TransactionState::Active, committed(), uncertain()).with_flag();
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Complete("ok"),
            Duration::from_secs(1),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        let e = failed(outcome);
        assert_eq!(
            tx_err(&e),
            &TransactionError::AbortedByHandledError {
                datasource: DS.to_owned(),
            }
        );
        assert_cleanup(&e, &rollback_uncertain());
        assert_eq!(session.calls(), vec!["rollback"]);

        // (Some(ConsumerStopping), Err(u)) — R6 cutoff after the body race
        // resolved Ok. FRESH token: cell 3's token is already cancelled and
        // would resolve the body race instead of the post-body cutoff.
        let session = FakeSession::new(TransactionState::Active, committed(), uncertain());
        let token = CancellationToken::new();
        assert!(
            !token.is_cancelled(),
            "the R6 cutoff cell needs a clean token"
        );
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::CancelThenComplete("ok", token.clone()),
            Duration::from_secs(1),
        );
        let outcome = CANCEL_TOKEN
            .scope(token, async move {
                seg.run(Exchange::new(Message::new("m"))).await
            })
            .await;
        let e = failed(outcome);
        assert!(
            matches!(e.primary(), CamelError::ConsumerStopping),
            "the R6 cutoff must report ConsumerStopping, got {e:?}"
        );
        assert_cleanup(&e, &rollback_uncertain());
        assert_eq!(session.calls(), vec!["rollback"]);

        // (None, Err(u)) — no primary: the cleanup error IS the outcome.
        let session = FakeSession::new(TransactionState::Fresh, committed(), uncertain());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Complete("ok"),
            Duration::from_secs(1),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        let e = failed(outcome);
        assert_eq!(tx_err(&e), &rollback_uncertain());
        assert_no_cleanup(&e);
        assert_eq!(session.calls(), vec!["rollback"]);

        // (Some(ProcessorError), Ok(_)) — acknowledged cleanup: bare primary.
        let session = FakeSession::new(TransactionState::Active, committed(), rolled_back());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Fail,
            Duration::from_secs(1),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        let e = failed(outcome);
        expect_processor(&e);
        assert_no_cleanup(&e);
        assert_eq!(session.calls(), vec!["rollback"]);

        // (Some(Timeout deadline), Ok(_)) — acknowledged cleanup: bare primary.
        let session = FakeSession::new(TransactionState::Active, committed(), rolled_back());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Hang,
            Duration::from_millis(30),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        let e = failed(outcome);
        expect_timeout(&e, 30);
        assert_no_cleanup(&e);
        assert_eq!(session.calls(), vec!["rollback"]);

        // (None, Ok(_)) — R2 clean: the body outcome is unchanged.
        let session = FakeSession::new(TransactionState::Fresh, committed(), rolled_back());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Complete("ok"),
            Duration::from_secs(1),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_completed_text(outcome, "ok");
        assert_eq!(session.calls(), vec!["rollback"]);
    }

    /// R7 commit path: body Ok, state Active, flag clear, cutoff passed ⇒
    /// commit called once, rollback never, the body outcome unchanged; a
    /// clean Stopped propagates as Stopped (ADR-0025).
    #[tokio::test]
    async fn transacted_r7_commits_active_body() {
        for (body, text, expect) in [
            (BodyScript::Complete("ok"), "ok", Assert::Completed),
            (BodyScript::Stop("halted"), "halted", Assert::Stopped),
        ] {
            let session = FakeSession::new(TransactionState::Active, committed(), rolled_back());
            let mut seg = segment(
                session_manager(session.clone()),
                body,
                Duration::from_secs(1),
            );
            let outcome = seg.run(Exchange::new(Message::new("m"))).await;
            match expect {
                Assert::Completed => assert_completed_text(outcome, text),
                Assert::Stopped => assert_stopped_text(outcome, text),
            }
            assert_eq!(
                session.calls(),
                vec!["commit"],
                "R7: exactly one COMMIT, no rollback"
            );
        }
    }

    /// R6 cutoff FAIL: the flag is set between the body race resolving Ok and
    /// the finalization handoff ⇒ rollback runs, commit is NEVER consulted,
    /// and the primary is the cancellation error (deadline not elapsed).
    #[tokio::test]
    async fn transacted_r6_cutoff_cancels_before_commit() {
        let session = FakeSession::new(TransactionState::Active, committed(), rolled_back());
        // One token, two handles: the executor-scooped task-local the segment
        // reads, and the clone the body cancels as its last act.
        let token = CancellationToken::new();
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::CancelThenComplete("ok", token.clone()),
            Duration::from_secs(1),
        );
        let outcome = CANCEL_TOKEN
            .scope(token, async move {
                seg.run(Exchange::new(Message::new("m"))).await
            })
            .await;
        let PipelineOutcome::Failed(e) = outcome else {
            panic!("expected Failed, got {outcome:?}");
        };
        assert!(
            matches!(e, CamelError::ConsumerStopping),
            "R6 cutoff failure with the deadline unelapsed is the cancellation error, got {e:?}"
        );
        assert_eq!(
            session.calls(),
            vec!["rollback"],
            "R6: COMMIT is never sent after a failed cutoff"
        );
    }

    /// R4 flag-only: `rollback_only` set + body Ok ⇒ the FLAG alone triggers
    /// the rollback row with the `AbortedByHandledError` primary; commit is
    /// never consulted even though the state is Active.
    #[tokio::test]
    async fn transacted_flag_only_rolls_back_ok_body() {
        let session =
            FakeSession::new(TransactionState::Active, committed(), rolled_back()).with_flag();
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Complete("ok"),
            Duration::from_secs(1),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_failed_tx(
            outcome,
            &TransactionError::AbortedByHandledError {
                datasource: DS.to_owned(),
            },
        );
        assert_eq!(
            session.calls(),
            vec!["rollback"],
            "R4: the flag alone forbids COMMIT"
        );
    }

    /// Deadline race tie → Timeout wins: with the deadline already elapsed
    /// and the body immediately ready, the biased select order resolves
    /// Deadline first — never the body's Ok.
    #[tokio::test]
    async fn transacted_deadline_tie_selects_timeout() {
        let session = FakeSession::new(TransactionState::Active, committed(), rolled_back());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Complete("fast"),
            Duration::ZERO,
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_failed_timeout(outcome, 0);
        assert_eq!(
            session.calls(),
            vec!["rollback"],
            "commit is never consulted on a Deadline body"
        );
    }

    /// Body-race Cancelled arm: the scoped token is pre-cancelled and the
    /// deadline is far, so the biased select resolves Cancelled (never the
    /// hanging body, never the deadline). Fresh/clean session ⇒
    /// `(Some(ConsumerStopping), Ok(RolledBack))` — the primary is the
    /// cancellation error and the connection returns clean, NOT a Timeout.
    #[tokio::test]
    async fn transacted_cancelled_body_rolls_back_clean() {
        let session = FakeSession::new(TransactionState::Fresh, committed(), rolled_back());
        let token = CancellationToken::new();
        token.cancel(); // pre-cancelled: the race branch is ready on first poll
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Hang,
            Duration::from_secs(1),
        );
        let outcome = CANCEL_TOKEN
            .scope(token, async move {
                seg.run(Exchange::new(Message::new("m"))).await
            })
            .await;
        let PipelineOutcome::Failed(e) = outcome else {
            panic!("expected Failed, got {outcome:?}");
        };
        assert!(
            matches!(e, CamelError::ConsumerStopping),
            "a cancelled body race is the cancellation error, never Timeout, got {e:?}"
        );
        assert_eq!(
            session.calls(),
            vec!["rollback"],
            "cancellation rolls back through the session's clean R2 path"
        );
    }

    /// `(Some(p), Err(u))` on the body-error row: the typed carry is the
    /// outcome, so the body's `ProcessorError` stays primary while the
    /// unacknowledged rollback rides along as cleanup context — never a
    /// substitute for the primary.
    #[tokio::test]
    async fn stalled_block_reports_with_cleanup_carry() {
        let session = FakeSession::new(TransactionState::Active, committed(), uncertain());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Fail,
            Duration::from_secs(1),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert!(
            matches!(
                &outcome,
                PipelineOutcome::Failed(CamelError::WithCleanup { .. })
            ),
            "the (Some(p), Err(u)) row reports the typed carry, got {outcome:?}"
        );
        let e = failed(outcome);
        expect_processor(&e);
        assert_cleanup(&e, &rollback_uncertain());
        assert_eq!(session.calls(), vec!["rollback"]);
    }

    /// `(Some(p), Err(u))` on the deadline row: the Timeout primary is
    /// carried unchanged (`variant_name`/`classify` delegate to it) and the
    /// rollback uncertainty is additive diagnostics.
    #[tokio::test]
    async fn with_cleanup_carries_timeout_primary_and_rollback_uncertain() {
        let session = FakeSession::new(TransactionState::Active, committed(), uncertain());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Hang,
            Duration::from_millis(30),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        let e = failed(outcome);
        expect_timeout(&e, 30);
        assert_cleanup(&e, &rollback_uncertain());
        assert_eq!(e.variant_name(), "Transaction");
        assert_eq!(e.classify(), e.primary().classify());
        assert_eq!(session.calls(), vec!["rollback"]);
    }

    /// `(None, Err(u))`: with no primary to protect, the cleanup error IS the
    /// reported error — and no carry is ever constructed around it.
    #[tokio::test]
    async fn cleanup_without_primary_reports_the_error_itself() {
        let session = FakeSession::new(TransactionState::Fresh, committed(), uncertain());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Complete("ok"),
            Duration::from_secs(1),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        let e = failed(outcome);
        assert!(
            matches!(e, CamelError::Transaction(_)),
            "the no-primary row reports the cleanup error directly, got {e:?}"
        );
        assert_eq!(tx_err(&e), &rollback_uncertain());
        assert_no_cleanup(&e);
        assert_eq!(session.calls(), vec!["rollback"]);
    }

    /// Finalization uncertainty is carried in the outcome, not only logged:
    /// the assertion reads the typed carry with no tracing subscriber
    /// installed.
    #[tokio::test]
    async fn no_finalization_uncertainty_is_log_only() {
        let session = FakeSession::new(TransactionState::Active, committed(), uncertain());
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Hang,
            Duration::from_millis(30),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        let PipelineOutcome::Failed(e) = outcome else {
            panic!("expected Failed, got {outcome:?}");
        };
        assert!(
            e.cleanup().is_some(),
            "the uncertainty is carried in the outcome, not only logged: {e:?}"
        );
    }

    /// BLOCK_SESSION binding: the body task sees the block's datasource, its
    /// own session allocation, and a per-execution scope id that increments
    /// across runs of the same segment (so it can be baked into joined steps).
    #[tokio::test]
    async fn transacted_block_session_scopes_the_body() {
        let session = FakeSession::new(TransactionState::Fresh, committed(), rolled_back());
        let seen = Arc::new(Mutex::new(None));
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Observe {
                expected_session: session,
                seen: Arc::clone(&seen),
            },
            Duration::from_secs(1),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_completed_text(outcome, "observed");
        let (datasource, first_scope) = {
            let guard = seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard
                .clone()
                .expect("the body recorded the installed binding")
        };
        assert_eq!(datasource, DS);
        assert!(
            first_scope >= FALLBACK_SCOPE_BASE,
            "the unbaked fallback allocates from the disjoint high base, got {first_scope}"
        );

        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_completed_text(outcome, "observed");
        let (_, second_scope) = {
            let guard = seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.clone().expect("the second run recorded its binding")
        };
        assert_eq!(
            second_scope,
            first_scope + 1,
            "every block execution allocates a fresh scope id"
        );
    }

    /// Baked scope (sqltrans-exec 1.2): a compile-time-baked scope id
    /// survives cloning — the original and every clone install the SAME id
    /// on each run, which is the joined-sql comparison contract. The
    /// per-run `scope_seq` fallback would hand out fresh ids per execution
    /// instead.
    #[tokio::test]
    async fn baked_scope_stable_across_segment_clones() {
        let session = FakeSession::new(TransactionState::Fresh, committed(), rolled_back());
        let seen_a = Arc::new(Mutex::new(None));
        let mut original = segment(
            session_manager(session.clone()),
            BodyScript::Observe {
                expected_session: session.clone(),
                seen: Arc::clone(&seen_a),
            },
            Duration::from_secs(1),
        )
        .with_baked_scope(JoinScope::new(7));

        // The clone keeps the baked scope but observes into its own sink so
        // both runs are independently attributable.
        let seen_b = Arc::new(Mutex::new(None));
        let mut clone = {
            let mut c = original.clone();
            c.body = OutcomeSegment::new(Box::new(BodyScript::Observe {
                expected_session: session,
                seen: Arc::clone(&seen_b),
            }));
            c
        };

        let outcome = original.run(Exchange::new(Message::new("m"))).await;
        assert_completed_text(outcome, "observed");
        let outcome = clone.run(Exchange::new(Message::new("m"))).await;
        assert_completed_text(outcome, "observed");

        for (name, seen) in [("original", &seen_a), ("clone", &seen_b)] {
            let guard = seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let (datasource, scope) = guard
                .clone()
                .expect("the body recorded the installed binding");
            assert_eq!(datasource, DS);
            assert_eq!(scope, 7, "{name} must install the baked scope id 7");
        }
    }

    /// Admission: open-hook errors map onto the exchange failure unchanged
    /// (`PoolExhausted` and `Timeout` primaries are the camel-sql race's to
    /// name) and the partially opened session is simply discarded. A hook
    /// that ignores the block deadline is bounded at block_abs with tie →
    /// Timeout measured from entry.
    #[tokio::test]
    async fn transacted_open_error_maps_to_exchange_failure() {
        // PoolExhausted straight from the admission race (fixture (c) of
        // rc-9awnc: the block deadline has NOT elapsed when the open
        // resolves — a genuine acquire expiry, passed through unchanged).
        let mut seg = segment(
            FakeManager::script(OpenScript::Fail(TransactionError::PoolExhausted {
                datasource: DS.to_owned(),
                max_connections: 1,
                waited_ms: 5,
            })),
            BodyScript::Complete("ok"),
            Duration::from_secs(1),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_failed_tx(
            outcome,
            &TransactionError::PoolExhausted {
                datasource: DS.to_owned(),
                max_connections: 1,
                waited_ms: 5,
            },
        );

        // Timeout straight from the admission race — passed through, not
        // re-mapped by the segment (a non-deadline open error family member
        // is never re-adjudicated; `Timeout` from the manager is already the
        // race's own verdict).
        let mut seg = segment(
            FakeManager::script(OpenScript::Fail(TransactionError::Timeout {
                datasource: DS.to_owned(),
                elapsed_ms: 7,
            })),
            BodyScript::Complete("ok"),
            Duration::from_secs(1),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_failed_tx(
            outcome,
            &TransactionError::Timeout {
                datasource: DS.to_owned(),
                elapsed_ms: 7,
            },
        );

        // A hook that never completes is bounded by the block deadline
        // (biased tie → Timeout, elapsed measured from block entry).
        let mut seg = segment(
            FakeManager::script(OpenScript::Pending),
            BodyScript::Complete("ok"),
            Duration::from_millis(20),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_failed_timeout(outcome, 20);
    }

    /// Frozen "Block timeout" instant comparison at the segment's open race
    /// (spec: "Deadlines are compared as absolute instants — not by
    /// outer-timeout polling order"): an open that resolves AT the
    /// block-deadline poll is authoritative. rc-9awnc fixture (b): the
    /// acquire arm elapsed STRICTLY first (`acquire_abs = open_start +
    /// acquire_deadline()` < `block_abs`), so the ready `PoolExhausted`
    /// passes through even though the block timer fires at the same poll.
    /// The timer bound applies only to a still-pending open (tie →
    /// Timeout, pinned above).
    #[tokio::test]
    async fn transacted_open_race_ready_open_decides_over_elapsed_deadline() {
        // The open stays pending on its first poll, then fails with
        // PoolExhausted: at the 20 ms poll the open future and the block
        // timer are ready at once, and the absolute comparison passes the
        // error through (acquire 5 ms < block 20 ms).
        let exhausted = TransactionError::PoolExhausted {
            datasource: DS.to_owned(),
            max_connections: 1,
            waited_ms: 5,
        };
        let mut seg = segment(
            FakeManager::script(OpenScript::FailAfterFirstPoll(exhausted.clone()))
                .with_acquire_deadline(Duration::from_millis(5)),
            BodyScript::Complete("ok"),
            Duration::from_millis(20),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_failed_tx(outcome, &exhausted);
    }

    /// rc-9awnc: both-elapsed adjudication at the segment tier. The port's
    /// `open_session()` carries no block instant (the production manager arms
    /// a stand-in internal one), so a ready `PoolExhausted` that resolves
    /// with the REAL block deadline also spent is re-adjudicated by absolute
    /// instants through `acquire_deadline()`: `block_abs <= acquire_abs`
    /// (tie included) → `Timeout` from entry; acquire strictly first → the
    /// `PoolExhausted` passes through.
    #[tokio::test(start_paused = true)]
    async fn transacted_open_pool_exhausted_adjudicated_by_absolute_instants() {
        let exhausted = TransactionError::PoolExhausted {
            datasource: DS.to_owned(),
            max_connections: 1,
            waited_ms: 5,
        };

        // Fixture (a): block_abs < acquire_abs (production manager: the
        // stand-in internal block instant never elapses first), both elapsed
        // at the first poll — the ready `PoolExhausted` does NOT win; the
        // earlier block deadline reports `Timeout{elapsed from entry}`.
        let mut seg = segment(
            FakeManager::script(OpenScript::FailAfterFirstPoll(exhausted.clone())),
            BodyScript::Complete("ok"),
            Duration::from_millis(20),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_failed_timeout(outcome, 20);

        // Tie (block_abs == acquire_abs, start-paused tokio time): the
        // frozen tie resolves to `Timeout` as well.
        let mut seg = segment(
            FakeManager::script(OpenScript::FailAfterFirstPoll(exhausted.clone()))
                .with_acquire_deadline(Duration::from_millis(20)),
            BodyScript::Complete("ok"),
            Duration::from_millis(20),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_failed_timeout(outcome, 20);

        // Fixture (c): `PoolExhausted` resolves while the block deadline has
        // NOT elapsed — a genuine acquire expiry, passed through unchanged.
        let mut seg = segment(
            FakeManager::script(OpenScript::Fail(exhausted.clone())),
            BodyScript::Complete("ok"),
            Duration::from_millis(20),
        );
        let outcome = seg.run(Exchange::new(Message::new("m"))).await;
        assert_failed_tx(outcome, &exhausted);
    }

    /// Frozen fixture `transacted_cancel_after_commit_ack` (spec
    /// "Cancellation cutoff" / "cancellation after the cutoff with a
    /// deterministic ACK"), at the segment tier where CANCEL_TOKEN lives:
    /// cancellation arrives MID-COMMIT — the gated fake session resolves
    /// COMMIT only once the (scoped) token fires — and R7 never consults it
    /// again: the outcome is `Completed` and `rollback` is NEVER called.
    ///
    /// Determinism: the canceller task runs at the segment's first yield,
    /// which is the commit gate itself (open and body resolve on their first
    /// poll), so the token is still clean at the R6 cutoff and fires strictly
    /// mid-commit.
    #[tokio::test]
    async fn transacted_cancel_after_commit_ack() {
        // One token, three handles: the task-local the segment reads, the
        // commit gate, and the canceller's.
        let token = CancellationToken::new();
        let session = FakeSession::gated(Ok(TransactionOutcome::Committed), token.clone());
        tokio::spawn({
            let token = token.clone();
            async move {
                // Runs at the segment's first yield — the commit gate — so
                // cancellation lands strictly mid-commit, never at the R6
                // cutoff.
                token.cancel();
            }
        });
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Complete("ok"),
            Duration::from_secs(1),
        );
        let outcome = CANCEL_TOKEN
            .scope(token, async move {
                seg.run(Exchange::new(Message::new("m"))).await
            })
            .await;
        assert_completed_text(outcome, "ok");
        assert_eq!(
            session.calls(),
            vec!["commit"],
            "post-handoff cancellation is never consulted: no rollback call"
        );
    }

    /// Frozen fixture `transacted_cancel_after_commit_lost` (spec
    /// "Cancellation cutoff" / "cancellation after the cutoff with a lost
    /// ACK"), at the segment tier: cancellation arrives mid-commit and the
    /// COMMIT acknowledgment is lost (`CommitUncertain`) — the block fails
    /// with `CommitUncertain`, and no ROLLBACK is issued or claimed.
    #[tokio::test]
    async fn transacted_cancel_after_commit_lost() {
        let token = CancellationToken::new();
        let session = FakeSession::gated(
            Err(TransactionError::CommitUncertain {
                datasource: DS.to_owned(),
            }),
            token.clone(),
        );
        tokio::spawn({
            let token = token.clone();
            async move {
                token.cancel();
            }
        });
        let mut seg = segment(
            session_manager(session.clone()),
            BodyScript::Complete("ok"),
            Duration::from_secs(1),
        );
        let outcome = CANCEL_TOKEN
            .scope(token, async move {
                seg.run(Exchange::new(Message::new("m"))).await
            })
            .await;
        assert_failed_tx(
            outcome,
            &TransactionError::CommitUncertain {
                datasource: DS.to_owned(),
            },
        );
        assert_eq!(
            session.calls(),
            vec!["commit"],
            "a lost ACK after the cutoff is never reported as a rollback"
        );
    }

    // ── Stateful checkout: dispatch-cancel lease hygiene ────────────────

    /// Shared state of the stateful fake checkout: one outstanding lease,
    /// the body-drop flag the rollback asserts against, and the recorded
    /// finalize calls.
    struct CheckoutShared {
        state: Mutex<TransactionState>,
        /// Exactly one lease while the checkout is outstanding.
        leases: Arc<AtomicUsize>,
        /// Flipped by the body future's drop guard.
        body_dropped: Arc<AtomicBool>,
        calls: Mutex<Vec<&'static str>>,
    }

    impl CheckoutShared {
        fn record(&self, call: &'static str) {
            self.calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(call);
        }

        fn calls(&self) -> Vec<&'static str> {
            self.calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }
    }

    /// Stateful fake checkout session: begins `Active` holding the single
    /// lease. `rollback()` records the call, asserts the body future was
    /// already dropped (rollback runs strictly after the body race dropped
    /// it), lands the state in `Done`, and releases the lease; `commit()`
    /// records and MUST never be reached on a cancelled block.
    struct LeaseSession {
        shared: Arc<CheckoutShared>,
    }

    impl TransactionSession for LeaseSession {
        fn datasource(&self) -> &str {
            DS
        }

        fn state(&self) -> TransactionState {
            *self
                .shared
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        }

        fn begin(&self) -> camel_api::transaction::BeginFuture<'_> {
            Box::pin(std::future::ready(Ok(())))
        }

        fn set_rollback_only(&self) {}

        fn is_rollback_only(&self) -> bool {
            false
        }

        fn commit(&self) -> camel_api::transaction::FinalizeFuture<'_> {
            self.shared.record("commit");
            Box::pin(std::future::ready(Ok(TransactionOutcome::Committed)))
        }

        fn rollback(&self) -> camel_api::transaction::FinalizeFuture<'_> {
            assert!(
                self.shared.body_dropped.load(Ordering::SeqCst),
                "the body future must be dropped before the rollback runs"
            );
            self.shared.record("rollback");
            *self
                .shared
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = TransactionState::Done;
            self.shared.leases.fetch_sub(1, Ordering::SeqCst);
            Box::pin(std::future::ready(Ok(TransactionOutcome::RolledBack)))
        }
    }

    /// Fake manager over the same checkout state: `open_session()` checks
    /// out the connection — one outstanding lease, session starting
    /// `Active`.
    struct LeaseManager {
        shared: Arc<CheckoutShared>,
    }

    impl TransactionManager for LeaseManager {
        fn datasource(&self) -> &str {
            DS
        }

        fn acquire_deadline(&self) -> Duration {
            Duration::from_secs(5)
        }

        fn open_session(&self) -> camel_api::transaction::OpenSessionFuture<'_> {
            self.shared.leases.fetch_add(1, Ordering::SeqCst);
            let shared = Arc::clone(&self.shared);
            let session = Arc::new(LeaseSession { shared });
            Box::pin(std::future::ready(Ok(
                session as Arc<dyn TransactionSession>
            )))
        }
    }

    /// Body that signals entry over `entered`, then parks on the `release`
    /// watch until dropped; the drop guard flips `body_dropped` so the fake
    /// rollback can assert the body future died before cleanup ran.
    #[derive(Clone)]
    struct ParkedBody {
        entered: watch::Sender<bool>,
        release: watch::Receiver<bool>,
        body_dropped: Arc<AtomicBool>,
    }

    /// Drop guard marking the body future's death.
    struct BodyDropGuard(Arc<AtomicBool>);

    impl Drop for BodyDropGuard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    impl OutcomePipeline for ParkedBody {
        fn clone_box(&self) -> Box<dyn OutcomePipeline> {
            Box::new(self.clone())
        }

        fn run<'a>(
            &'a mut self,
            _exchange: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            let entered = self.entered.clone();
            let mut release = self.release.clone();
            let guard = BodyDropGuard(Arc::clone(&self.body_dropped));
            Box::pin(async move {
                let _guard = guard;
                entered.send_replace(true);
                let _ = release.changed().await;
                PipelineOutcome::Completed(Exchange::new(Message::new("released")))
            })
        }
    }

    /// Per-dispatch `DISPATCH_CANCEL` cancellation finalizes a parked
    /// transacted block without leaking the checkout: the body future is
    /// dropped (its drop guard fires) before the rollback runs, exactly one
    /// ROLLBACK is recorded, COMMIT is never consulted, the session lands
    /// in `Done`, and the single outstanding lease returns to 0.
    #[tokio::test]
    async fn cancelled_transacted_block_finalizes_without_leaking_a_session() {
        let shared = Arc::new(CheckoutShared {
            state: Mutex::new(TransactionState::Active),
            leases: Arc::new(AtomicUsize::new(0)),
            body_dropped: Arc::new(AtomicBool::new(false)),
            calls: Mutex::new(Vec::new()),
        });
        let (entered_tx, mut entered_rx) = watch::channel(false);
        let (_release_tx, release_rx) = watch::channel(false);
        let body = ParkedBody {
            entered: entered_tx,
            release: release_rx,
            body_dropped: Arc::clone(&shared.body_dropped),
        };
        let mut segment = TransactedSegment::new(
            DS,
            Arc::new(LeaseManager {
                shared: Arc::clone(&shared),
            }),
            OutcomeSegment::new(Box::new(body)),
        );
        let token = CancellationToken::new();
        let join = tokio::spawn(DISPATCH_CANCEL.scope(Some(token.clone()), async move {
            segment.run(Exchange::new(Message::new("m"))).await
        }));
        // Await body entry, bounded.
        let entry = tokio::time::timeout(
            Duration::from_secs(5),
            entered_rx.wait_for(|entered| *entered),
        )
        .await
        .expect("the body must enter and signal entry before the deadline")
        .expect("the entry signal must resolve");
        assert!(*entry, "the entry signal must read true");
        token.cancel();
        let outcome = tokio::time::timeout(Duration::from_secs(5), join)
            .await
            .expect("dispatch cancellation must finalize the block")
            .expect("the block task must not panic");
        let PipelineOutcome::Failed(e) = outcome else {
            panic!("expected Failed, got {outcome:?}");
        };
        assert!(
            matches!(e, CamelError::ConsumerStopping),
            "dispatch cancellation finalizes with the cancellation error, got {e:?}"
        );
        assert_eq!(
            shared.calls(),
            vec!["rollback"],
            "exactly one ROLLBACK and no COMMIT on a cancelled block"
        );
        assert!(
            shared.body_dropped.load(Ordering::SeqCst),
            "the body future must be dropped before the rollback (asserted inside rollback too)"
        );
        assert_eq!(
            *shared
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            TransactionState::Done,
            "the rollback lands the session in Done"
        );
        assert_eq!(
            shared.leases.load(Ordering::SeqCst),
            0,
            "the checkout lease must not leak"
        );
    }

    // ── Runtime join-safety under branch modes (host-branch-mode Task 2.5) ──

    /// Observation recorded by the branch-body probe: the visible
    /// `BLOCK_SESSION` identity (`datasource`, `scope` id) and the baked join
    /// scope currently installed for the step.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct BranchProbeRecord {
        block_session: Option<(String, u64)>,
        baked_scope: Option<JoinScope>,
    }

    /// Branch body standing in for a step inside a parallel branch: reads the
    /// two join task-locals and records what it saw, then completes the
    /// branch exchange unchanged.
    #[derive(Clone)]
    struct BranchProbe {
        seen: Arc<Mutex<Option<BranchProbeRecord>>>,
    }

    impl OutcomePipeline for BranchProbe {
        fn clone_box(&self) -> Box<dyn OutcomePipeline> {
            Box::new(self.clone())
        }

        fn run<'a>(
            &'a mut self,
            exchange: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            let seen = Arc::clone(&self.seen);
            Box::pin(async move {
                let record = BranchProbeRecord {
                    block_session: current_block_session()
                        .map(|block| (block.datasource().to_owned(), block.scope().get())),
                    baked_scope: JoinScope::current(),
                };
                *seen
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(record);
                PipelineOutcome::Completed(exchange)
            })
        }
    }

    /// Body pipeline for the branch-mode join-safety fixtures: one parallel
    /// multicast branch whose body is the [`BranchProbe`]. The EIP's
    /// `BranchSet` decides how the branch runs (cooperative poll on the
    /// calling task versus a spawned Tasks task).
    fn probe_multicast_body(seen: Arc<Mutex<Option<BranchProbeRecord>>>) -> OutcomeSegment {
        OutcomeSegment::new(Box::new(MulticastSegment {
            branches: vec![OutcomeSegment::new(Box::new(BranchProbe { seen }))],
            parallel: true,
            parallel_limit: None,
            stop_on_exception: false,
            timeout: None,
            aggregator: Arc::new(|mut outputs: Vec<Exchange>| outputs.pop().unwrap_or_default()),
        }))
    }

    /// Cooperative branches are polled on the calling task, so they inherit
    /// `BLOCK_SESSION`: the branch sees the block's datasource and scope id.
    /// A branch step with NO baked join scope consults no joinable scope
    /// (`JoinScope::current()` is `None`) and leaves the block transaction
    /// unaffected — the block completes and commits normally.
    #[tokio::test]
    async fn cooperative_branch_sees_block_session_and_join_stays_scoped() {
        let session = FakeSession::new(TransactionState::Active, committed(), rolled_back());
        let seen = Arc::new(Mutex::new(None));
        let mut seg = TransactedSegment::new(
            DS,
            Arc::new(session_manager(session.clone())),
            probe_multicast_body(Arc::clone(&seen)),
        )
        .with_block_timeout(Duration::from_secs(1))
        .with_baked_scope(JoinScope::new(41));

        let outcome = branch_concurrency::scope(
            BranchConcurrency::Cooperative,
            seg.run(Exchange::new(Message::new("m"))),
        )
        .await;

        assert_completed_text(outcome, "m");
        let record = seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .expect("the cooperative branch probe must record");
        assert_eq!(
            record.block_session,
            Some((DS.to_string(), 41)),
            "a cooperative branch polled on the calling task must see the block session and its scope"
        );
        assert_eq!(
            record.baked_scope, None,
            "a branch step with no baked join scope consults no joinable scope and never joins"
        );
        assert_eq!(
            session.calls(),
            vec!["commit"],
            "the no-scope branch must leave the block transaction unaffected (normal commit)"
        );
    }

    /// Spawned Tasks branches do not inherit task-locals: the branch body
    /// reads `current_block_session()` as `None` (the documented invisibility),
    /// while the block transaction itself still commits normally.
    #[tokio::test]
    async fn tasks_branch_block_session_invisible() {
        let session = FakeSession::new(TransactionState::Active, committed(), rolled_back());
        let seen = Arc::new(Mutex::new(None));
        let mut seg = TransactedSegment::new(
            DS,
            Arc::new(session_manager(session.clone())),
            probe_multicast_body(Arc::clone(&seen)),
        )
        .with_block_timeout(Duration::from_secs(1))
        .with_baked_scope(JoinScope::new(42));

        let outcome = branch_concurrency::scope(
            BranchConcurrency::Tasks,
            seg.run(Exchange::new(Message::new("m"))),
        )
        .await;

        assert_completed_text(outcome, "m");
        let record = seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .expect("the spawned Tasks branch probe must record");
        assert_eq!(
            record.block_session, None,
            "a spawned Tasks branch must not inherit BLOCK_SESSION"
        );
        assert_eq!(
            record.baked_scope, None,
            "the spawned branch carries no baked join scope of its own"
        );
        assert_eq!(
            session.calls(),
            vec!["commit"],
            "the block transaction is unaffected by the branch's missing session"
        );
    }
}
