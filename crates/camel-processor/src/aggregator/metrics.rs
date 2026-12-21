//! Aggregator maintenance-sweep machinery (TTL eviction + queue-depth
//! sampling). Verbatim extraction from `aggregator.rs` (bd `rc-33bm9`) with
//! no behavior change.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use camel_api::MetricsCollector;
use camel_api::clock;

use super::Bucket;

/// Sampling cadence for the metrics-only sweep (no `bucket_ttl` configured):
/// matches the 250ms cadence of the other dashboard-observability T3.3
/// queue-depth samplers.
const QUEUE_DEPTH_SAMPLE_INTERVAL: Duration = Duration::from_millis(250);

/// Sweep interval: half the configured TTL (floored at 50ms), or the
/// metrics-only sampling cadence when no TTL is configured.
fn sweep_interval(ttl: Option<Duration>) -> Duration {
    match ttl {
        Some(ttl) => std::cmp::max(ttl / 2, Duration::from_millis(50)),
        None => QUEUE_DEPTH_SAMPLE_INTERVAL,
    }
}

/// Spawn the background maintenance sweep: TTL eviction of expired buckets
/// and queue-depth sampling on each tick, terminated when `cancel` is
/// cancelled. The single-spawn contract is owned by the caller, not this
/// helper.
pub(super) fn spawn_maintenance_sweep(
    buckets: Arc<Mutex<HashMap<String, Bucket>>>,
    ttl: Option<Duration>,
    queue_metrics: Option<(Arc<dyn MetricsCollector>, String)>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    let interval = sweep_interval(ttl);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = clock::sleep(interval) => {
                    let mut guard =
                        buckets.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(ttl) = ttl {
                        guard.retain(|_, b| !b.is_expired(ttl));
                    }
                    // Maintenance-pass sampling: publish the
                    // buffered group count after eviction.
                    if let Some((metrics, label)) = queue_metrics.as_ref() {
                        metrics.set_queue_depth(label, guard.len());
                    }
                }
            }
        }
    })
}
