//! Queue-depth gauge machinery for the SEDA component.
//!
//! Verbatim extraction from `lib.rs` (bd `rc-l1hh`) with no behavior change.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[cfg(doc)]
use super::SedaEndpointState;

/// Queue-depth sampling cadence for the per-endpoint
/// `camel_queue_depth{queue="seda:<name>"}` gauge (dashboard-observability
/// T3.3). Short enough that a scrape between ticks never misses a backlog,
/// long enough that the len() read is negligible.
const QUEUE_DEPTH_SAMPLE_INTERVAL: Duration = Duration::from_millis(250);

/// RAII pairing for the per-endpoint [`SedaEndpointState::depth`] counter:
/// every counted-in envelope (or fanout copy) must be counted out exactly
/// once, including on panic unwind and forwarder task abort (review F4).
///
/// - Producers create the guard with [`DepthGuard::count_in`] after reserving
///   channel capacity and [`DepthGuard::commit`] it once the envelope(s) are
///   handed to the channel — any early return, panic, or abort before the
///   commit drops the guard and rolls the count back.
/// - Forwarders create it with [`DepthGuard::claim`] immediately after
///   receiving an envelope; normal completion of `forward_envelope`, a panic
///   inside it, and a task abort at one of its await points all drop the
///   guard, counting the envelope out. Until then the envelope counts as
///   in-flight through the endpoint (queued or being forwarded).
pub(super) struct DepthGuard {
    depth: Arc<AtomicUsize>,
    count: usize,
}

impl DepthGuard {
    /// Producer side: count `count` envelopes in; dropping rolls back.
    pub(super) fn count_in(depth: &Arc<AtomicUsize>, count: usize) -> Self {
        depth.fetch_add(count, Ordering::AcqRel);
        Self {
            depth: Arc::clone(depth),
            count,
        }
    }

    /// Forwarder side: take ownership of one already-counted-in envelope
    /// (no increment); dropping counts it out.
    pub(super) fn claim(depth: &Arc<AtomicUsize>) -> Self {
        Self {
            depth: Arc::clone(depth),
            count: 1,
        }
    }

    /// Producer commit: the count now belongs to envelopes inside the
    /// channel; abandon the rollback.
    pub(super) fn commit(self) {
        std::mem::forget(self);
    }
}

impl Drop for DepthGuard {
    fn drop(&mut self) {
        self.depth.fetch_sub(self.count, Ordering::AcqRel);
    }
}

/// Spawn the detached per-endpoint queue-depth sampler (T3.3). A forwarder
/// parked inside a blocked pipeline (or parked in `recv()` holding the
/// shared-receiver mutex) cannot publish loop-edge samples, so a fixed-tick
/// task reads the lock-free `depth` counter instead. Detached by design —
/// it exits on the consumer's cancel token (stop()) and is not a forwarder,
/// so it stays out of `forwarder_handles`.
///
/// Fanout consumers each spawn one; every sampler publishes the SAME shared
/// atomic, so concurrent ticks are idempotent and an idle subscriber can
/// never clobber a busy subscriber's backlog with a false zero (the
/// per-subscriber `rx.len()` publish this replaces did exactly that).
pub(super) fn spawn_queue_depth_sampler(
    metrics: Arc<dyn camel_api::MetricsCollector>,
    label: String,
    depth: Arc<AtomicUsize>,
    cancel: CancellationToken,
) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(QUEUE_DEPTH_SAMPLE_INTERVAL);
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tick.tick() => {
                    metrics.set_queue_depth(&label, depth.load(Ordering::Acquire));
                }
            }
        }
    });
}
