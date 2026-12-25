//! Crate-internal monotonic clock seam for cache TTL evaluation.
//!
//! Production uses [`camel_api::clock::now`]; tests inject a clock backed by
//! `tokio::time::Instant::now().into_std()` so paused time drives TTL expiry
//! without wall-clock sleeps.

use std::sync::Arc;

use camel_api::clock;

/// Injectable monotonic clock used to stamp and check cache entry expiry.
pub(crate) type MonotonicClock = Arc<dyn Fn() -> clock::Instant + Send + Sync>;

/// The default production clock: [`camel_api::clock::now`].
pub(crate) fn monotonic_clock() -> MonotonicClock {
    Arc::new(clock::now)
}
